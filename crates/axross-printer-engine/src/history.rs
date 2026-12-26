//! A short job history: printer, name, time, result. No content, no paths
//! beyond the name the user chose. `history.jsonl` in the config folder,
//! capped at 500 lines; clearable.

use axross_printer_core::store::Store;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub time: u64,
    pub printer: String,
    pub name: String,
    pub pages: u32,
    pub bytes: u64,
    pub job_id: Option<u32>,
    pub result: String,
}

const MAX: usize = 500;

pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub fn load(store: &Store) -> Vec<Entry> {
    let Ok(t) = std::fs::read_to_string(store.dir().join("history.jsonl")) else { return Vec::new() };
    t.lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

pub fn record(store: &Store, e: &Entry) {
    let mut all = load(store);
    all.push(e.clone());
    let skip = all.len().saturating_sub(MAX);
    let text: String = all[skip..].iter().filter_map(|e| serde_json::to_string(e).ok()).map(|l| l + "\n").collect();
    let _ = std::fs::create_dir_all(store.dir());
    let _ = std::fs::write(store.dir().join("history.jsonl"), text);
}

pub fn clear(store: &Store) {
    let _ = std::fs::remove_file(store.dir().join("history.jsonl"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_cap_and_clear() {
        let d = std::env::temp_dir().join(format!("axp-hist-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let s = Store::at(&d);
        for i in 0..520u32 {
            record(
                &s,
                &Entry {
                    time: i as u64,
                    printer: "p".into(),
                    name: format!("n{i}"),
                    pages: 1,
                    bytes: 1,
                    job_id: Some(i),
                    result: "ok".into(),
                },
            );
        }
        let l = load(&s);
        assert_eq!(l.len(), 500);
        assert_eq!(l.last().unwrap().name, "n519");
        clear(&s);
        assert!(load(&s).is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }
}
