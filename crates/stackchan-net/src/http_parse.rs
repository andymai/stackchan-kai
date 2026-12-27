//! Byte-level helpers for the firmware's HTTP server and clients.
//!
//! These live here (not in `stackchan-firmware`) so they get host-side
//! `cargo test` coverage. The firmware crate compiles only for
//! `xtensa-esp32s3-none-elf` and its `cfg(test)` modules are not
//! exercised by `just check` or by CI — keeping the parsing edges in
//! a host-testable crate is the difference between "pinned" and
//! "documented but never run."
//!
//! Functions here are deliberately small and protocol-specific
//! (`header_block`, `parse_content_length`, `parse_bearer_token`,
//! `ct_eq`, `status_reason`, [`BodyLimit`]) plus a few generic byte
//! helpers the firmware currently uses (`find_subsequence`,
//! `split_once`, `trim_ascii`). The firmware's
//! `net::http` module owns the higher-level state machine and maps
//! [`ParseError`] into its own `HttpError` surface.

/// Generic parse failure for the helpers that can fail. Kept unit-
/// shaped because the firmware only ever needs to know whether the
/// input was malformed; the route handler maps to `400 Bad Request`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParseError;

/// The header lines of a request, without the request line and the
/// blank line that ends the headers.
///
/// `line_end` is the offset of the first `\r\n`, and `header_end` the
/// offset of the first `\r\n\r\n`. A request with no headers has both
/// at the same offset, and its header block is empty.
#[must_use]
pub fn header_block(request: &[u8], line_end: usize, header_end: usize) -> &[u8] {
    request.get(line_end + 2..header_end).unwrap_or_default()
}

/// Parse the `Content-Length` header value out of a header block.
///
/// Returns `Ok(0)` when the header is absent — correct for `GET`
/// and 0-body `POST` requests. Returns [`ParseError`] when the
/// header is present but not a valid non-negative integer.
///
/// Header name compare is case-insensitive (RFC 9110 §5.1). The
/// first match wins on duplicate headers; the firmware's request
/// surface is small enough that strict de-duplication isn't worth
/// the bytes.
///
/// # Errors
///
/// [`ParseError`] when a `Content-Length` header is present but
/// can't be parsed as `usize`.
pub fn parse_content_length(headers: &[u8]) -> Result<usize, ParseError> {
    declared_content_length(headers).map(Option::unwrap_or_default)
}

/// [`parse_content_length`], but with `None` for an absent header.
///
/// A client needs the difference: a declared `0` is an empty body, and
/// a response without the header ends when the peer closes.
///
/// # Errors
///
/// See [`parse_content_length`].
pub fn declared_content_length(headers: &[u8]) -> Result<Option<usize>, ParseError> {
    for line in headers.split(|&b| b == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let Some((name, value)) = split_once(line, b':') else {
            continue;
        };
        if !name.eq_ignore_ascii_case(b"content-length") {
            continue;
        }
        let value = trim_ascii(value);
        // RFC 9110 §8.6: `Content-Length = 1*DIGIT`. `usize::from_str`
        // accepts a leading `+`, which would otherwise leak through;
        // enforce digits-only here so the wire shape is spec-tight.
        if value.is_empty() || !value.iter().all(u8::is_ascii_digit) {
            return Err(ParseError);
        }
        let s = core::str::from_utf8(value).map_err(|_| ParseError)?;
        return s.parse::<usize>().map(Some).map_err(|_| ParseError);
    }
    Ok(None)
}

/// Whether `target` can go into a request line as a path on the
/// connected host (RFC 9112 §3.2.1, origin-form).
#[must_use]
pub fn is_origin_form(target: &str) -> bool {
    target.starts_with('/') && target.bytes().all(|b| b.is_ascii_graphic())
}

/// How many bytes of a response body a client reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BodyLimit {
    /// `Content-Length`, or `None` when the body ends at the close of
    /// the connection.
    declared: Option<usize>,
    /// Largest body that the client keeps.
    cap: usize,
}

impl BodyLimit {
    /// First allocation for a body of unknown length.
    const UNKNOWN_LEN_ALLOC: usize = 64 * 1024;

    /// Limit for the body that follows the response `headers`.
    ///
    /// # Errors
    ///
    /// See [`parse_content_length`].
    pub fn new(headers: &[u8], cap: usize) -> Result<Self, ParseError> {
        declared_content_length(headers).map(|declared| Self { declared, cap })
    }

    /// Stop after this many bytes, or at the close of the connection.
    #[must_use]
    pub fn max_len(&self) -> usize {
        self.declared.unwrap_or(self.cap).min(self.cap)
    }

    /// Buffer size to allocate before the first read.
    #[must_use]
    pub fn first_alloc(&self) -> usize {
        self.declared
            .unwrap_or(Self::UNKNOWN_LEN_ALLOC)
            .min(self.cap)
    }

    /// Whether the client dropped a part of the body after it read
    /// `received` bytes. For a body of unknown length, a body that
    /// fills the cap counts as cut.
    #[must_use]
    pub fn is_cut(&self, received: usize) -> bool {
        received >= self.max_len() && self.declared.is_none_or(|len| len > self.cap)
    }
}

/// Parse the `Authorization: Bearer <token>` header value out of a
/// header block.
///
/// Returns `Some(token)` if a Bearer credential is present, `None`
/// otherwise. Header name compare is case-insensitive (RFC 9110 §5.1).
/// Scheme compare is also case-insensitive — RFC 6750 says the
/// `Authorization` field uses the standard `auth-scheme` token
/// production, which is case-insensitive.
///
/// Whitespace between scheme and token is collapsed; leading and
/// trailing whitespace on the token are stripped. The token itself
/// is not further validated; the caller compares against the
/// configured value with [`ct_eq`].
#[must_use]
pub fn parse_bearer_token(headers: &[u8]) -> Option<&str> {
    for line in headers.split(|&b| b == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let Some((name, value)) = split_once(line, b':') else {
            continue;
        };
        if !name.eq_ignore_ascii_case(b"authorization") {
            continue;
        }
        let value = trim_ascii(value);
        let Some(scheme_end) = value.iter().position(|&b| b == b' ') else {
            // Header is malformed (no scheme/token split). Skip and
            // see if a later `Authorization` line carries Bearer.
            continue;
        };
        let (scheme, rest) = value.split_at(scheme_end);
        if !scheme.eq_ignore_ascii_case(b"bearer") {
            // Non-Bearer scheme (Basic, Digest, …). Don't bail —
            // the request might also carry a Bearer line we'd miss.
            continue;
        }
        let token = trim_ascii(rest);
        if token.is_empty() {
            // `Authorization: Bearer   ` (no token after scheme).
            // Returning `Some("")` here would let a server configured
            // with `auth.token = ""` (auth disabled) match on the
            // empty string. Skip to the next header line instead.
            continue;
        }
        return core::str::from_utf8(token).ok();
    }
    None
}

/// Reason phrase for the status line of a response.
///
/// Covers the codes that the server passes to its general response
/// writers. `204` and `401` have writers of their own.
#[must_use]
pub const fn status_reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        413 => "Payload Too Large",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "Unknown",
    }
}

/// Constant-time byte comparison.
///
/// Folds every byte difference into a single accumulator before
/// testing equality so timing leaks from an early-exit-on-mismatch
/// loop can't reveal a prefix of the expected token. Length mismatch
/// returns immediately — leaking the token *length* is acceptable;
/// the operator chose it.
///
/// The accumulator update is wrapped in [`core::hint::black_box`] on
/// each iteration. Without it, LLVM can prove that `diff` doesn't
/// escape the function and is free to short-circuit the loop on
/// first non-zero XOR, defeating the constant-time property. This
/// isn't as strong as the inline-assembly approach `subtle` takes,
/// but the threat model is LAN-scoped jitter swamping any
/// nanosecond-level timing window — a barrier suffices.
#[must_use]
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff: u8 = 0;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff = core::hint::black_box(diff | (x ^ y));
    }
    core::hint::black_box(diff) == 0
}

/// Index of the first occurrence of `needle` in `haystack`, or `None`.
///
/// Returns `None` for an empty `needle`. The underlying
/// `slice::windows(0)` panics, and as a public crate API this would
/// be a footgun for downstream callers — a vacuous "found at every
/// position" result isn't useful, and a panic is worse than `None`.
#[must_use]
pub fn find_subsequence(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Split `slice` at the first occurrence of `delim`. Returns `None`
/// if the delimiter is absent.
#[must_use]
pub fn split_once(slice: &[u8], delim: u8) -> Option<(&[u8], &[u8])> {
    let idx = slice.iter().position(|&b| b == delim)?;
    Some((&slice[..idx], &slice[idx + 1..]))
}

/// Strip ASCII whitespace from both ends of `slice`.
#[must_use]
pub fn trim_ascii(slice: &[u8]) -> &[u8] {
    let start = slice
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(slice.len());
    let end = slice
        .iter()
        .rposition(|b| !b.is_ascii_whitespace())
        .map_or(start, |i| i + 1);
    &slice[start..end]
}

#[cfg(test)]
#[allow(
    clippy::expect_used,
    reason = "test-only: a request without its delimiters should panic"
)]
mod tests {
    use super::*;

    fn headers_of(request: &[u8]) -> &[u8] {
        let line_end = find_subsequence(request, b"\r\n").expect("request line");
        let header_end = find_subsequence(request, b"\r\n\r\n").expect("blank line");
        header_block(request, line_end, header_end)
    }

    #[test]
    fn header_block_is_empty_for_a_request_without_headers() {
        let headers = headers_of(b"GET /health HTTP/1.0\r\n\r\n");
        assert_eq!(headers, b"");
        assert_eq!(parse_content_length(headers), Ok(0));
        assert_eq!(parse_bearer_token(headers), None);
    }

    #[test]
    fn header_block_leaves_out_the_request_line_and_the_body() {
        let request = b"PUT /volume HTTP/1.1\r\nHost: kai\r\nContent-Length: 2\r\n\r\n{}";
        assert_eq!(headers_of(request), b"Host: kai\r\nContent-Length: 2");
    }

    #[test]
    fn content_length_missing_defaults_to_zero() {
        let headers = b"Host: stackchan.local\r\nUser-Agent: curl/8\r\n";
        assert_eq!(parse_content_length(headers), Ok(0));
    }

    #[test]
    fn content_length_is_case_insensitive() {
        for raw in [
            "Content-Length: 42\r\n",
            "content-length: 42\r\n",
            "CONTENT-LENGTH: 42\r\n",
            "cOnTeNt-LeNgTh: 42\r\n",
        ] {
            assert_eq!(parse_content_length(raw.as_bytes()), Ok(42), "{raw}");
        }
    }

    #[test]
    fn content_length_trims_value_whitespace() {
        let headers = b"Content-Length:    99\r\n";
        assert_eq!(parse_content_length(headers), Ok(99));
    }

    #[test]
    fn content_length_rejects_non_numeric() {
        let headers = b"Content-Length: forty-two\r\n";
        assert_eq!(parse_content_length(headers), Err(ParseError));
    }

    #[test]
    fn content_length_rejects_signed_value() {
        // `usize::from_str` doesn't accept a leading `+` or `-`; pin
        // that the parser surfaces it as Malformed rather than 0.
        for raw in ["Content-Length: +5\r\n", "Content-Length: -5\r\n"] {
            assert_eq!(
                parse_content_length(raw.as_bytes()),
                Err(ParseError),
                "{raw}"
            );
        }
    }

    #[test]
    fn content_length_rejects_overflow() {
        // 2^64-ish — never fits in usize on 32- or 64-bit targets.
        let headers = b"Content-Length: 99999999999999999999\r\n";
        assert_eq!(parse_content_length(headers), Err(ParseError));
    }

    #[test]
    fn content_length_first_match_wins_on_duplicates() {
        // RFC 7230 forbids multiple Content-Length headers with
        // different values; this server takes the first match. Pin
        // the behaviour so a future change is conscious.
        let headers = b"Content-Length: 7\r\nContent-Length: 99\r\n";
        assert_eq!(parse_content_length(headers), Ok(7));
    }

    #[test]
    fn declared_content_length_tells_absent_from_zero() {
        assert_eq!(
            declared_content_length(b"HTTP/1.1 204 No Content\r\ncontent-length: 0\r\n\r\n"),
            Ok(Some(0))
        );
        assert_eq!(
            declared_content_length(b"HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\n\r\n"),
            Ok(None)
        );
        assert_eq!(
            declared_content_length(b"HTTP/1.1 200 OK\r\nContent-Lengthful: 42\r\n\r\n"),
            Ok(None)
        );
    }

    #[test]
    fn origin_form_is_a_path_without_a_host() {
        assert!(is_origin_form("/v1/audio/abc123"));
        assert!(is_origin_form("/v1/audio?id=abc123"));
        assert!(!is_origin_form("http://192.168.1.10:8080/v1/audio/abc123"));
        assert!(!is_origin_form("v1/audio/abc123"));
        assert!(!is_origin_form(""));
    }

    #[test]
    fn origin_form_cannot_end_the_request_line() {
        assert!(!is_origin_form("/v1/audio HTTP/1.1"));
        assert!(!is_origin_form("/v1/audio\r\nX-Session-Id: 1"));
    }

    /// Cap that the audio clients use.
    const CAP: usize = 1024 * 1024;

    #[test]
    fn body_without_a_length_can_fill_the_cap() {
        let limit = BodyLimit {
            declared: None,
            cap: CAP,
        };
        assert_eq!(limit.max_len(), CAP);
        assert_eq!(limit.first_alloc(), 64 * 1024);
        assert!(!limit.is_cut(200_000));
        assert!(limit.is_cut(CAP));
    }

    #[test]
    fn body_without_a_length_respects_a_small_cap() {
        let limit = BodyLimit {
            declared: None,
            cap: 1000,
        };
        assert_eq!(limit.max_len(), 1000);
        assert_eq!(limit.first_alloc(), 1000);
    }

    #[test]
    fn body_with_a_length_stops_at_that_length() {
        let limit = BodyLimit {
            declared: Some(42),
            cap: CAP,
        };
        assert_eq!(limit.max_len(), 42);
        assert_eq!(limit.first_alloc(), 42);
        assert!(!limit.is_cut(42));
    }

    #[test]
    fn body_over_the_cap_is_cut() {
        let limit = BodyLimit {
            declared: Some(42),
            cap: 40,
        };
        assert_eq!(limit.max_len(), 40);
        assert_eq!(limit.first_alloc(), 40);
        assert!(limit.is_cut(40));
        assert!(!limit.is_cut(12));
    }

    #[test]
    fn body_limit_takes_the_length_from_the_headers() {
        assert_eq!(
            BodyLimit::new(b"HTTP/1.1 200 OK\r\nContent-Length: 42\r\n\r\n", CAP),
            Ok(BodyLimit {
                declared: Some(42),
                cap: CAP,
            })
        );
        assert_eq!(
            BodyLimit::new(b"HTTP/1.1 200 OK\r\nContent-Length: x\r\n\r\n", CAP),
            Err(ParseError)
        );
    }

    #[test]
    fn bearer_token_extracts_value() {
        let headers = b"Host: stackchan.local\r\nAuthorization: Bearer abc123\r\n";
        assert_eq!(parse_bearer_token(headers), Some("abc123"));
    }

    #[test]
    fn bearer_scheme_and_header_are_case_insensitive() {
        for raw in [
            "authorization: Bearer xyz\r\n",
            "AUTHORIZATION: BEARER xyz\r\n",
            "Authorization: bearer xyz\r\n",
        ] {
            assert_eq!(parse_bearer_token(raw.as_bytes()), Some("xyz"), "{raw}");
        }
    }

    #[test]
    fn bearer_token_absent_returns_none() {
        let headers = b"Host: stackchan.local\r\nUser-Agent: curl/8\r\n";
        assert_eq!(parse_bearer_token(headers), None);
    }

    #[test]
    fn bearer_token_rejects_other_schemes() {
        for raw in [
            "Authorization: Basic dXNlcjpwYXNz\r\n",
            "Authorization: Digest realm=test\r\n",
        ] {
            assert_eq!(parse_bearer_token(raw.as_bytes()), None, "{raw}");
        }
    }

    #[test]
    fn bearer_token_handles_extra_whitespace() {
        let headers = b"Authorization:    Bearer    spaced-token   \r\n";
        assert_eq!(parse_bearer_token(headers), Some("spaced-token"));
    }

    #[test]
    fn bearer_token_skips_past_non_bearer_scheme() {
        // RFC 9110 §11.6.2 lets a request carry multiple
        // `Authorization`-like fields; if the first is `Basic` or
        // `Digest`, the parser must keep scanning for a Bearer
        // line rather than giving up.
        let headers = b"Authorization: Basic dXNlcjpwYXNz\r\nAuthorization: Bearer real-token\r\n";
        assert_eq!(parse_bearer_token(headers), Some("real-token"));
    }

    #[test]
    fn bearer_token_skips_malformed_header_to_find_valid_one() {
        // A first `Authorization` with no scheme/token split (no
        // space) is malformed — keep scanning rather than bailing.
        let headers = b"Authorization: malformed\r\nAuthorization: Bearer ok\r\n";
        assert_eq!(parse_bearer_token(headers), Some("ok"));
    }

    #[test]
    fn status_reason_names_each_status_the_server_sends() {
        for (status, reason) in [
            (200, "OK"),
            (202, "Accepted"),
            (400, "Bad Request"),
            (403, "Forbidden"),
            (404, "Not Found"),
            (405, "Method Not Allowed"),
            (409, "Conflict"),
            (413, "Payload Too Large"),
            (431, "Request Header Fields Too Large"),
            (500, "Internal Server Error"),
            (503, "Service Unavailable"),
        ] {
            assert_eq!(status_reason(status), reason, "status {status}");
        }
    }

    #[test]
    fn status_reason_does_not_call_an_unknown_status_ok() {
        assert_eq!(status_reason(418), "Unknown");
    }

    #[test]
    fn ct_eq_reports_equality_and_diff() {
        assert!(ct_eq(b"abc", b"abc"));
        assert!(!ct_eq(b"abc", b"abd"));
        assert!(!ct_eq(b"abc", b"ab"));
        assert!(!ct_eq(b"", b"a"));
        assert!(ct_eq(b"", b""));
    }

    #[test]
    fn find_subsequence_locates_or_misses() {
        assert_eq!(find_subsequence(b"abcdef", b"cd"), Some(2));
        assert_eq!(find_subsequence(b"abcdef", b"xy"), None);
        assert_eq!(find_subsequence(b"abc", b"abcd"), None);
    }

    #[test]
    fn find_subsequence_returns_none_for_empty_needle() {
        // `slice::windows(0)` panics; the public API caps that off
        // by returning `None` instead of letting the panic escape.
        assert_eq!(find_subsequence(b"abc", b""), None);
        assert_eq!(find_subsequence(b"", b""), None);
    }

    #[test]
    fn split_once_partitions_on_first_delim() {
        assert_eq!(
            split_once(b"key: value", b':'),
            Some((b"key".as_slice(), b" value".as_slice()))
        );
        assert_eq!(
            split_once(b"a:b:c", b':'),
            Some((b"a".as_slice(), b"b:c".as_slice()))
        );
        assert_eq!(
            split_once(b":empty", b':'),
            Some((b"".as_slice(), b"empty".as_slice()))
        );
        assert_eq!(split_once(b"none", b':'), None);
    }

    #[test]
    fn trim_ascii_strips_both_sides() {
        assert_eq!(trim_ascii(b"  hello  "), b"hello");
        assert_eq!(trim_ascii(b"\t\rkey\n "), b"key");
        assert_eq!(trim_ascii(b"   "), b"");
        assert_eq!(trim_ascii(b"clean"), b"clean");
    }

    #[test]
    fn parse_bearer_token_skips_empty_token_after_scheme() {
        // `Authorization: Bearer   ` (no token) used to return
        // `Some("")`. With `auth.token = ""` (auth disabled) the
        // empty-string match would pass. Skip the malformed line
        // and see if a later header carries a real Bearer.
        let headers = b"Authorization: Bearer   \r\nAuthorization: Bearer real-token\r\n";
        assert_eq!(parse_bearer_token(headers), Some("real-token"));

        // No follow-up header — nothing else to fall back to.
        let headers = b"Authorization: Bearer   \r\n";
        assert_eq!(parse_bearer_token(headers), None);
    }
}
