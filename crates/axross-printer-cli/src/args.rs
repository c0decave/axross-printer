//! A small argument parser: each command declares its options; anything
//! unknown is an error (exit 2). No external crate.

use axross_printer_core::{Error, Result};
use std::collections::HashMap;

pub struct Spec {
    /// (long name, short name or ' ', takes a value)
    pub opts: &'static [(&'static str, char, bool)],
}

#[derive(Debug, Default)]
pub struct Parsed {
    pub pos: Vec<String>,
    vals: HashMap<String, Vec<String>>,
}

impl Parsed {
    pub fn flag(&self, n: &str) -> bool {
        self.vals.contains_key(n)
    }
    pub fn get(&self, n: &str) -> Option<&str> {
        self.vals.get(n).and_then(|v| v.last()).map(String::as_str)
    }
    pub fn all(&self, n: &str) -> Vec<&str> {
        self.vals.get(n).map(|v| v.iter().map(String::as_str).collect()).unwrap_or_default()
    }
    pub fn num(&self, n: &str) -> Result<Option<u64>> {
        match self.get(n) {
            None => Ok(None),
            Some(v) => v.parse().map(Some).map_err(|_| Error::Usage(format!("--{n}: a number, not {v:?}"))),
        }
    }
}

pub fn parse(args: &[String], spec: &Spec) -> Result<Parsed> {
    let mut p = Parsed::default();
    let mut i = 0;
    let mut only_pos = false;
    while i < args.len() {
        let a = &args[i];
        i += 1;
        if only_pos || a == "-" || !a.starts_with('-') {
            p.pos.push(a.clone());
            continue;
        }
        if a == "--" {
            only_pos = true;
            continue;
        }
        let (name, inline): (String, Option<String>) = if let Some(l) = a.strip_prefix("--") {
            match l.split_once('=') {
                Some((n, v)) => (n.to_string(), Some(v.to_string())),
                None => (l.to_string(), None),
            }
        } else {
            let c = a.chars().nth(1).unwrap_or(' ');
            let Some((long, _, _)) = spec.opts.iter().find(|(_, s, _)| *s == c && c != ' ') else {
                return Err(Error::Usage(format!("unknown option {a}")));
            };
            // -Pname or -P name
            let rest = &a[2..];
            (long.to_string(), (!rest.is_empty()).then(|| rest.to_string()))
        };
        let Some((_, _, takes)) = spec.opts.iter().find(|(l, _, _)| *l == name) else {
            return Err(Error::Usage(format!("unknown option --{name}")));
        };
        let entry = p.vals.entry(name.clone()).or_default();
        if *takes {
            let v = match inline {
                Some(v) => v,
                None => {
                    let v = args.get(i).ok_or_else(|| Error::Usage(format!("--{name} needs a value")))?.clone();
                    i += 1;
                    v
                }
            };
            entry.push(v);
        } else {
            if inline.is_some() {
                return Err(Error::Usage(format!("--{name} takes no value")));
            }
            entry.push(String::new());
        }
    }
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Spec = Spec { opts: &[("printer", 'P', true), ("copies", 'n', true), ("json", ' ', false), ("color", ' ', false)] };

    fn v(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parses_forms() {
        let p = parse(&v(&["a.pdf", "-P", "office", "--copies=3", "--json", "b.pdf", "-Pother"]), &S).unwrap();
        assert_eq!(p.pos, ["a.pdf", "b.pdf"]);
        assert_eq!(p.get("printer"), Some("other"));
        assert_eq!(p.num("copies").unwrap(), Some(3));
        assert!(p.flag("json") && !p.flag("color"));
        assert_eq!(p.all("printer"), ["office", "other"]);
    }

    #[test]
    fn errors() {
        assert!(parse(&v(&["--nope"]), &S).is_err());
        assert!(parse(&v(&["-x"]), &S).is_err());
        assert!(parse(&v(&["-P"]), &S).is_err());
        assert!(parse(&v(&["--json=1"]), &S).is_err());
        let p = parse(&v(&["--copies", "x"]), &S).unwrap();
        assert!(p.num("copies").is_err());
        let p = parse(&v(&["--", "-P", "x"]), &S).unwrap();
        assert_eq!(p.pos, ["-P", "x"]);
    }
}
