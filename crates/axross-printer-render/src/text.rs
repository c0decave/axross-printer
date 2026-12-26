//! Plain text to a PDF (Courier, 10 pt) so text takes the same path as every
//! other document. Characters outside Latin-1 become `?`; tabs go to 8
//! columns; form feeds start a page. Size and page limits keep it bounded.

use pdf_writer::{Content, Finish, Name, Pdf, Rect, Ref, Str};

pub const MAX_BYTES: usize = 4 << 20;
pub const MAX_PAGES: usize = 3000;

/// Latin-1 byte of a char (WinAnsi shares its printable range).
fn latin1(c: char) -> u8 {
    match c {
        ' '..='~' => c as u8,
        '\u{a0}'..='\u{ff}' => c as u32 as u8,
        '\u{2018}' | '\u{2019}' => b'\'',
        '\u{201c}' | '\u{201d}' => b'"',
        '\u{2013}' | '\u{2014}' => b'-',
        _ => b'?',
    }
}

/// Lay the text out into pages of lines.
pub fn layout(text: &str, media_pt: (u32, u32)) -> Result<Vec<Vec<Vec<u8>>>, String> {
    if text.len() > MAX_BYTES {
        return Err(format!("text longer than {} MiB", MAX_BYTES >> 20));
    }
    let margin = 54.0;
    let cols = (((media_pt.0 as f32 - 2.0 * margin) / 6.0).floor() as usize).clamp(20, 400);
    let rows = (((media_pt.1 as f32 - 2.0 * margin) / 12.0).floor() as usize).clamp(10, 400);
    let mut pages: Vec<Vec<Vec<u8>>> = vec![Vec::new()];
    let mut push_line = |pages: &mut Vec<Vec<Vec<u8>>>, line: Vec<u8>| -> Result<(), String> {
        if pages.last().is_some_and(|p| p.len() >= rows) {
            if pages.len() >= MAX_PAGES {
                return Err(format!("more than {MAX_PAGES} pages of text"));
            }
            pages.push(Vec::new());
        }
        pages.last_mut().expect("a page").push(line);
        Ok(())
    };
    for raw in text.split('\n') {
        let raw = raw.trim_end_matches('\r');
        // form feeds break pages
        for (i, part) in raw.split('\x0c').enumerate() {
            if i > 0 {
                if pages.len() >= MAX_PAGES {
                    return Err(format!("more than {MAX_PAGES} pages of text"));
                }
                pages.push(Vec::new());
            }
            let mut line = Vec::new();
            let mut col = 0usize;
            for c in part.chars() {
                if c == '\t' {
                    let n = 8 - col % 8;
                    for _ in 0..n {
                        if col >= cols {
                            push_line(&mut pages, std::mem::take(&mut line))?;
                            col = 0;
                        }
                        line.push(b' ');
                        col += 1;
                    }
                    continue;
                }
                if c.is_control() {
                    continue;
                }
                if col >= cols {
                    push_line(&mut pages, std::mem::take(&mut line))?;
                    col = 0;
                }
                line.push(latin1(c));
                col += 1;
            }
            push_line(&mut pages, line)?;
        }
    }
    while pages.len() > 1 && pages.last().is_some_and(|p| p.iter().all(|l| l.is_empty())) {
        pages.pop();
    }
    Ok(pages)
}

pub fn text_to_pdf(text: &str, media_pt: (u32, u32)) -> Result<Vec<u8>, String> {
    let pages = layout(text, media_pt)?;
    let mut pdf = Pdf::new();
    let catalog = Ref::new(1);
    let tree = Ref::new(2);
    let font = Ref::new(3);
    pdf.catalog(catalog).pages(tree);
    pdf.type1_font(font).base_font(Name(b"Courier")).encoding_predefined(Name(b"WinAnsiEncoding"));
    let mut kids = Vec::new();
    for (i, lines) in pages.iter().enumerate() {
        let page = Ref::new(4 + 2 * i as i32);
        let content = Ref::new(5 + 2 * i as i32);
        kids.push(page);
        let mut c = Content::new();
        c.begin_text();
        c.set_font(Name(b"F1"), 10.0);
        c.set_leading(12.0);
        c.next_line(54.0, media_pt.1 as f32 - 54.0);
        for l in lines {
            c.next_line_show(Str(l));
        }
        c.end_text();
        pdf.stream(content, &c.finish());
        let mut p = pdf.page(page);
        p.parent(tree);
        p.media_box(Rect::new(0.0, 0.0, media_pt.0 as f32, media_pt.1 as f32));
        p.contents(content);
        p.resources().fonts().pair(Name(b"F1"), font);
        p.finish();
    }
    pdf.pages(tree).kids(kids.iter().copied()).count(kids.len() as i32);
    Ok(pdf.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_wraps_and_breaks_pages() {
        let l = layout("a\tb\n\nxyz\x0cnext page\n", (595, 842)).unwrap();
        assert_eq!(l.len(), 2);
        assert_eq!(l[0][0], b"a       b".to_vec());
        assert_eq!(l[0][2], b"xyz".to_vec());
        assert_eq!(l[1][0], b"next page".to_vec());
        let long = "x".repeat(200);
        let l = layout(&long, (595, 842)).unwrap();
        assert!(l[0].len() >= 2 && l[0][0].len() < 200);
        let many = "line\n".repeat(60 * 3);
        assert!(layout(&many, (595, 842)).unwrap().len() >= 3);
    }

    #[test]
    fn limits() {
        assert!(layout(&"a".repeat(MAX_BYTES + 1), (595, 842)).is_err());
        let ff = "\x0c".repeat(MAX_PAGES + 5);
        assert!(layout(&ff, (595, 842)).is_err());
    }

    #[test]
    fn non_latin_becomes_question_marks() {
        let l = layout("na\u{ef}ve \u{4e2d}\u{6587} \u{201c}q\u{201d}", (595, 842)).unwrap();
        assert_eq!(l[0][0], b"na\xefve ?? \"q\"".to_vec());
    }

    #[test]
    fn pdf_is_made() {
        let p = text_to_pdf("hello\nworld", (595, 842)).unwrap();
        assert!(p.starts_with(b"%PDF-"));
    }
}
