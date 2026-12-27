//! A small HTTP/1.1 client for printers: one request per connection (no
//! keep-alive assumption), `Content-Length` or chunked request bodies,
//! `Content-Length`, chunked or close-delimited responses, `100 Continue`
//! skipped, hard caps on the head, the header count and the body.

use crate::tls::Conn;
use axross_printer_core::{Error, Result};
use std::io::{BufRead, BufReader, Cursor, Read, Write};

pub const MAX_HEAD: usize = 64 * 1024;
pub const MAX_HEADERS: usize = 100;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Head {
    pub status: u16,
    pub reason: String,
    pub headers: Vec<(String, String)>,
}

impl Head {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
    pub fn chunked(&self) -> bool {
        self.header("transfer-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("chunked"))
    }
    pub fn content_length(&self) -> Option<u64> {
        self.header("content-length").and_then(|v| v.trim().parse().ok())
    }
}

/// Parse a response head out of `buf`. `Ok(None)`: the head is not complete
/// yet. `Ok(Some((head, used)))`: `used` bytes belong to the head.
pub fn parse_head(buf: &[u8]) -> Result<Option<(Head, usize)>> {
    let end = match buf.windows(4).position(|w| w == b"\r\n\r\n") {
        Some(i) => i + 4,
        None => {
            // tolerate bare LF line ends of sloppy firmware
            match buf.windows(2).position(|w| w == b"\n\n") {
                Some(i) => i + 2,
                None if buf.len() > MAX_HEAD => return Err(Error::Protocol("HTTP head too long".into())),
                None => return Ok(None),
            }
        }
    };
    if end > MAX_HEAD {
        return Err(Error::Protocol("HTTP head too long".into()));
    }
    let text = String::from_utf8_lossy(&buf[..end]);
    let mut lines = text.split('\n').map(|l| l.trim_end_matches('\r'));
    let status_line = lines.next().unwrap_or("");
    let mut parts = status_line.splitn(3, ' ');
    let proto = parts.next().unwrap_or("");
    if !proto.starts_with("HTTP/1.") {
        return Err(Error::Protocol(format!(
            "not an HTTP answer: {:?}",
            axross_printer_core::text::sanitize(status_line, 40)
        )));
    }
    let status: u16 = parts
        .next()
        .and_then(|s| s.parse().ok())
        .filter(|s| (100..600).contains(s))
        .ok_or_else(|| Error::Protocol("bad HTTP status".into()))?;
    let reason = axross_printer_core::text::sanitize(parts.next().unwrap_or(""), 80);
    let mut headers = Vec::new();
    for l in lines {
        if l.is_empty() {
            break;
        }
        if headers.len() >= MAX_HEADERS {
            return Err(Error::Protocol("too many HTTP headers".into()));
        }
        if let Some((k, v)) = l.split_once(':') {
            headers.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    Ok(Some((Head { status, reason, headers }, end)))
}

fn read_line_limited<R: BufRead>(r: &mut R, max: usize) -> Result<String> {
    let mut line = Vec::new();
    loop {
        let (done, used) = {
            let buf = r.fill_buf().map_err(Error::from)?;
            if buf.is_empty() {
                return Err(Error::Protocol("HTTP body ended inside a chunk header".into()));
            }
            match buf.iter().position(|&b| b == b'\n') {
                Some(i) => {
                    line.extend_from_slice(&buf[..i]);
                    (true, i + 1)
                }
                None => {
                    line.extend_from_slice(buf);
                    (false, buf.len())
                }
            }
        };
        r.consume(used);
        if line.len() > max {
            return Err(Error::Protocol("HTTP chunk line too long".into()));
        }
        if done {
            break;
        }
    }
    Ok(String::from_utf8_lossy(&line).trim_end_matches('\r').to_string())
}

/// Decode a chunked body (up to `max` decoded bytes).
pub fn read_chunked<R: BufRead>(r: &mut R, max: usize) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let line = read_line_limited(r, 128)?;
        let size_str = line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_str, 16).map_err(|_| Error::Protocol("bad chunk size".into()))?;
        if size == 0 {
            // trailers
            for _ in 0..100 {
                if read_line_limited(r, 1024)?.is_empty() {
                    break;
                }
            }
            return Ok(out);
        }
        if out.len().saturating_add(size) > max {
            return Err(Error::Protocol("HTTP body larger than the limit".into()));
        }
        let start = out.len();
        out.resize(start + size, 0);
        r.read_exact(&mut out[start..]).map_err(Error::from)?;
        // the CRLF after the chunk (lenient when a printer leaves it out at EOF)
        let mut crlf = [0u8; 2];
        let mut got = 0;
        while got < 2 {
            let b = r.fill_buf().map_err(Error::from)?;
            if b.is_empty() {
                break;
            }
            let n = b.len().min(2 - got);
            if b[0] != b'\r' && b[0] != b'\n' {
                break;
            }
            crlf[got..got + n].copy_from_slice(&b[..n]);
            r.consume(n);
            got += n;
        }
    }
}

pub enum Body {
    Bytes(Vec<u8>),
    /// A reader and its length (None: sent chunked).
    Stream(Box<dyn Read + Send>, Option<u64>),
}

pub struct Request {
    pub path: String,
    pub host: String,
    pub headers: Vec<(String, String)>,
    pub body: Body,
    /// Send `Expect: 100-continue` and wait a moment for the printer's word
    /// before the (large) body goes out: a 401, 413 or 426 then arrives
    /// before the upload, not after it.
    pub expect_continue: bool,
}

/// How long to wait for `100 Continue` (or an early final answer); a printer
/// that says nothing gets the body after this (RFC 9110 10.1.1).
pub const EXPECT_WAIT: std::time::Duration = std::time::Duration::from_millis(1500);

pub struct Response {
    pub head: Head,
    pub body: Vec<u8>,
}

fn write_head(conn: &mut Conn, req: &Request, len: Option<u64>) -> std::io::Result<()> {
    let mut h = format!(
        "POST {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: axross-printer\r\nConnection: close\r\n",
        req.path, req.host
    );
    for (k, v) in &req.headers {
        h.push_str(&format!("{k}: {v}\r\n"));
    }
    if req.expect_continue {
        h.push_str("Expect: 100-continue\r\n");
    }
    match len {
        Some(n) => h.push_str(&format!("Content-Length: {n}\r\n")),
        None => h.push_str("Transfer-Encoding: chunked\r\n"),
    }
    h.push_str("\r\n");
    conn.write_all(h.as_bytes())
}

fn write_body(conn: &mut Conn, body: Body) -> std::io::Result<()> {
    match body {
        Body::Bytes(b) => conn.write_all(&b),
        Body::Stream(mut r, Some(n)) => {
            let mut left = n;
            let mut buf = vec![0u8; 32 * 1024];
            while left > 0 {
                let want = buf.len().min(left as usize);
                let got = r.read(&mut buf[..want])?;
                if got == 0 {
                    return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "the document ended early"));
                }
                conn.write_all(&buf[..got])?;
                left -= got as u64;
            }
            Ok(())
        }
        Body::Stream(mut r, None) => {
            let mut buf = vec![0u8; 32 * 1024];
            loop {
                let got = r.read(&mut buf)?;
                if got == 0 {
                    return conn.write_all(b"0\r\n\r\n");
                }
                conn.write_all(format!("{got:x}\r\n").as_bytes())?;
                conn.write_all(&buf[..got])?;
                conn.write_all(b"\r\n")?;
            }
        }
    }
}

/// Send the request and read the answer. A printer that answers early and
/// closes while we still send (an error status) still has its answer read.
pub fn exchange(conn: &mut Conn, req: Request, max_body: usize) -> Result<Response> {
    let len = match &req.body {
        Body::Bytes(b) => Some(b.len() as u64),
        Body::Stream(_, l) => *l,
    };
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 4096];
    let mut send_err = write_head(conn, &req, len).and_then(|_| conn.flush()).err();
    let mut upload = send_err.is_none();
    if upload && req.expect_continue {
        // wait for `100 Continue`, or for a final answer that makes the
        // upload pointless; silence is a go-ahead
        conn.set_idle(Some(EXPECT_WAIT));
        loop {
            match parse_head(&buf)? {
                Some((h, used)) if h.status == 100 => {
                    buf.drain(..used);
                    break;
                }
                Some(_) => {
                    upload = false;
                    break;
                }
                None => {}
            }
            match conn.read(&mut chunk) {
                Ok(0) => {
                    upload = false;
                    break;
                }
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                Err(e) if matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock) => break,
                Err(e) => {
                    send_err = Some(e);
                    upload = false;
                    break;
                }
            }
        }
        conn.set_idle(Some(std::time::Duration::from_secs(60)));
    }
    if upload {
        send_err = write_body(conn, req.body).and_then(|_| conn.flush()).err();
    }
    let (head, used) = loop {
        match parse_head(&buf)? {
            Some((h, used)) if h.status == 100 => {
                buf.drain(..used);
                continue;
            }
            Some(x) => break x,
            None => {}
        }
        let n = match conn.read(&mut chunk) {
            Ok(n) => n,
            Err(e) => {
                // a failed send is the better explanation
                let e = send_err.take().unwrap_or(e);
                return Err(crate::net::map_io(e, "the printer"));
            }
        };
        if n == 0 {
            if let Some(e) = send_err.take() {
                return Err(crate::net::map_io(e, "sending the document"));
            }
            return Err(Error::Unreachable("the printer closed the connection without an answer".into()));
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let rest = buf.split_off(used);
    let reader = BufReader::new(Cursor::new(rest).chain(&mut *conn));
    let mut reader = reader;
    let body = if head.chunked() {
        read_chunked(&mut reader, max_body)?
    } else if let Some(n) = head.content_length() {
        if n > max_body as u64 {
            return Err(Error::Protocol("HTTP body larger than the limit".into()));
        }
        let mut b = vec![0u8; n as usize];
        reader.read_exact(&mut b).map_err(Error::from)?;
        b
    } else {
        let mut b = Vec::new();
        (&mut reader).take(max_body as u64 + 1).read_to_end(&mut b).map_err(Error::from)?;
        if b.len() > max_body {
            return Err(Error::Protocol("HTTP body larger than the limit".into()));
        }
        b
    };
    Ok(Response { head, body })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn head_parsing() {
        let raw = b"HTTP/1.1 200 OK\r\nContent-Type: application/ipp\r\nContent-Length: 5\r\n\r\nhello";
        let (h, used) = parse_head(raw).unwrap().unwrap();
        assert_eq!((h.status, h.content_length()), (200, Some(5)));
        assert_eq!(&raw[used..], b"hello");
        assert!(parse_head(b"HTTP/1.1 200 OK\r\nA: b\r\n").unwrap().is_none());
        assert!(parse_head(b"GARBAGE\r\n\r\n").is_err());
        assert!(parse_head(b"HTTP/1.1 999 X\r\n\r\n").is_err());
        let mut big = b"HTTP/1.1 200 OK\r\n".to_vec();
        big.extend(std::iter::repeat_n(b'a', MAX_HEAD + 10));
        assert!(parse_head(&big).is_err());
        let mut many = b"HTTP/1.1 200 OK\r\n".to_vec();
        for _ in 0..200 {
            many.extend_from_slice(b"X: y\r\n");
        }
        many.extend_from_slice(b"\r\n");
        assert!(parse_head(&many).is_err());
    }

    #[test]
    fn chunked_bodies() {
        let mut r = BufReader::new(&b"5\r\nhello\r\n6;ext=1\r\n world\r\n0\r\nTrailer: x\r\n\r\n"[..]);
        assert_eq!(read_chunked(&mut r, 100).unwrap(), b"hello world");
        let mut r = BufReader::new(&b"5\r\nhello\r\n0\r\n\r\n"[..]);
        assert!(read_chunked(&mut r, 3).is_err());
        let mut r = BufReader::new(&b"zz\r\n"[..]);
        assert!(read_chunked(&mut r, 100).is_err());
        let mut r = BufReader::new(&b"5\r\nhel"[..]);
        assert!(read_chunked(&mut r, 100).is_err());
        let mut r = BufReader::new(&b"ffffffffff\r\n"[..]);
        assert!(read_chunked(&mut r, 100).is_err());
    }

    #[test]
    fn mutated_heads_and_chunks_never_panic() {
        let base = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Length: 5\r\n\r\n5\r\nhello\r\n0\r\n\r\n"
            .to_vec();
        let mut seed = 99u32;
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        for _ in 0..20000 {
            let mut m = base.clone();
            for _ in 0..3 {
                let i = rnd() as usize % m.len();
                m[i] = rnd() as u8;
            }
            if let Ok(Some((_, used))) = parse_head(&m) {
                let mut r = BufReader::new(&m[used..]);
                let _ = read_chunked(&mut r, 1000);
            }
        }
    }
}
