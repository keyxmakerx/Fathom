//! **HTTP/1.1 framing, and nothing else** (ADR-0071 part four; ADR-0089 §9.3). The bytes of one
//! request, and one answer read back into a status and a body. No sockets and no TLS: the server's
//! outside-vault client (`fathom-server`, `vault_outside/https.rs`) and the device reader's call
//! to a monitoring system (`helpers/reader`, `source.rs`) each bring their own, and share this.
//!
//! What it refuses, so neither caller has to:
//! - a header value with a line break (a request cannot be split into two);
//! - an answer that is not HTTP/1.x, a redirect (never followed: a 3xx is a [`Refusal`]), a
//!   transfer encoding other than `chunked`, two different lengths, a body cut short, and a body
//!   larger than the caller's limit.
//!
//! One request per connection: every request says `Connection: close`, and an answer framed by
//! neither a length nor chunks runs to the close.

/// One answer: its status and its body, unframed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    pub status: u16,
    pub body: Vec<u8>,
}

/// Why a request could not be written or an answer could not be read. Each caller says it in its
/// own words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// A header value carried a line break.
    LineBreak,
    /// The answer stopped before its framing said it would.
    CutShort,
    /// The answer was not HTTP.
    NotHttp,
    /// HTTP, but not 1.0 or 1.1.
    NotHttp11,
    /// A 3xx answer. Redirects are never followed.
    Redirect,
    /// A transfer encoding other than `chunked`.
    Encoding,
    /// The body was larger than the caller reads.
    TooLarge,
}

/// The bytes of one request. `path` already starts with `/`; `host` is the `Host` header as
/// sent. `User-Agent`, `Accept`, `Connection` and `Content-Length` are always written; `headers`
/// add to them.
pub fn request(
    method: &str,
    host: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> Result<Vec<u8>, Refusal> {
    let clean = |v: &str| !v.contains(['\r', '\n']);
    if !clean(method) || !clean(host) || !clean(path) {
        return Err(Refusal::LineBreak);
    }
    let mut head = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: Fathom\r\nAccept: application/json\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (k, v) in headers {
        if !clean(k) || !clean(v) {
            return Err(Refusal::LineBreak);
        }
        head.push_str(k);
        head.push_str(": ");
        head.push_str(v);
        head.push_str("\r\n");
    }
    head.push_str("\r\n");
    let mut out = head.into_bytes();
    out.extend_from_slice(body);
    Ok(out)
}

/// One HTTP/1.x answer: status, headers, then a body framed by chunks, a length, or the close.
/// `max_body` bounds the body, chunk by chunk as well as in total.
pub fn parse_answer(raw: &[u8], max_body: usize) -> Result<Answer, Refusal> {
    let end = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or(Refusal::CutShort)?;
    let head = std::str::from_utf8(&raw[..end]).map_err(|_| Refusal::NotHttp)?;
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap_or("");
    let mut parts = status_line.splitn(3, ' ');
    let (Some(version), Some(code)) = (parts.next(), parts.next()) else {
        return Err(Refusal::NotHttp);
    };
    if !version.starts_with("HTTP/1.") {
        return Err(if version.starts_with("HTTP/") {
            Refusal::NotHttp11
        } else {
            Refusal::NotHttp
        });
    }
    let status: u16 = code
        .parse()
        .ok()
        .filter(|c| (100..600).contains(c))
        .ok_or(Refusal::NotHttp)?;
    if (300..400).contains(&status) {
        return Err(Refusal::Redirect);
    }
    let mut length: Option<usize> = None;
    let mut chunked = false;
    for line in lines {
        let Some((k, v)) = line.split_once(':') else {
            return Err(Refusal::NotHttp);
        };
        let (k, v) = (k.trim().to_ascii_lowercase(), v.trim());
        if k == "content-length" {
            let n: usize = v.parse().map_err(|_| Refusal::NotHttp)?;
            if length.is_some_and(|l| l != n) {
                return Err(Refusal::NotHttp);
            }
            length = Some(n);
        } else if k == "transfer-encoding" {
            if !v.eq_ignore_ascii_case("chunked") {
                return Err(Refusal::Encoding);
            }
            chunked = true;
        }
    }
    let rest = &raw[end + 4..];
    let body = if chunked {
        let mut body = Vec::new();
        let mut at = 0;
        loop {
            let nl = rest[at..]
                .windows(2)
                .position(|w| w == b"\r\n")
                .ok_or(Refusal::CutShort)?;
            let size_text =
                std::str::from_utf8(&rest[at..at + nl]).map_err(|_| Refusal::NotHttp)?;
            let size_text = size_text.split(';').next().unwrap_or("").trim();
            let size = usize::from_str_radix(size_text, 16).map_err(|_| Refusal::NotHttp)?;
            at += nl + 2;
            if size == 0 {
                break;
            }
            if size > max_body || at + size + 2 > rest.len() {
                return Err(Refusal::CutShort);
            }
            body.extend_from_slice(&rest[at..at + size]);
            if body.len() > max_body {
                return Err(Refusal::TooLarge);
            }
            at += size;
            if &rest[at..at + 2] != b"\r\n" {
                return Err(Refusal::NotHttp);
            }
            at += 2;
        }
        body
    } else if let Some(n) = length {
        if rest.len() < n {
            return Err(Refusal::CutShort);
        }
        rest[..n].to_vec()
    } else {
        rest.to_vec()
    };
    if body.len() > max_body {
        return Err(Refusal::TooLarge);
    }
    Ok(Answer { status, body })
}

/// A path a caller may send: starting with `/`, unreserved characters and `/` only (RFC 3986
/// §2.3), no `..` segment, no query or fragment, at most 200 bytes. Stricter than HTTP allows, so a
/// path typed by a person cannot carry anything but a path.
pub fn path_ok(path: &str) -> bool {
    path.starts_with('/')
        && path.len() <= 200
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/-._~".contains(&b))
        && !path.split('/').any(|seg| seg == "..")
}

/// A host name a certificate can be checked against: letters, digits, dots and hyphens, 1 to
/// 253 bytes, no empty label.
pub fn host_name_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 253
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
        && !name.split('.').any(str::is_empty)
}

/// Reads a whole answer from a blocking stream until it closes, refusing more than `max` bytes.
/// A peer that closes without TLS's close_notify after a complete answer is common, so an
/// unexpected end counts as the end: [`parse_answer`]'s framing decides whether it was complete.
pub fn read_to_close(r: &mut impl std::io::Read, max: usize) -> Result<Vec<u8>, ReadFailed> {
    let mut raw = Vec::new();
    let mut buf = [0u8; 16 * 1024];
    loop {
        match r.read(&mut buf) {
            Ok(0) => return Ok(raw),
            Ok(n) => {
                raw.extend_from_slice(&buf[..n]);
                if raw.len() > max {
                    return Err(ReadFailed::TooLarge);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(raw),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                return Err(ReadFailed::TimedOut)
            }
            Err(_) => return Err(ReadFailed::Broken),
        }
    }
}

/// Why [`read_to_close`] stopped early.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadFailed {
    TooLarge,
    TimedOut,
    Broken,
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAX: usize = 1024;

    #[test]
    fn it_reads_a_length_a_chunked_body_and_a_close() {
        let a = parse_answer(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}", MAX).unwrap();
        assert_eq!((a.status, a.body.as_slice()), (200, &b"{}"[..]));
        let a = parse_answer(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\n{\"a\r\n4;x=y\r\n\":1}\r\n0\r\n\r\n",
            MAX,
        )
        .unwrap();
        assert_eq!(a.body, b"{\"a\":1}");
        let a = parse_answer(b"HTTP/1.0 401 Unauthorized\r\n\r\nno", MAX).unwrap();
        assert_eq!((a.status, a.body.as_slice()), (401, &b"no"[..]));
    }

    #[test]
    fn it_refuses_what_it_cannot_frame() {
        for (bad, why) in [
            (
                &b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\n{}"[..],
                Refusal::CutShort,
            ),
            (
                b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nContent-Length: 3\r\n\r\n{}",
                Refusal::NotHttp,
            ),
            (
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: gzip\r\n\r\n{}",
                Refusal::Encoding,
            ),
            (
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\n{}",
                Refusal::CutShort,
            ),
            (
                b"HTTP/1.1 302 Found\r\nLocation: http://x\r\n\r\n",
                Refusal::Redirect,
            ),
            (b"HTTP/2 200\r\n\r\n", Refusal::NotHttp11),
            (b"garbage", Refusal::CutShort),
            (b"garbage\r\n\r\n", Refusal::NotHttp),
        ] {
            assert_eq!(
                parse_answer(bad, MAX),
                Err(why),
                "{}",
                String::from_utf8_lossy(bad)
            );
        }
    }

    #[test]
    fn a_body_over_the_limit_is_refused_however_it_is_framed() {
        let big = vec![b'x'; MAX + 1];
        let mut by_length =
            format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", big.len()).into_bytes();
        by_length.extend_from_slice(&big);
        assert_eq!(parse_answer(&by_length, MAX), Err(Refusal::TooLarge));
        let mut by_close = b"HTTP/1.1 200 OK\r\n\r\n".to_vec();
        by_close.extend_from_slice(&big);
        assert_eq!(parse_answer(&by_close, MAX), Err(Refusal::TooLarge));
        let mut chunks = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
        for _ in 0..3 {
            chunks.extend_from_slice(format!("{:x}\r\n", 400).as_bytes());
            chunks.extend_from_slice(&[b'x'; 400]);
            chunks.extend_from_slice(b"\r\n");
        }
        chunks.extend_from_slice(b"0\r\n\r\n");
        assert_eq!(parse_answer(&chunks, MAX), Err(Refusal::TooLarge));
    }

    #[test]
    fn a_request_is_one_request() {
        let r = request(
            "POST",
            "zabbix.example:8443",
            "/zabbix/api_jsonrpc.php",
            &[("Content-Type", "application/json-rpc")],
            b"{}",
        )
        .unwrap();
        assert_eq!(
            String::from_utf8(r).unwrap(),
            "POST /zabbix/api_jsonrpc.php HTTP/1.1\r\nHost: zabbix.example:8443\r\nUser-Agent: Fathom\r\nAccept: application/json\r\nConnection: close\r\nContent-Length: 2\r\nContent-Type: application/json-rpc\r\n\r\n{}"
        );
        for (k, v) in [("Authorization", "Bearer a\r\nX: y"), ("X\nY", "z")] {
            assert_eq!(
                request("POST", "h", "/", &[(k, v)], b""),
                Err(Refusal::LineBreak)
            );
        }
        assert_eq!(
            request("POST", "h", "/a\r\nb", &[], b""),
            Err(Refusal::LineBreak)
        );
    }

    #[test]
    fn paths_and_names() {
        assert!(path_ok("/zabbix/api_jsonrpc.php"));
        for bad in ["zabbix", "/a/../b", "/x?y", "/a b", "/a#b", "/a%2e"] {
            assert!(!path_ok(bad), "{bad}");
        }
        assert!(host_name_ok("zabbix.corp.example"));
        for bad in ["", "a b", "a..b", ".a", "a/b", "a:443"] {
            assert!(!host_name_ok(bad), "{bad}");
        }
    }

    #[test]
    fn reading_stops_at_the_limit() {
        let mut long = &[0u8; 100][..];
        assert_eq!(read_to_close(&mut long, 50), Err(ReadFailed::TooLarge));
        let mut short = &b"HTTP/1.1 200 OK\r\n\r\n"[..];
        assert_eq!(read_to_close(&mut short, 50).unwrap().len(), 19);
    }
}
