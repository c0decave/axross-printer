//! The catalogs of the tool: complete in all four languages, no key unused, no key without a
//! catalog entry, the plural forms of Polish where counts appear.

use crate::i18n::testing::*;
use crate::i18n::{Lang, Value, format_text, plural_int};

fn allow() -> Vec<(String, String)> {
    parse_allow(include_str!("../i18n/allow.txt"))
}

#[test]
fn the_catalogs_are_complete_in_de_en_pl_and_es() {
    let pairs: Vec<_> = crate::CATALOGS.to_vec();
    let rep = check(&pairs, &allow());
    assert!(rep.errors.is_empty(), "{:#?}", rep.errors);
    // (no warning either: a text equal to English must be listed in allow.txt on purpose)
    assert!(rep.warnings.is_empty(), "{:#?}", rep.warnings);
}

#[test]
fn no_catalog_key_is_unused_and_no_used_key_is_missing() {
    let pairs: Vec<_> = crate::CATALOGS.to_vec();
    let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let used = used_keys_any_layout(&crates);
    let unused = unused_keys(&pairs, &used, &allow());
    assert!(unused.is_empty(), "keys no source uses: {unused:#?}");
    // every key a source names is in the English catalog (or is the base of a plural key)
    let en = crate::CATALOGS.iter().find(|(l, _)| *l == Lang::En).map(|(_, s)| *s).unwrap();
    let have: std::collections::BTreeSet<String> =
        crate::i18n::parse(en).unwrap().into_iter().map(|(_, k, _)| base_of(&k).0.to_string()).collect();
    let missing: Vec<&String> = used.iter().filter(|k| !have.contains(k.as_str()) && k.contains('.')).collect();
    assert!(missing.is_empty(), "keys no catalog has: {missing:#?}");
}

/// Like the kit's `used_keys`, but a key may stand on the line after `t!(` (rustfmt breaks long calls).
fn used_keys_any_layout(dir: &std::path::Path) -> std::collections::BTreeSet<String> {
    let mut out = std::collections::BTreeSet::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                if p.file_name().is_some_and(|n| n != "target") {
                    stack.push(p);
                }
            } else if p.extension().is_some_and(|x| x == "rs")
                && p.file_name().is_some_and(|n| n != "i18n.rs")
                && let Ok(text) = std::fs::read_to_string(&p)
            {
                for pat in [concat!("t", "!("), concat!("t", "r(")] {
                    let mut rest = text.as_str();
                    while let Some(at) = rest.find(pat) {
                        let before = rest[..at].chars().next_back();
                        rest = &rest[at + pat.len()..];
                        if before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                            continue;
                        }
                        if let Some(lit) = rest.trim_start().strip_prefix('\u{22}')
                            && let Some(end) = lit.find('\u{22}')
                        {
                            out.insert(lit[..end].to_string());
                        }
                    }
                }
            }
        }
    }
    out
}

/// The text of a plural key for `n` in `lang`, through the catalogs only (no process-wide state:
/// the other tests of the process read the global language at the same time).
fn text(lang: Lang, key: &str, n: i64) -> String {
    let src = crate::CATALOGS.iter().find(|(l, _)| *l == lang).map(|(_, s)| *s).unwrap();
    let rows = crate::i18n::parse(src).unwrap();
    let want = format!("{key}.{}", plural_int(lang, n).suffix());
    let row = rows
        .iter()
        .find(|(_, k, _)| *k == want)
        .or_else(|| rows.iter().find(|(_, k, _)| *k == format!("{key}.other")))
        .or_else(|| rows.iter().find(|(_, k, _)| k == key));
    format_text(&row.unwrap().2, &[("count", Value::from(n))])
}

#[test]
fn polish_counts_use_one_few_many_and_other() {
    for (n, want) in [
        (1, "1 strona"),
        (2, "2 strony"),
        (4, "4 strony"),
        (5, "5 stron"),
        (12, "12 stron"),
        (22, "22 strony"),
        (25, "25 stron"),
    ] {
        assert_eq!(text(Lang::Pl, "cli.msg.pages", n), want, "{n}");
    }
    assert_eq!(text(Lang::De, "cli.msg.pages", 1), "1 Seite");
    assert_eq!(text(Lang::De, "cli.msg.pages", 3), "3 Seiten");
    assert_eq!(text(Lang::Es, "cli.msg.pages", 1), "1 página");
    assert_eq!(text(Lang::Es, "cli.msg.pages", 0), "0 páginas");
    assert_eq!(text(Lang::En, "cli.msg.pages", 1), "1 page");
    assert_eq!(text(Lang::En, "cli.msg.pages", 2), "2 pages");
    // the file browser's "items"
    assert_eq!(text(Lang::Pl, "gui.files.deleting", 1), "Usuwanie 1 elementu");
    assert_eq!(text(Lang::Pl, "gui.files.deleting", 3), "Usuwanie 3 elementów");
}

#[test]
fn security_texts_name_the_same_things_in_every_language() {
    // the identity and certificate warnings keep their meaning: the same protocol names, options and
    // commands appear in every language (checked against the English text)
    let en = |k: &str| text(Lang::En, k, 0);
    for key in [
        "cli.hint.dynamic",
        "cli.hint.control",
        "cli.trust.changed_hint",
        "upgrade.err.usb_other_host",
        "cli.err.plain_ipp",
    ] {
        let e = en(key);
        let tokens: Vec<&str> = e
            .split_whitespace()
            .filter(|w| w.starts_with("--") || w.contains("docs/") || w.starts_with("ipp"))
            .collect();
        for l in [Lang::De, Lang::Pl, Lang::Es] {
            let t = text(l, key, 0);
            for tok in &tokens {
                let tok = tok.trim_matches(|c: char| ",.;:()`".contains(c));
                assert!(t.contains(tok), "{key} in {l:?} lacks {tok}: {t}");
            }
        }
    }
}
