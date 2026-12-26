//! Text that comes from the printer or the network is shown as plain text:
//! control characters stripped, length capped (docs/DESIGN.md 5.2).

/// Strip control characters (keeping a single space for tabs and newlines)
/// and cap at `max` characters.
pub fn sanitize(s: &str, max: usize) -> String {
    let mut out = String::new();
    for (n, c) in s.chars().enumerate() {
        if n >= max {
            out.push('…');
            break;
        }
        if c == '\t' || c == '\n' || c == '\r' {
            out.push(' ');
        } else if c.is_control()
            || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200b}'..='\u{200f}')
        {
            // controls and bidi overrides could disguise what is shown
        } else {
            out.push(c);
        }
    }
    out
}

/// Like [`sanitize`], but the result is at most `max_bytes` bytes of UTF-8
/// (IPP `name` and `text` values are limited in octets, not characters). The
/// cut is made on a character boundary and marked with `…` (3 bytes).
pub fn sanitize_bytes(s: &str, max_bytes: usize) -> String {
    let clean = sanitize(s, usize::MAX);
    if clean.len() <= max_bytes {
        return clean;
    }
    let ellipsis = '…';
    let room = max_bytes.saturating_sub(ellipsis.len_utf8());
    let mut end = room.min(clean.len());
    while end > 0 && !clean.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{ellipsis}", &clean[..end])
}

/// `1.5 MiB` style sizes.
pub fn human_bytes(n: u64) -> String {
    const U: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < 3 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 { format!("{n} B") } else { format!("{v:.1} {}", U[i]) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_controls_and_caps() {
        assert_eq!(sanitize("a\u{1b}[31mb\nc", 100), "a[31mb c");
        assert_eq!(sanitize("abcdef", 3), "abc…");
        assert_eq!(sanitize("x\u{202e}y", 10), "xy");
    }

    #[test]
    fn byte_limit_is_utf8_safe() {
        assert_eq!(sanitize_bytes("abc", 255), "abc");
        for s in ["日本語".repeat(120), "😀".repeat(200), "é".repeat(300), "a".repeat(400)] {
            let r = sanitize_bytes(&s, 255);
            assert!(r.len() <= 255, "{} bytes", r.len());
            assert!(r.ends_with('…'));
            assert!(std::str::from_utf8(r.as_bytes()).is_ok());
        }
        // a name that fits exactly is untouched
        assert_eq!(sanitize_bytes(&"a".repeat(255), 255).len(), 255);
        assert_eq!(sanitize_bytes("a\u{1b}b", 255), "ab");
    }

    #[test]
    fn sizes() {
        assert_eq!(human_bytes(10), "10 B");
        assert_eq!(human_bytes(2048), "2.0 KiB");
    }
}
