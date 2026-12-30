//! The file browser's state and what it does with the worker's answers. What
//! is drawn is in `files_ui.rs`; every file system call is in `browser.rs`
//! (on worker threads). Nothing here touches the disk, so a folder that does
//! not answer can leave the list "reading..." but never stops the window.

use crate::app::App;
use crate::browser::{BReq, BRes, BrowserWorker, OpKind, Place, PreviewData};
use crate::fsops::{self, Answer, DirFiles, FileEntry, Fs, Progress, SearchEnd, SearchLimits, SearchStats, SortKey};
use axross_printer_core::UiSettings;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Which view the central area shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Printer,
    Files,
}

/// The files being dragged from the browser onto a printer.
#[derive(Clone, Debug)]
pub struct FilesDrag(pub Vec<PathBuf>);

pub struct SearchState {
    pub seq: u64,
    pub query: String,
    pub root: PathBuf,
    pub hits: Vec<FileEntry>,
    pub running: bool,
    pub stats: SearchStats,
    pub cancel: Arc<AtomicBool>,
    pub cancelled: bool,
}

pub struct OpState {
    pub id: u64,
    pub kind: OpKind,
    pub label: String,
    pub p: Progress,
    pub cancel: Arc<AtomicBool>,
}

pub struct ConflictAsk {
    pub op: u64,
    pub dest: PathBuf,
    /// t!("gui.files.conflict_all").
    pub all: bool,
}

pub enum FilesDialog {
    None,
    NewFolder(String),
    Rename {
        path: PathBuf,
        text: String,
    },
    /// The new name belongs to a different file: replace it, keep both, or give up.
    RenameTaken {
        path: PathBuf,
        name: String,
    },
    ConfirmDelete(Vec<PathBuf>),
}

pub enum Shown {
    Text(String),
    Image(egui::TextureHandle, u32),
    Info(String),
}

#[derive(Default)]
pub struct PreviewState {
    /// What the selection wants a preview of, and since when (debounce).
    pub want: Option<(PathBuf, Instant)>,
    pub id: u64,
    pub path: Option<PathBuf>,
    pub busy: bool,
    pub shown: Option<Result<Shown, String>>,
}

/// What a drop (or a "print this folder") brought, waiting for the answer
/// about the folders in it.
pub struct DropDialog {
    pub printer: String,
    pub files: Vec<PathBuf>,
    pub dirs: Vec<DirFiles>,
    pub include: Vec<bool>,
    pub recursive: bool,
    pub errors: Vec<(PathBuf, String)>,
    pub busy: bool,
}

pub struct Files {
    pub w: BrowserWorker,
    pub cwd: PathBuf,
    pub path_text: String,
    pub back: Vec<PathBuf>,
    pub fwd: Vec<PathBuf>,
    pub seq: u64,
    /// A listing is on its way (and since when).
    pub loading: Option<Instant>,
    pub list: Vec<FileEntry>,
    /// The order `list` is in (the worker sorted it): the view is not sorted again when it is the one wanted.
    pub list_order: Option<(SortKey, bool)>,
    /// The order asked for with the listing now being read.
    pub pending_sort: (SortKey, bool),
    /// The folder held more entries than [`fsops::MAX_ENTRIES`]: only the first ones are shown.
    pub list_truncated: bool,
    pub list_err: Option<String>,
    /// The listing, filtered and sorted.
    pub view: Vec<FileEntry>,
    pub filter: String,
    pub printable_only: bool,
    pub show_hidden: bool,
    pub sort: SortKey,
    pub sort_desc: bool,
    pub case_sensitive: bool,
    pub send_all_at_once: bool,
    pub search: Option<SearchState>,
    pub selected: BTreeSet<PathBuf>,
    pub anchor: Option<PathBuf>,
    pub cursor: Option<PathBuf>,
    pub places: Vec<Place>,
    pub bookmarks: Vec<String>,
    pub recent: Vec<String>,
    pub clipboard: Option<(Vec<PathBuf>, bool)>,
    pub op: Option<OpState>,
    pub conflict: Option<ConflictAsk>,
    pub dialog: FilesDialog,
    pub preview: PreviewState,
    pub typeahead: (String, Instant),
    pub settings_dirty: Option<Instant>,
    pub started: bool,
    /// A line under the toolbar: what the last operation did, and what failed.
    pub notice: Option<(bool, Vec<String>)>,
    pub next_id: u64,
    pub focus_filter: bool,
    pub focus_path: bool,
    pub editing_path: bool,
    /// The drop question about folders.
    pub drop: Option<DropDialog>,
    pub last_click: Option<(PathBuf, Instant)>,
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).filter(|v| !v.is_empty()).map(PathBuf::from)
}

impl Files {
    pub fn new(ctx: &egui::Context, store_dir: PathBuf, fs: Arc<dyn Fs>) -> Files {
        let w = crate::browser::start(ctx.clone(), store_dir, fs);
        Files {
            w,
            cwd: PathBuf::new(),
            path_text: String::new(),
            back: Vec::new(),
            fwd: Vec::new(),
            seq: 0,
            loading: None,
            list: Vec::new(),
            list_err: None,
            view: Vec::new(),
            list_order: None,
            pending_sort: (SortKey::Name, false),
            list_truncated: false,
            filter: String::new(),
            printable_only: true,
            show_hidden: false,
            sort: SortKey::Name,
            sort_desc: false,
            case_sensitive: false,
            send_all_at_once: false,
            search: None,
            selected: BTreeSet::new(),
            anchor: None,
            cursor: None,
            places: Vec::new(),
            bookmarks: Vec::new(),
            recent: Vec::new(),
            clipboard: None,
            op: None,
            conflict: None,
            dialog: FilesDialog::None,
            preview: PreviewState::default(),
            typeahead: (String::new(), Instant::now()),
            settings_dirty: None,
            started: false,
            notice: None,
            next_id: 1,
            focus_filter: false,
            focus_path: false,
            editing_path: false,
            drop: None,
            last_click: None,
        }
    }

    pub fn send(&self, r: BReq) {
        let _ = self.w.tx.send(r);
    }

    fn id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    /// Ask for the settings and the places; the first folder follows the settings.
    pub fn start(&mut self) {
        if !self.started {
            self.started = true;
            self.send(BReq::LoadSettings);
            self.send(BReq::Places);
        }
    }

    // ------------------------------------------------------------- folders

    /// Open a folder (the listing comes from the worker).
    pub fn go(&mut self, dir: PathBuf) {
        if !self.cwd.as_os_str().is_empty() && self.cwd != dir {
            self.back.push(self.cwd.clone());
            self.back.truncate(100);
            self.fwd.clear();
        }
        self.enter(dir);
    }

    fn enter(&mut self, dir: PathBuf) {
        self.cancel_search();
        self.search = None;
        self.cwd = dir.clone();
        self.path_text = dir.to_string_lossy().into_owned();
        self.filter.clear();
        self.selected.clear();
        self.anchor = None;
        self.cursor = None;
        self.preview.want = None;
        // (never show, or operate on, the rows of the folder just left)
        self.list.clear();
        self.view.clear();
        self.reload();
        let s = dir.to_string_lossy().into_owned();
        self.recent.retain(|r| *r != s);
        self.recent.insert(0, s);
        self.recent.truncate(UiSettings::MAX_RECENT);
        self.settings_dirty = Some(Instant::now());
    }

    pub fn reload(&mut self) {
        self.seq += 1;
        self.loading = Some(Instant::now());
        self.list_err = None;
        // (the worker sorts: the window keeps the order it asked for)
        self.pending_sort = (self.sort, self.sort_desc);
        self.send(BReq::List { seq: self.seq, dir: self.cwd.clone(), sort: self.sort, desc: self.sort_desc });
    }

    pub fn up(&mut self) {
        if let Some(p) = self.cwd.parent().map(Path::to_path_buf).filter(|p| !p.as_os_str().is_empty()) {
            self.go(p);
        }
    }

    pub fn go_back(&mut self) {
        if let Some(p) = self.back.pop() {
            self.fwd.push(self.cwd.clone());
            self.enter(p);
        }
    }

    pub fn go_forward(&mut self) {
        if let Some(p) = self.fwd.pop() {
            self.back.push(self.cwd.clone());
            self.enter(p);
        }
    }

    pub fn go_home(&mut self) {
        if let Some(h) = home_dir() {
            self.go(h);
        }
    }

    /// The text of the path bar: `~` is the home folder.
    pub fn go_text(&mut self) {
        let t = self.path_text.trim().to_string();
        if t.is_empty() {
            return;
        }
        let p = match (t.strip_prefix('~'), home_dir()) {
            (Some(rest), Some(h)) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
                h.join(rest.trim_start_matches(['/', '\\']))
            }
            _ => PathBuf::from(&t),
        };
        self.go(p);
    }

    // ----------------------------------------------------------- the view

    /// Filter (the instant filter, printable only, hidden) and sort the listing.
    pub fn rebuild_view(&mut self) {
        let m = fsops::Matcher::new(&self.filter, self.case_sensitive);
        let mut v: Vec<FileEntry> = self
            .list
            .iter()
            .filter(|e| {
                (self.show_hidden || !e.hidden)
                    && (e.is_dir || !self.printable_only || e.kind.printable())
                    && (m.is_empty() || m.is_match(&e.name))
            })
            .cloned()
            .collect();
        // the listing came sorted by the worker (and filtering keeps the order): only a new
        // sort order has to sort, once, and then the list itself is in that order
        if self.list_order != Some((self.sort, self.sort_desc)) {
            fsops::sort_entries(&mut self.list, self.sort, self.sort_desc);
            self.list_order = Some((self.sort, self.sort_desc));
            v = self
                .list
                .iter()
                .filter(|e| {
                    (self.show_hidden || !e.hidden)
                        && (e.is_dir || !self.printable_only || e.kind.printable())
                        && (m.is_empty() || m.is_match(&e.name))
                })
                .cloned()
                .collect();
        }
        self.view = v;
    }

    /// The rows now shown: the folder, or the hits of a search.
    pub fn rows(&self) -> &[FileEntry] {
        match &self.search {
            Some(s) => &s.hits,
            None => &self.view,
        }
    }

    pub fn set_sort(&mut self, key: SortKey) {
        if self.sort == key {
            self.sort_desc = !self.sort_desc;
        } else {
            self.sort = key;
            self.sort_desc = false;
        }
        self.rebuild_view();
        self.settings_dirty = Some(Instant::now());
    }

    // -------------------------------------------------------------- search

    /// Search below the current folder (a worker thread, results come in as found).
    pub fn start_search(&mut self) {
        let q = self.filter.trim().to_string();
        if q.is_empty() {
            return;
        }
        self.cancel_search();
        self.seq += 1;
        let cancel = Arc::new(AtomicBool::new(false));
        self.search = Some(SearchState {
            seq: self.seq,
            query: q.clone(),
            root: self.cwd.clone(),
            hits: Vec::new(),
            running: true,
            stats: SearchStats::default(),
            cancel: cancel.clone(),
            cancelled: false,
        });
        self.selected.clear();
        let limits =
            SearchLimits { show_hidden: self.show_hidden, printable_only: self.printable_only, ..Default::default() };
        self.send(BReq::Search {
            seq: self.seq,
            root: self.cwd.clone(),
            query: q,
            case_sensitive: self.case_sensitive,
            limits,
            cancel,
        });
    }

    /// Stop a running search; what was found stays on the screen.
    pub fn cancel_search(&mut self) {
        if let Some(s) = self.search.as_mut()
            && s.running
        {
            s.cancel.store(true, Ordering::Relaxed);
            s.running = false;
            s.cancelled = true;
        }
    }

    /// Leave the search and show the folder again.
    pub fn end_search(&mut self) {
        self.cancel_search();
        self.search = None;
        self.selected.clear();
    }

    // ----------------------------------------------------------- selection

    pub fn select_only(&mut self, p: &Path) {
        self.selected.clear();
        self.selected.insert(p.to_path_buf());
        self.anchor = Some(p.to_path_buf());
        self.cursor = Some(p.to_path_buf());
        self.want_preview();
    }

    /// A click on row `i` of the shown rows.
    pub fn click_row(&mut self, i: usize, ctrl: bool, shift: bool) {
        let rows = self.rows();
        let Some(path) = rows.get(i).map(|e| e.path.clone()) else { return };
        if shift {
            let a = self.anchor.clone().and_then(|a| rows.iter().position(|e| e.path == a)).unwrap_or(i);
            let (lo, hi) = (a.min(i), a.max(i));
            let range: Vec<PathBuf> = rows[lo..=hi].iter().map(|e| e.path.clone()).collect();
            if !ctrl {
                self.selected.clear();
            }
            self.selected.extend(range);
            self.cursor = Some(path);
        } else if ctrl {
            if !self.selected.remove(&path) {
                self.selected.insert(path.clone());
            }
            self.anchor = Some(path.clone());
            self.cursor = Some(path);
        } else {
            self.select_only(&path);
        }
        self.want_preview();
    }

    pub fn select_all(&mut self) {
        self.selected = self.rows().iter().map(|e| e.path.clone()).collect();
        self.want_preview();
    }

    /// The selected rows in the order shown.
    pub fn selected_entries(&self) -> Vec<FileEntry> {
        self.rows().iter().filter(|e| self.selected.contains(&e.path)).cloned().collect()
    }

    pub fn selected_files(&self) -> Vec<PathBuf> {
        self.selected_entries().into_iter().filter(|e| !e.is_dir).map(|e| e.path).collect()
    }

    /// Move the cursor by `delta` rows (arrow keys); `extend` keeps the anchor (Shift).
    pub fn move_cursor(&mut self, delta: isize, extend: bool) {
        let n = self.rows().len();
        if n == 0 {
            return;
        }
        let cur = self.cursor.clone().and_then(|c| self.rows().iter().position(|e| e.path == c));
        let i = match cur {
            None => {
                if delta >= 0 {
                    0
                } else {
                    n - 1
                }
            }
            Some(c) => (c as isize + delta).clamp(0, n as isize - 1) as usize,
        };
        self.click_row(i, false, extend);
    }

    pub fn jump_to(&mut self, end: bool, extend: bool) {
        let n = self.rows().len();
        if n > 0 {
            self.click_row(if end { n - 1 } else { 0 }, false, extend);
        }
    }

    /// Type-ahead: the first row whose name starts with what was typed in the last second.
    pub fn type_ahead(&mut self, text: &str) {
        let now = Instant::now();
        if now.duration_since(self.typeahead.1) > Duration::from_secs(1) {
            self.typeahead.0.clear();
        }
        self.typeahead = (format!("{}{}", self.typeahead.0, text.to_lowercase()), now);
        let want = self.typeahead.0.clone();
        if let Some(p) = self.rows().iter().find(|e| e.name.to_lowercase().starts_with(&want)).map(|e| e.path.clone()) {
            self.select_only(&p);
        }
    }

    pub(crate) fn want_preview(&mut self) {
        let single = (self.selected.len() == 1).then(|| self.selected.iter().next().cloned()).flatten();
        let file = single.filter(|p| self.rows().iter().any(|e| &e.path == p && !e.is_dir));
        self.preview.want = file.map(|p| (p, Instant::now()));
        if self.preview.want.is_none() {
            self.preview.path = None;
            self.preview.shown = None;
            self.preview.busy = false;
        }
    }

    // ---------------------------------------------------------- operations

    pub fn copy_selection(&mut self, cut: bool) {
        let paths: Vec<PathBuf> = self.selected_entries().into_iter().map(|e| e.path).collect();
        if !paths.is_empty() {
            self.notice = Some((
                true,
                vec![if cut {
                    t!("gui.files.cut_notice", count = paths.len())
                } else {
                    t!("gui.files.copied_notice", count = paths.len())
                }],
            ));
            self.clipboard = Some((paths, cut));
        }
    }

    pub fn paste(&mut self) {
        let Some((paths, cut)) = self.clipboard.clone() else { return };
        if self.op.is_some() {
            self.notice = Some((false, vec![t!("gui.files.op_running")]));
            return;
        }
        let dest = self.cwd.clone();
        self.start_op(if cut { OpKind::Move } else { OpKind::Copy }, paths, dest);
        if cut {
            self.clipboard = None;
        }
    }

    /// Move files by dropping them on a folder row.
    pub fn move_into(&mut self, paths: Vec<PathBuf>, dest: PathBuf, copy: bool) {
        if self.op.is_none() {
            self.start_op(if copy { OpKind::Copy } else { OpKind::Move }, paths, dest);
        }
    }

    pub fn start_op(&mut self, kind: OpKind, srcs: Vec<PathBuf>, dest: PathBuf) {
        let id = self.id();
        let cancel = Arc::new(AtomicBool::new(false));
        let label = match kind {
            OpKind::Copy => t!("gui.files.copying", count = srcs.len()),
            OpKind::Move => t!("gui.files.moving", count = srcs.len()),
            OpKind::Delete => t!("gui.files.deleting", count = srcs.len()),
        };
        self.op = Some(OpState { id, kind, label, p: Progress::default(), cancel: cancel.clone() });
        self.notice = None;
        self.send(BReq::Op { id, kind, srcs, dest, cancel });
    }

    pub fn cancel_op(&mut self) {
        if let Some(o) = &self.op {
            o.cancel.store(true, Ordering::Relaxed);
        }
    }

    pub fn answer_conflict(&mut self, a: Option<Answer>) {
        if let Some(c) = self.conflict.take() {
            self.send(BReq::Answer { op: c.op, answer: a });
        }
    }

    /// Delete asks first (permanent: there is no trash, see docs/README-full.md).
    pub fn request_delete(&mut self) {
        let paths: Vec<PathBuf> = self.selected_entries().into_iter().map(|e| e.path).collect();
        if !paths.is_empty() && self.op.is_none() {
            self.dialog = FilesDialog::ConfirmDelete(paths);
        }
    }

    pub fn confirm_delete(&mut self) {
        if let FilesDialog::ConfirmDelete(paths) = std::mem::replace(&mut self.dialog, FilesDialog::None) {
            let cwd = self.cwd.clone();
            self.start_op(OpKind::Delete, paths, cwd);
        }
    }

    pub fn request_rename(&mut self) {
        let sel = self.selected_entries();
        if let [e] = sel.as_slice() {
            self.dialog = FilesDialog::Rename { path: e.path.clone(), text: e.name.clone() };
        }
    }

    pub fn request_new_folder(&mut self) {
        if self.search.is_none() {
            self.dialog = FilesDialog::NewFolder(t!("gui.files.new_folder"));
        }
    }

    pub fn reveal(&self) {
        // a selected folder is shown itself, a file by its folder
        let target = match self.selected_entries().first() {
            Some(e) if e.is_dir => e.path.clone(),
            Some(e) => e.path.parent().map(Path::to_path_buf).unwrap_or_else(|| self.cwd.clone()),
            None => self.cwd.clone(),
        };
        self.send(BReq::Reveal(target));
    }

    pub fn add_bookmark(&mut self) {
        let s = self.cwd.to_string_lossy().into_owned();
        if !s.is_empty() && !self.bookmarks.contains(&s) && self.bookmarks.len() < UiSettings::MAX_BOOKMARKS {
            self.bookmarks.push(s);
            self.settings_dirty = Some(Instant::now());
        }
    }

    pub fn remove_bookmark(&mut self, s: &str) {
        self.bookmarks.retain(|b| b != s);
        self.settings_dirty = Some(Instant::now());
    }

    pub fn settings(&self) -> UiSettings {
        UiSettings {
            bookmarks: self.bookmarks.clone(),
            recent: self.recent.clone(),
            last_dir: (!self.cwd.as_os_str().is_empty()).then(|| self.cwd.to_string_lossy().into_owned()),
            printable_only: self.printable_only,
            show_hidden: self.show_hidden,
            sort: self.sort.name().into(),
            sort_desc: self.sort_desc,
            send_all_at_once: self.send_all_at_once,
        }
    }

    pub fn save_settings_now(&mut self) {
        self.settings_dirty = None;
        self.send(BReq::SaveSettings(Box::new(self.settings())));
    }
}

fn report_lines(kind: OpKind, r: &fsops::OpReport) -> (bool, Vec<String>) {
    let mut lines = Vec::new();
    let head = if r.cancelled {
        t!("gui.files.cancelled_after", count = r.done)
    } else {
        let done = match kind {
            OpKind::Copy => t!("gui.files.done_copied", count = r.done),
            OpKind::Move => t!("gui.files.done_moved", count = r.done),
            OpKind::Delete => t!("gui.files.done_deleted", count = r.done),
        };
        format!("{done}{}", if r.skipped > 0 { t!("gui.files.skipped_n", n = r.skipped) } else { String::new() })
    };
    lines.push(head);
    for (p, e) in r.errors.iter().take(6) {
        lines.push(format!(
            "{}: {e}",
            p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string())
        ));
    }
    if r.errors.len() > 6 {
        lines.push(t!("gui.files.and_more_failed", n = r.errors.len() - 6));
    }
    (r.errors.is_empty(), lines)
}

impl App {
    /// Take what the browser's worker has answered (never blocks), and do the
    /// things that wait for a moment (the preview's debounce, the settings).
    pub fn files_poll(&mut self, ctx: &egui::Context) {
        while let Ok(r) = self.files.w.rx.try_recv() {
            self.files_apply(r, ctx);
        }
        let now = Instant::now();
        if let Some((p, t)) = self.files.preview.want.clone()
            && now.duration_since(t) > Duration::from_millis(250)
            && self.files.preview.path.as_ref() != Some(&p)
        {
            let id = self.files.id();
            self.files.preview.id = id;
            self.files.preview.path = Some(p.clone());
            self.files.preview.busy = true;
            self.files.preview.shown = None;
            self.files.send(BReq::Preview { id, path: p });
        }
        if self.files.settings_dirty.is_some_and(|t| now.duration_since(t) > Duration::from_millis(600)) {
            self.files.save_settings_now();
        }
    }

    fn files_apply(&mut self, r: BRes, ctx: &egui::Context) {
        match r {
            BRes::Listed { seq, dir, result } => {
                if seq != self.files.seq || dir != self.files.cwd {
                    return;
                }
                self.files.loading = None;
                match result {
                    Ok(list) => {
                        self.files.list_truncated = list.len() >= fsops::MAX_ENTRIES;
                        self.files.list = list;
                        self.files.list_order = Some(self.files.pending_sort);
                        self.files.list_err = None;
                        if self.files.list_truncated {
                            self.say(false, t!("gui.files.list_truncated", n = fsops::MAX_ENTRIES));
                        }
                    }
                    Err(e) => {
                        self.files.list.clear();
                        self.files.list_truncated = false;
                        self.files.list_err = Some(e);
                    }
                }
                // keep only what is still there selected
                let keep: BTreeSet<PathBuf> = self.files.list.iter().map(|e| e.path.clone()).collect();
                if self.files.search.is_none() {
                    self.files.selected.retain(|p| keep.contains(p));
                }
                self.files.rebuild_view();
            }
            BRes::Hits { seq, entries, stats } => {
                if let Some(s) = self.files.search.as_mut().filter(|s| s.seq == seq && !s.cancelled) {
                    s.hits.extend(entries);
                    s.stats = stats;
                }
            }
            BRes::SearchDone { seq, stats } => {
                if let Some(s) = self.files.search.as_mut().filter(|s| s.seq == seq) {
                    s.running = false;
                    s.stats = stats;
                }
            }
            BRes::Progress { op, p } => {
                if let Some(o) = self.files.op.as_mut().filter(|o| o.id == op) {
                    o.p = p;
                }
            }
            BRes::Conflict { op, dest } => self.files.conflict = Some(ConflictAsk { op, dest, all: false }),
            BRes::OpDone { id, kind, report } => {
                if self.files.op.as_ref().is_some_and(|o| o.id == id) {
                    self.files.op = None;
                    self.files.conflict = None;
                    self.files.notice = Some(report_lines(kind, &report));
                    self.files.reload();
                    // what was made is selected, so it can be found again
                    if kind != OpKind::Delete && !report.created.is_empty() {
                        self.files.selected = report.created.iter().cloned().collect();
                    } else if kind == OpKind::Delete {
                        self.files.selected.clear();
                    }
                    if kind == OpKind::Move && report.done > 0 && self.files.search.is_some() {
                        self.files.end_search();
                    }
                }
            }
            BRes::Folder(Ok(p)) => {
                self.files.dialog = FilesDialog::None;
                self.files.reload();
                self.files.selected = BTreeSet::from([p]);
            }
            BRes::Folder(Err(e)) => self.files.notice = Some((false, vec![e])),
            BRes::Renamed { from, result } => match result {
                Ok(p) => {
                    self.files.dialog = FilesDialog::None;
                    let was_search = self.files.search.is_some();
                    if was_search {
                        self.files.end_search();
                    }
                    self.files.reload();
                    self.files.selected = BTreeSet::from([p]);
                    let _ = from;
                }
                Err(e) => self.files.notice = Some((false, vec![t!("gui.files.rename_failed", error = e.to_string())])),
            },
            BRes::RenameTaken { path, name } => self.files.dialog = FilesDialog::RenameTaken { path, name },
            BRes::Preview { id, result } => {
                if id != self.files.preview.id {
                    return;
                }
                self.files.preview.busy = false;
                self.files.preview.shown = Some(match result {
                    Ok(PreviewData::Text(t)) => Ok(Shown::Text(t)),
                    Ok(PreviewData::Info(t)) => Ok(Shown::Info(t)),
                    Ok(PreviewData::Image { page, pages }) => {
                        let img = egui::ColorImage::from_rgb([page.width as usize, page.height as usize], &page.data);
                        Ok(Shown::Image(ctx.load_texture("files-preview", img, egui::TextureOptions::LINEAR), pages))
                    }
                    Err(e) => Err(e),
                });
            }
            BRes::Classified { id: _, printer, files, dirs, errors, recursive, left_out } => {
                if left_out > 0 {
                    let max = crate::browser::MAX_CLASSIFY;
                    self.keep_notice(t!("gui.queue.cut", count = left_out, max = max));
                }
                self.classified(printer, files, dirs, errors, recursive)
            }
            BRes::Places(p) => self.files.places = p,
            BRes::Settings(res) => {
                let u = match res {
                    Ok(u) => u,
                    Err(e) => {
                        log::warn!("browser settings: {e}");
                        UiSettings::default()
                    }
                };
                let f = &mut self.files;
                // what the user did before the answer came stays, the saved rest follows
                let merge = |mine: &[String], saved: &[String], max: usize| -> Vec<String> {
                    let mut v: Vec<String> = mine.to_vec();
                    v.extend(saved.iter().filter(|s| !mine.contains(s)).cloned());
                    v.truncate(max);
                    v
                };
                f.bookmarks = merge(&f.bookmarks, &u.bookmarks, UiSettings::MAX_BOOKMARKS);
                f.recent = merge(&f.recent, &u.recent, UiSettings::MAX_RECENT);
                f.printable_only = u.printable_only;
                f.show_hidden = u.show_hidden;
                f.sort = SortKey::parse(&u.sort);
                f.sort_desc = u.sort_desc;
                f.send_all_at_once = u.send_all_at_once;
                // the first folder: the last one, else home (unless the user was quicker)
                if f.cwd.as_os_str().is_empty() {
                    let first = u.last_dir.map(PathBuf::from).or_else(home_dir).unwrap_or_else(|| PathBuf::from("."));
                    f.go(first);
                } else {
                    f.rebuild_view();
                }
            }
            BRes::Note(n) => self.files.notice = Some((false, vec![n])),
        }
    }

    /// The end of a search or listing for the toolbar's counters.
    pub fn search_summary(&self) -> Option<String> {
        let s = self.files.search.as_ref()?;
        let end = match s.stats.end {
            SearchEnd::ResultLimit => t!("gui.files.limit_results"),
            SearchEnd::DirLimit => t!("gui.files.limit_dirs"),
            _ => String::new(),
        };
        let skipped =
            if s.stats.unreadable > 0 { t!("gui.files.unreadable", n = s.stats.unreadable) } else { String::new() };
        Some(t!(
            "gui.files.found_summary",
            hits = s.hits.len(),
            dirs = s.stats.dirs,
            skipped = skipped,
            stopped = if s.cancelled { t!("gui.files.stopped") } else { String::new() },
            end = end
        ))
    }
}

/// "2026-12-20 14:05" (UTC) for a modification time.
pub fn fmt_time(t: Option<std::time::SystemTime>) -> String {
    let Some(t) = t else { return String::new() };
    let secs = match t.duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(e) => -(e.duration().as_secs() as i64),
    };
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // civil from days (Howard Hinnant)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}", rem / 3600, rem % 3600 / 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_civil_utc() {
        let t = |s: u64| Some(std::time::UNIX_EPOCH + Duration::from_secs(s));
        assert_eq!(fmt_time(t(0)), "1970-01-01 00:00");
        assert_eq!(fmt_time(t(1_000_000_000)), "2001-09-09 01:46");
        assert_eq!(fmt_time(t(1_782_000_000)), "2026-06-21 00:00");
        assert_eq!(fmt_time(t(951_782_400)), "2000-02-29 00:00");
        assert_eq!(fmt_time(None), "");
    }
}
