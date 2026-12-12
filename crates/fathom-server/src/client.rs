//! The web client, served by the server itself.
//!
//! `FATHOM_CLIENT_ROOT` names a directory of built client files
//! (`client/dist`, which `deploy/Dockerfile` bakes into the image at
//! `/srv/www`), and every request no API route claims is answered from it.
//! Added 2026-09-20, when Caddy left the stack: every other service the
//! operator runs is one published port behind their own reverse proxy, and
//! this one carried a second proxy inside it only because the binary did not
//! serve a handful of files. HTTPS is that proxy's job. The browser's
//! WebCrypto, which generates the sign-in key, needs a secure context, so
//! plain HTTP works only on `localhost`; `docs/RUNNING-IT.md` says so.
//!
//! No crate arrives with this. A file server that answers `GET` for a flat,
//! content-hashed set of files and refuses everything else is a page of
//! code, and `tower-http`'s would be a new package in the closure gate-zero
//! measures (WO-11 §5).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::Router;

/// The built client, read into memory once at startup and shared by every
/// request: a dozen files, two megabytes, immutable for the life of the
/// image. Serving from memory is what keeps an unauthenticated `GET` of the
/// engine module from costing a file read and a fresh 1.3 MB buffer per
/// request (found by the 2026-09-21 review); a response body here is a
/// refcount on bytes every request shares.
#[derive(Clone, Debug)]
pub struct ClientRoot {
    dir: Arc<PathBuf>,
    files: Arc<HashMap<PathBuf, File>>,
}

/// One served file: its bytes, and, when the client build wrote them beside it
/// (`client/scripts/precompress.mjs`: `name.br` and `name.gz`), the same bytes
/// already compressed. The server never compresses anything itself, so no
/// compression library enters the closure and a request costs no CPU; a build
/// without the `.br`/`.gz` files simply serves the plain bytes.
#[derive(Clone, Debug)]
struct File {
    plain: Bytes,
    br: Option<Bytes>,
    gz: Option<Bytes>,
}

/// The most a built client may weigh, in bytes, before startup refuses it:
/// a bound on what this process holds resident for the files, and far
/// above what Vite emits (about 2 MB with the engine).
const MAX_CLIENT_BYTES: u64 = 64 * 1024 * 1024;

impl ClientRoot {
    /// Reads every file under `dir` whose path `safe_relative_path` would
    /// accept. Refuses a root without an `index.html`: a deployment that
    /// names a directory and then answers `/` with 404 is half-working, and
    /// startup is where to say so (`main.rs` exits on `Err`, like every
    /// other refusal to run with a piece missing).
    pub fn open(dir: impl Into<PathBuf>) -> Result<Self, String> {
        let dir: PathBuf = dir.into();
        let index = dir.join("index.html");
        match std::fs::metadata(&index) {
            Ok(m) if m.is_file() => {}
            Ok(_) => return Err(format!("{} is not a file", index.display())),
            Err(e) => return Err(format!("{}: {e}", index.display())),
        }
        let mut files: HashMap<PathBuf, Bytes> = HashMap::new();
        let mut total: u64 = 0;
        let mut pending = vec![PathBuf::new()];
        while let Some(rel_dir) = pending.pop() {
            let entries = std::fs::read_dir(dir.join(&rel_dir))
                .map_err(|e| format!("{}: {e}", dir.join(&rel_dir).display()))?;
            for entry in entries {
                let entry = entry.map_err(|e| format!("{}: {e}", dir.display()))?;
                let name = entry.file_name();
                let Some(name) = name.to_str() else { continue };
                let rel = rel_dir.join(name);
                // Only names a request could ever ask for are read at all;
                // a dotfile or an odd name in the directory is not served
                // and not held.
                if safe_relative_path(&format!("/{}", rel.display())).as_deref()
                    != Some(rel.as_path())
                {
                    continue;
                }
                let kind = entry
                    .file_type()
                    .map_err(|e| format!("{}: {e}", entry.path().display()))?;
                if kind.is_dir() {
                    pending.push(rel);
                } else if kind.is_file() {
                    let bytes = std::fs::read(entry.path())
                        .map_err(|e| format!("{}: {e}", entry.path().display()))?;
                    total += bytes.len() as u64;
                    if total > MAX_CLIENT_BYTES {
                        return Err(format!(
                            "{} holds more than {MAX_CLIENT_BYTES} bytes of client files; that is \
                             not a built client",
                            dir.display()
                        ));
                    }
                    files.insert(rel, Bytes::from(bytes));
                }
            }
        }
        let files = pair_compressed(files);
        Ok(Self {
            dir: Arc::new(dir),
            files: Arc::new(files),
        })
    }

    /// The directory the files were read from.
    pub fn path(&self) -> &Path {
        &self.dir
    }

    /// How many files are held.
    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// `router` with this root as its fallback: every path no route claims
    /// is looked up here, so API routes always win over a file of the same
    /// name.
    pub fn attach(self, router: Router) -> Router {
        router.fallback(move |method: Method, uri: Uri, headers: HeaderMap| {
            self.clone().serve(method, uri, headers)
        })
    }

    /// `GET` or `HEAD` of a safe path under the root, or 404. Any other
    /// method is 404 too: nothing here takes one, and a method list on a
    /// fallback would only advertise it.
    pub async fn serve(self, method: Method, uri: Uri, request_headers: HeaderMap) -> Response {
        if method != Method::GET && method != Method::HEAD {
            return StatusCode::NOT_FOUND.into_response();
        }
        let Some(rel) = safe_relative_path(uri.path()) else {
            return StatusCode::NOT_FOUND.into_response();
        };
        // A directory, a missing file and one that was unreadable at startup
        // all read as "not here"; the difference is the operator's to see
        // in the filesystem, not a client's to learn from the status.
        let Some(file) = self.files.get(&rel) else {
            return StatusCode::NOT_FOUND.into_response();
        };
        let (bytes, encoding) = file.pick(&request_headers);
        let length = bytes.len();
        let body = if method == Method::HEAD {
            Body::empty()
        } else {
            Body::from(bytes.clone())
        };
        let mut response = Response::new(body);
        let headers = response.headers_mut();
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static(content_type(&rel)),
        );
        headers.insert(header::CONTENT_LENGTH, HeaderValue::from(length));
        headers.insert(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        );
        headers.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static(cache_control(&rel)),
        );
        if file.br.is_some() || file.gz.is_some() {
            // Whether or not this answer is compressed, a cache must not hand it to a client that
            // asked differently.
            headers.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
        }
        if let Some(encoding) = encoding {
            headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static(encoding));
        }
        response
    }
}

impl File {
    /// The bytes to send and their `Content-Encoding`, from the request's `Accept-Encoding`:
    /// Brotli if accepted, else gzip, else the plain file. A coding with `q=0` is refused, and
    /// `*` is not read as asking for anything: a client that does not name a coding gets the
    /// plain bytes, which every client can read.
    fn pick(&self, request: &HeaderMap) -> (&Bytes, Option<&'static str>) {
        let accepts = |name: &str| {
            request
                .get_all(header::ACCEPT_ENCODING)
                .iter()
                .filter_map(|v| v.to_str().ok())
                .flat_map(|v| v.split(','))
                .any(|item| {
                    let mut parts = item.split(';');
                    if !parts
                        .next()
                        .is_some_and(|c| c.trim().eq_ignore_ascii_case(name))
                    {
                        return false;
                    }
                    parts
                        .filter_map(|p| p.trim().strip_prefix("q="))
                        .all(|q| q.trim().parse::<f32>().is_ok_and(|q| q > 0.0))
                })
        };
        match (&self.br, &self.gz) {
            (Some(br), _) if accepts("br") => (br, Some("br")),
            (_, Some(gz)) if accepts("gzip") => (gz, Some("gzip")),
            _ => (&self.plain, None),
        }
    }
}

/// Folds `name.br` and `name.gz` into the entry for `name` when `name` is there. A `.br` or `.gz`
/// with no plain file beside it is kept as the file it is.
fn pair_compressed(mut raw: HashMap<PathBuf, Bytes>) -> HashMap<PathBuf, File> {
    let mut out: HashMap<PathBuf, File> = HashMap::new();
    let compressed: Vec<PathBuf> = raw
        .keys()
        .filter(|k| {
            let ext = k.extension().and_then(|e| e.to_str());
            matches!(ext, Some("br") | Some("gz")) && raw.contains_key(&k.with_extension(""))
        })
        .cloned()
        .collect();
    let mut variants: HashMap<PathBuf, (Option<Bytes>, Option<Bytes>)> = HashMap::new();
    for key in compressed {
        // A file named `x.tar.gz` has `x.tar` beside it only if it was made that way; `with_extension("")`
        // is the plain name in both cases.
        let plain = key.with_extension("");
        let bytes = raw.remove(&key).expect("listed above");
        let entry = variants.entry(plain).or_default();
        if key.extension().and_then(|e| e.to_str()) == Some("br") {
            entry.0 = Some(bytes);
        } else {
            entry.1 = Some(bytes);
        }
    }
    for (rel, plain) in raw {
        let (br, gz) = variants.remove(&rel).unwrap_or_default();
        out.insert(rel, File { plain, br, gz });
    }
    out
}

/// The path a request may name, or `None`. `/` is `index.html`, and so is
/// `/invite`: an invitation is redeemed at `/invite#inv_…` (ADR-0056 decision 6)
/// and the page that reads the fragment is the same single-page client. So is
/// `/oauth/authorize`, where an AI app sends a person to sign in and choose what it may
/// read (ADR-0072 decision 15); its query is the app's request, read by the client. So is
/// `/scan`, where a printed label's QR code lands (`/scan#<design>/<node>`, ADR-0075): the ids
/// are in the fragment, so they never reach this function or a log. So is `/view`, where a view
/// link opens (`/view#vl_…`, #50), its token in the fragment for the same reason. So is `/setup`,
/// where a new admin opens the setup code a colleague handed them (`/setup#op_…`, ADR-0108). Anything
/// else is a run of segments each made only of ASCII letters, digits, `.`,
/// `-` and `_`, none empty and none starting with a dot -- which is every
/// file Vite emits and nothing that can climb out of the root (`..`, a
/// percent-encoding, a backslash, an absolute path). Refusing is cheaper
/// than canonicalising and provably tighter: the accepted set is exactly the
/// names in a built client.
fn safe_relative_path(path: &str) -> Option<PathBuf> {
    if path == "/"
        || path.is_empty()
        || path == "/invite"
        || path == "/invite/"
        || path == "/oauth/authorize"
        || path == "/scan"
        || path == "/scan/"
        || path == "/view"
        || path == "/view/"
        || path == "/setup"
        || path == "/setup/"
    {
        return Some(PathBuf::from("index.html"));
    }
    let rest = path.strip_prefix('/')?;
    let mut out = PathBuf::new();
    for segment in rest.split('/') {
        if segment.is_empty() || segment.starts_with('.') {
            return None;
        }
        if !segment
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'_')
        {
            return None;
        }
        out.push(segment);
    }
    Some(out)
}

/// By extension, for the set a built client contains. Anything else is
/// bytes, which a browser will not render as a document.
fn content_type(rel: &Path) -> &'static str {
    match rel.extension().and_then(|e| e.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("wasm") => "application/wasm",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("ico") => "image/x-icon",
        Some("json") | Some("map") => "application/json",
        // The phone's Add to Home Screen (ADR-0075); the W3C Web App Manifest's own media type.
        Some("webmanifest") => "application/manifest+json",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("txt") | Some("sha256") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// Vite names everything under `assets/` by content hash, so those may be
/// cached for as long as a browser likes; `index.html` and the engine module
/// keep their names across builds and are never kept (`no-store`, owner,
/// 2026-10-12: "make sure the admin console can't have cache
/// vulnerabilities"; it was `no-cache`, which is safe against a stale page
/// but still lets a cache hold the bytes).
fn cache_control(rel: &Path) -> &'static str {
    if rel.starts_with("assets") {
        "public, max-age=31536000, immutable"
    } else {
        "no-store"
    }
}

// ---------------------------------------------------------------------------
// ADR-0055 stream (c) -- decision 12's two headers
// ---------------------------------------------------------------------------

/// **A content security policy on every response, and HSTS when a trusted
/// proxy says the request arrived over TLS.** ADR-0055 decision 12, which
/// closes `docs/OPEN-QUESTIONS.md` C5.
///
/// # Where these values come from, and why they are not from memory
///
/// CLAUDE.md rule 1: a CSP named from memory is a security answer from
/// memory. Both values were looked up at build time, on **2026-09-21**, from
/// the OWASP Cheat Sheet Series' own source:
///
/// * <https://raw.githubusercontent.com/OWASP/CheatSheetSeries/master/cheatsheets/HTTP_Headers_Cheat_Sheet.md>
///   -- HSTS: *"`Strict-Transport-Security: max-age=63072000; includeSubDomains;
///   preload`"*, with its own NOTE that a misconfigured header or a bad
///   certificate locks legitimate users out;
/// * <https://raw.githubusercontent.com/OWASP/CheatSheetSeries/master/cheatsheets/Content_Security_Policy_Cheat_Sheet.md>
///   -- the HTTP-headers sheet defers the directive values to this one, whose
///   tightened basic policy is *"`default-src 'none'; script-src 'self';
///   connect-src 'self'; img-src 'self'; style-src 'self'; frame-ancestors
///   'self'; form-action 'self';`"*.
///
/// # The places this policy differs from that line, each with a reason
///
/// 1. **`'wasm-unsafe-eval'` in `script-src`.** The client loads the Fathom
///    engine as a WebAssembly module. W3C CSP Level 3
///    (<https://raw.githubusercontent.com/w3c/webappsec-csp/main/index.bs>,
///    read 2026-09-21) says of `script-src`: *"The following WebAssembly
///    execution sinks are gated on the `wasm-unsafe-eval` or the
///    `unsafe-eval` source expressions: `new WebAssembly.Module()`,
///    `WebAssembly.compile()`, `WebAssembly.compileStreaming()`,
///    `WebAssembly.instantiate()`, `WebAssembly.instantiateStreaming()`"*,
///    and the same section notes that `wasm-unsafe-eval` *"only permits
///    WebAssembly and does not affect JavaScript"*. So it is the narrower of
///    the two, and `'unsafe-eval'` is NOT here.
/// 2. **`style-src-attr 'unsafe-inline'`, with `style-src` left at `'self'`.**
///    React Flow positions every node with an inline `style` ATTRIBUTE
///    (`transform: translate(...)`), which `style-src` blocks. CSP Level 3
///    splits attributes out: `style-src-attr` governs style attributes,
///    `style-src-elem` governs `<style>` elements and stylesheet links. So
///    inline `<style>` blocks and injected stylesheets stay refused while the
///    diagram keeps working -- the narrowest shape that runs the product, and
///    what `scripts/drive-csp.mjs` proves against the real built client
///    rather than against a belief about it.
/// 3. **`frame-ancestors 'none'` rather than `'self'`.** Nothing in Fathom
///    frames Fathom, and the console is the surface an attacker would want
///    framed.
/// 4. **`https://api.pwnedpasswords.com` in `connect-src`** (ADR-0071 part
///    three). The vault's breach check runs in the browser that holds the
///    password, which asks the Have I Been Pwned range API for the hashes that
///    share the first five hex characters of its SHA-1. One fixed origin, GETs
///    whose only content is that prefix; nothing a script could post there
///    reaches anyone who could read it back.
/// 5. **`manifest-src 'self'`** (ADR-0075). The phone's "Add to Home Screen" reads the
///    client's own `manifest.webmanifest`. CSP Level 3 says `manifest-src` *"restricts the URLs
///    from which application manifests may be loaded"* and falls back to `default-src`
///    (<https://raw.githubusercontent.com/w3c/webappsec-csp/main/index.bs>, read 2026-10-26),
///    so under `'none'` the manifest would be refused. `'self'` admits this origin's file only.
///    The Scan camera needs nothing here: `media-src` *"restricts the URLs from which video,
///    audio, and associated text track resources may be loaded"* (same source), and a camera
///    stream is handed to the `<video>` element as an object, not loaded from a URL.
/// 6. **The operator's Termix, when `FATHOM_TERMIX_URL` names one** (ADR-0078), appended to
///    `connect-src` by [`content_security_policy`]. One origin the operator chose, so a browser
///    can ask that Termix which host is a device's management address with the person's own API
///    key. Unset, the policy is exactly this constant.
///
/// `img-src` carries `data:` because Vite inlines small assets as data URIs
/// at build time, and the print pack's "This view" picture is a `data:` image
/// made in the browser (`client/src/print/viewImage.ts`, `PrintPreview.tsx`); `connect-src 'self'` is what the signed-request client
/// needs, with the one origin in 4 beside it. It carries `blob:` for the building's floor-plan
/// picture (ADR-0051, `client/src/components/places/BuildingPlan.tsx`): bytes the page itself
/// fetched from this server and checked against the plan's SHA-256, shown from memory. A `blob:` URL
/// names only data already in the page, so it opens no new channel out, and an SVG drawn as an image
/// runs no script and loads nothing external (W3C SVG Integration, 17 April 2014, "secure animated"
/// and "secure static" modes; read 2026-10-26).
///
/// # What has been PROVEN and what has only been derived
///
/// `scripts/drive-csp.mjs` runs the built client behind this binary in a real
/// Chromium and fails on one violation: the enrolment door, the sign-in form
/// and the port gallery all render with no CSP refusal (run 2026-09-21).
/// **The rack view and the WebAssembly engine are behind a signed-in session
/// and were not in that run**, so `style-src-attr` and `'wasm-unsafe-eval'`
/// rest on the specification and on React Flow's documented behaviour rather
/// than on a drive. That is said here rather than left to be assumed, and the
/// script's own header names the next step.
pub const CONTENT_SECURITY_POLICY: &str = "default-src 'none'; script-src 'self' \
     'wasm-unsafe-eval'; connect-src 'self' https://api.pwnedpasswords.com; img-src 'self' data: blob:; style-src 'self'; \
     style-src-attr 'unsafe-inline'; font-src 'self'; manifest-src 'self'; base-uri 'none'; \
     form-action 'self'; frame-ancestors 'none'";

/// OWASP's recommendation **without `preload`**, and the omission is a
/// decision rather than an oversight: preloading is a submission to a
/// browser-vendor list that applies to a whole domain and is slow to undo, so
/// it is the deployment's call and not this binary's. Two years and
/// `includeSubDomains` are OWASP's own numbers, read 2026-09-21 at the URL
/// above.
pub const STRICT_TRANSPORT_SECURITY: &str = "max-age=63072000; includeSubDomains";

/// What the header layer needs: how this deployment decides who a request
/// came from, which is the same rule the rate limiter and `admin_exposure`
/// read (`crate::client_address`).
#[derive(Clone, Debug, Default)]
pub struct SecurityHeaders {
    client_address: crate::client_address::ClientAddress,
    /// [`CONTENT_SECURITY_POLICY`], with the Termix origin when one is named.
    policy: Option<HeaderValue>,
}

/// [`CONTENT_SECURITY_POLICY`] with `termix`'s origin added to `connect-src` (ADR-0078). The
/// origin is [`crate::termix::Termix::parse`]'s, which admits no space, quote or semicolon, so it
/// can add a source and nothing else.
pub fn content_security_policy(termix: Option<&crate::termix::Termix>) -> String {
    match termix {
        None => CONTENT_SECURITY_POLICY.to_string(),
        Some(t) => CONTENT_SECURITY_POLICY.replacen(
            "connect-src 'self'",
            &format!("connect-src 'self' {}", t.origin()),
            1,
        ),
    }
}

impl SecurityHeaders {
    pub fn new(client_address: crate::client_address::ClientAddress) -> Self {
        Self {
            client_address,
            policy: None,
        }
    }

    /// The same layer, with `termix` in `connect-src`.
    pub fn with_termix(mut self, termix: Option<&crate::termix::Termix>) -> Self {
        self.policy =
            termix.and_then(|t| HeaderValue::from_str(&content_security_policy(Some(t))).ok());
        self
    }

    /// Whether this request arrived over TLS **as a proxy this deployment
    /// trusts says it did**.
    ///
    /// `X-Forwarded-Proto` is a header any client can write, so it is read
    /// only from a peer inside `FATHOM_TRUSTED_PROXIES` -- the same rule
    /// `ClientAddress` applies to `X-Forwarded-For`, and for the same reason:
    /// HSTS from a forged header would pin a browser to HTTPS for a
    /// deployment that has none, which is a denial of service the person at
    /// the browser cannot undo.
    fn arrived_over_tls(
        &self,
        headers: &axum::http::HeaderMap,
        extensions: &axum::http::Extensions,
    ) -> bool {
        if !crate::placement::from_a_trusted_proxy(&self.client_address, extensions) {
            return false;
        }
        headers
            .get("x-forwarded-proto")
            .and_then(|v| v.to_str().ok())
            // The last entry, as with `X-Forwarded-For`: the nearest proxy
            // wrote it.
            .and_then(|line| line.rsplit(',').map(str::trim).find(|e| !e.is_empty()))
            .map(|proto| proto.eq_ignore_ascii_case("https"))
            .unwrap_or(false)
    }
}

/// `app` with [`security_headers`] over everything in it, including the
/// fallback serving the client's files. One function so `main.rs` and the
/// tests mount the same layer.
pub fn with_security_headers(app: Router, policy: SecurityHeaders) -> Router {
    app.layer(axum::middleware::from_fn_with_state(
        policy,
        security_headers,
    ))
}

/// The layer `main.rs` mounts over the whole application.
///
/// **Every response is `Cache-Control: no-store` unless it already says
/// something else, and the only "something else" a handler or the file
/// server sets is the hashed client bundle's long-lived header.** Owner,
/// 2026-10-12: "make sure the admin console can't have cache
/// vulnerabilities". Most API routes already set `no-store` by hand
/// (`api::bytes_response` and its twins), but a route that forgets, an error
/// from an extractor, a 404 or a 405 would be answered with no caching
/// header at all, and a browser or shared proxy is then free to keep it
/// heuristically (RFC 9111 section 4.2.2). Doing it here, last, means a new
/// route cannot be added without it. `Pragma: no-cache` rides along for the
/// HTTP/1.0 caches that do not read `Cache-Control`.
///
/// What is left alone: a response that set its own `Cache-Control`. The one
/// such header that is not `no-store` is `ClientRoot`'s `immutable` on
/// content-hashed files under `assets/`, whose names change with their
/// bytes. `index.html` and the engine module keep their names across builds,
/// so they are `no-store` too (they carry no validator, so nothing was being
/// saved by `no-cache`).
///
/// The CSP and HSTS below are unchanged by this.
pub async fn security_headers(
    axum::extract::State(policy): axum::extract::State<SecurityHeaders>,
    request: axum::extract::Request<Body>,
    next: axum::middleware::Next,
) -> Response {
    let over_tls = policy.arrived_over_tls(request.headers(), request.extensions());
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    if !headers.contains_key(header::CACHE_CONTROL) {
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    let stores_nothing = headers
        .get(header::CACHE_CONTROL)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("no-store"));
    if stores_nothing {
        headers.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    }
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        policy
            .policy
            .clone()
            .unwrap_or(HeaderValue::from_static(CONTENT_SECURITY_POLICY)),
    );
    if over_tls {
        headers.insert(
            header::STRICT_TRANSPORT_SECURITY,
            HeaderValue::from_static(STRICT_TRANSPORT_SECURITY),
        );
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn termix_adds_one_connect_source_and_nothing_else() {
        assert_eq!(content_security_policy(None), CONTENT_SECURITY_POLICY);
        let t = crate::termix::Termix::parse("https://termix.example.lan").unwrap();
        let p = content_security_policy(Some(&t));
        assert!(p.contains(
            "connect-src 'self' https://termix.example.lan https://api.pwnedpasswords.com;"
        ));
        assert_eq!(
            p.len(),
            CONTENT_SECURITY_POLICY.len() + " https://termix.example.lan".len()
        );
        assert!(HeaderValue::from_str(&p).is_ok());
    }

    #[test]
    fn the_root_is_index_html() {
        assert_eq!(safe_relative_path("/"), Some(PathBuf::from("index.html")));
    }

    #[test]
    fn the_invitation_address_is_the_client_too() {
        // The token is in the fragment, which never reaches this function.
        for p in [
            "/invite",
            "/invite/",
            "/oauth/authorize",
            "/scan",
            "/scan/",
            "/view",
            "/view/",
            "/setup",
            "/setup/",
        ] {
            assert_eq!(
                safe_relative_path(p),
                Some(PathBuf::from("index.html")),
                "{p}"
            );
        }
        assert_eq!(
            safe_relative_path("/invite/x"),
            Some(PathBuf::from("invite/x"))
        );
    }

    #[test]
    fn a_built_client_s_names_pass() {
        for p in [
            "/assets/main-C-6-9l4M.js",
            "/engine/fathom_wasm.wasm",
            "/favicon.svg",
            "/ports.html",
        ] {
            assert!(safe_relative_path(p).is_some(), "{p}");
        }
    }

    #[test]
    fn nothing_that_climbs_or_hides_passes() {
        for p in [
            "/../Cargo.toml",
            "/assets/../../Cargo.toml",
            "/assets/..",
            "/.env",
            "/assets/.hidden",
            "/a%2e%2e/b",
            "/a\\b",
            "//etc/passwd",
            "/assets/",
            "/a b",
        ] {
            assert_eq!(safe_relative_path(p), None, "{p}");
        }
    }

    #[test]
    fn hashed_assets_are_immutable_and_the_rest_are_not() {
        assert_eq!(
            cache_control(Path::new("assets/main-abc.js")),
            "public, max-age=31536000, immutable"
        );
        assert_eq!(cache_control(Path::new("index.html")), "no-store");
        assert_eq!(
            cache_control(Path::new("engine/fathom_wasm.wasm")),
            "no-store"
        );
    }
}
