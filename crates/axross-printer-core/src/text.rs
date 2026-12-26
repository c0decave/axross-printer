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
    fn sizes() {
        assert_eq!(human_bytes(10), "10 B");
        assert_eq!(human_bytes(2048), "2.0 KiB");
    }
}
