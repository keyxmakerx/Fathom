//! **One HTTP/1.1 answer, read from bytes** (RFC 9112 §4 status line, §6 message body): the
//! status, then a body framed by chunks, a `Content-Length`, or the close of the connection.
//!
//! Shared by the two places Fathom speaks HTTPS outward, so the framing is written once: the
//! server's outside-vault client (`fathom-server`, `vault_outside/https.rs`) and the device
//! reader's Proxmox calls (`helpers/reader`, `proxmox.rs`). Each puts its own words on a
//! [`Refusal`]. No dependencies, so it adds nothing to either lockfile.
//!
//! Only what those two callers need: no trailers kept, no compression (neither asks for it), and a
//! transfer coding other than `chunked` is refused rather than guessed at.

/// What was read: the status and the de-framed body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    pub status: u16,
    pub body: Vec<u8>,
}

/// Why the bytes are not one answer this reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The connection closed before the answer was whole.
    CutShort,
    /// Not shaped like HTTP/1.x.
    NotHttp,
    /// A transfer coding other than `chunked`.
    Encoding,
    /// The body is longer than the caller reads.
    TooLarge,
}

/// Reads one answer from the front of `raw`. `max` caps the body. `closed` says the peer closed
/// the connection after these bytes, so an answer framed by the close is whole.
///
/// `Ok(None)` when more bytes are needed (only while `closed` is false); otherwise the answer
/// and how many bytes of `raw` it used, so a kept-alive connection can read the next one.
pub fn parse(raw: &[u8], max: usize, closed: bool) -> Result<Option<(Answer, usize)>, Refusal> {
    let more = |r: Refusal| if closed { Err(r) } else { Ok(None) };
    // However it is framed, an answer whose body is at most `max` takes at most this many bytes
    // on the wire, chunk lines, trailers and the head included. Past it, waiting for more would
    // let a peer that never ends a chunk line or its trailers grow the buffer without end.
    if raw.len() > max.saturating_mul(2).saturating_add(64 * 1024) {
        return Err(Refusal::TooLarge);
    }
    let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
        // A head longer than this is no answer either caller expects.
        if raw.len() > 64 * 1024 {
            return Err(Refusal::NotHttp);
        }
        return more(Refusal::CutShort);
    };
    let head = std::str::from_utf8(&raw[..end]).map_err(|_| Refusal::NotHttp)?;
    let mut lines = head.split("\r\n");
    let mut parts = lines.next().unwrap_or("").splitn(3, ' ');
    let (Some(version), Some(code)) = (parts.next(), parts.next()) else {
        return Err(Refusal::NotHttp);
    };
    if !version.starts_with("HTTP/1.") {
        return Err(Refusal::NotHttp);
    }
    let status: u16 = code
        .parse()
        .ok()
        .filter(|c| (100..600).contains(c))
        .ok_or(Refusal::NotHttp)?;
    let mut length: Option<usize> = None;
    let mut chunked = false;
    for line in lines {
        let (k, v) = line.split_once(':').ok_or(Refusal::NotHttp)?;
        let (k, v) = (k.trim().to_ascii_lowercase(), v.trim());
        if k == "content-length" {
            // Digits only: `+5` parses as a number but is no length (RFC 9110 §8.6).
            if v.is_empty() || !v.bytes().all(|b| b.is_ascii_digit()) {
                return Err(Refusal::NotHttp);
            }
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
    // RFC 9112 §6.3: chunked wins over a length, and a sender must not send both; refusing
    // both is the safe reading of a message that could be framed two ways.
    if chunked && length.is_some() {
        return Err(Refusal::NotHttp);
    }
    let start = end + 4;
    let rest = &raw[start..];
    if chunked {
        let mut body = Vec::new();
        let mut at = 0;
        loop {
            let Some(nl) = rest[at..].windows(2).position(|w| w == b"\r\n") else {
                return more(Refusal::CutShort);
            };
            let size_text =
                std::str::from_utf8(&rest[at..at + nl]).map_err(|_| Refusal::NotHttp)?;
            let size_text = size_text.split(';').next().unwrap_or("").trim();
            if size_text.is_empty() || size_text.len() > 16 {
                return Err(Refusal::NotHttp);
            }
            if !size_text.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(Refusal::NotHttp);
            }
            let size = usize::from_str_radix(size_text, 16).map_err(|_| Refusal::NotHttp)?;
            at += nl + 2;
            if size == 0 {
                // Trailer lines, then the empty line that ends the message.
                loop {
                    let Some(nl) = rest[at..].windows(2).position(|w| w == b"\r\n") else {
                        return more(Refusal::CutShort);
                    };
                    at += nl + 2;
                    if nl == 0 {
                        return Ok(Some((Answer { status, body }, start + at)));
                    }
                }
            }
            if size > max || body.len() + size > max {
                return Err(Refusal::TooLarge);
            }
            if at + size + 2 > rest.len() {
                return more(Refusal::CutShort);
            }
            body.extend_from_slice(&rest[at..at + size]);
            at += size;
            if &rest[at..at + 2] != b"\r\n" {
                return Err(Refusal::NotHttp);
            }
            at += 2;
        }
    }
    if let Some(n) = length {
        if n > max {
            return Err(Refusal::TooLarge);
        }
        if rest.len() < n {
            return more(Refusal::CutShort);
        }
        return Ok(Some((
            Answer {
                status,
                body: rest[..n].to_vec(),
            },
            start + n,
        )));
    }
    // RFC 9112 §6.3 item 8: framed by the close.
    if rest.len() > max {
        return Err(Refusal::TooLarge);
    }
    if !closed {
        return Ok(None);
    }
    Ok(Some((
        Answer {
            status,
            body: rest.to_vec(),
        },
        raw.len(),
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn whole(raw: &[u8]) -> Result<Answer, Refusal> {
        parse(raw, 1024, true).map(|a| a.expect("whole").0)
    }

    #[test]
    fn a_length_a_chunked_and_a_closed_body_read_the_same() {
        let want = Answer {
            status: 200,
            body: b"hello".to_vec(),
        };
        assert_eq!(
            whole(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello").unwrap(),
            want
        );
        assert_eq!(
            whole(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nhel\r\n2;x=y\r\nlo\r\n0\r\n\r\n").unwrap(),
            want
        );
        assert_eq!(whole(b"HTTP/1.0 200 OK\r\n\r\nhello").unwrap(), want);
    }

    #[test]
    fn a_kept_alive_connection_reads_one_answer_then_the_next() {
        let two = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nabHTTP/1.1 401 No\r\nTransfer-Encoding: chunked\r\n\r\n1\r\nc\r\n0\r\nX-T: 1\r\n\r\n";
        let (a, used) = parse(two, 1024, false).unwrap().unwrap();
        assert_eq!((a.status, a.body.as_slice()), (200, &b"ab"[..]));
        let (b, used2) = parse(&two[used..], 1024, false).unwrap().unwrap();
        assert_eq!((b.status, b.body.as_slice()), (401, &b"c"[..]));
        assert_eq!(used + used2, two.len());
    }

    #[test]
    fn half_an_answer_waits_while_open_and_is_cut_short_once_closed() {
        for half in [
            &b"HTTP/1.1 200 OK\r\nContent-Le"[..],
            b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhel",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhel",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n",
        ] {
            assert_eq!(parse(half, 1024, false), Ok(None));
            assert_eq!(parse(half, 1024, true), Err(Refusal::CutShort));
        }
    }

    #[test]
    fn what_could_be_framed_two_ways_or_is_too_long_is_refused() {
        assert_eq!(
            whole(b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n"),
            Err(Refusal::NotHttp)
        );
        assert_eq!(
            whole(b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\nContent-Length: 2\r\n\r\nab"),
            Err(Refusal::NotHttp)
        );
        assert_eq!(
            whole(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: gzip\r\n\r\n"),
            Err(Refusal::Encoding)
        );
        assert_eq!(
            whole(b"HTTP/1.1 200 OK\r\nContent-Length: 2000\r\n\r\n"),
            Err(Refusal::TooLarge)
        );
        assert_eq!(
            whole(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nFFFFFFFFFFFFFFFFF\r\n"),
            Err(Refusal::NotHttp)
        );
        assert_eq!(whole(b"SSH-2.0-OpenSSH\r\n\r\n"), Err(Refusal::NotHttp));
        assert_eq!(whole(b"HTTP/2 200\r\n\r\n"), Err(Refusal::NotHttp));
    }

    #[test]
    fn a_chunk_line_that_never_ends_is_refused_once_it_passes_the_cap() {
        let mut raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
        raw.extend(std::iter::repeat_n(b'a', 70_000));
        assert!(matches!(parse(&raw, 100, false), Err(Refusal::TooLarge)));
        let mut trailers = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n".to_vec();
        trailers.extend(std::iter::repeat_n(b"X: y\r\n".as_slice(), 12_000).flatten());
        assert!(matches!(
            parse(&trailers, 100, false),
            Err(Refusal::TooLarge)
        ));
    }

    #[test]
    fn a_signed_length_or_chunk_size_is_no_number() {
        assert!(matches!(
            parse(
                b"HTTP/1.1 200 OK\r\nContent-Length: +2\r\n\r\nhi",
                100,
                true
            ),
            Err(Refusal::NotHttp)
        ));
        assert!(matches!(
            parse(
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n+2\r\nhi\r\n0\r\n\r\n",
                100,
                true
            ),
            Err(Refusal::NotHttp)
        ));
    }
}
