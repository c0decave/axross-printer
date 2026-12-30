//! The file browser's worker: every file system call of the browser happens
//! on a thread of its own, so a stalled network mount can hang a thread but
//! never the window. The window sends a [`BReq`] and polls [`BRes`] answers
//! (each answer asks for a repaint); answers carry the generation of the
//! request that asked, so an answer to a folder the user already left is
//! simply dropped. At most [`MAX_BLOCKED`] requests may wait on the file system
//! at once: past that the worker says so instead of piling up threads.

use crate::fsops::{self, Answer, DirFiles, FileEntry, Fs, Matcher, OpReport, Progress, SearchLimits, SearchStats};
use axross_printer_core::{Store, UiSettings};
use axross_printer_raster::Page;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Requests that may be waiting on the file system at once.
pub const MAX_BLOCKED: usize = 12;
/// The most files and folders one drop (or command line) brings.
pub const MAX_CLASSIFY: usize = 5000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OpKind {
    Copy,
    Move,
    Delete,
}

pub enum BReq {
    List {
        seq: u64,
        dir: PathBuf,
        /// The order the answer is sorted in (on the worker: a folder of 100,000 entries
        /// is not sorted on the window's thread).
        sort: fsops::SortKey,
        desc: bool,
    },
    Search {
        seq: u64,
        root: PathBuf,
        query: String,
        case_sensitive: bool,
        limits: SearchLimits,
        cancel: Arc<AtomicBool>,
    },
    Op {
        id: u64,
        kind: OpKind,
        srcs: Vec<PathBuf>,
        dest: PathBuf,
        cancel: Arc<AtomicBool>,
    },
    /// The user's answer to a name conflict (None: stop the operation).
    Answer {
        op: u64,
        answer: Option<Answer>,
    },
    NewFolder {
        parent: PathBuf,
        name: String,
    },
    Rename {
        path: PathBuf,
        name: String,
        /// The answer to "that name is taken" (None: not asked yet).
        choice: Option<fsops::Choice>,
    },
    Preview {
        id: u64,
        path: PathBuf,
    },
    /// What a drop holds: files as they are, folders with their printable files.
    Classify {
        id: u64,
        paths: Vec<PathBuf>,
        recursive: bool,
        printer: String,
    },
    Places,
    /// Show this folder in the system's file manager.
    Reveal(PathBuf),
    LoadSettings,
    SaveSettings(Box<UiSettings>),
}

pub enum PreviewData {
    Text(String),
    Image { page: Box<Page>, pages: u32 },
    Info(String),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PlaceKind {
    Home,
    Folder,
    Volume,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub name: String,
    pub path: PathBuf,
    pub kind: PlaceKind,
}

pub enum BRes {
    Listed {
        seq: u64,
        dir: PathBuf,
        result: Result<Vec<FileEntry>, String>,
    },
    Hits {
        seq: u64,
        entries: Vec<FileEntry>,
        stats: SearchStats,
    },
    SearchDone {
        seq: u64,
        stats: SearchStats,
    },
    Progress {
        op: u64,
        p: Progress,
    },
    Conflict {
        op: u64,
        dest: PathBuf,
    },
    OpDone {
        id: u64,
        kind: OpKind,
        report: OpReport,
    },
    Folder(Result<PathBuf, String>),
    Renamed {
        from: PathBuf,
        result: Result<PathBuf, String>,
    },
    /// A different file already has the new name: the window asks.
    RenameTaken {
        path: PathBuf,
        name: String,
    },
    Preview {
        id: u64,
        result: Result<PreviewData, String>,
    },
    Classified {
        id: u64,
        printer: String,
        files: Vec<PathBuf>,
        dirs: Vec<DirFiles>,
        errors: Vec<(PathBuf, String)>,
        recursive: bool,
        /// How many of the given paths were over [`MAX_CLASSIFY`] and not looked at.
        left_out: usize,
    },
    Places(Vec<Place>),
    Settings(Result<UiSettings, String>),
    Note(String),
}

pub struct BrowserWorker {
    pub tx: Sender<BReq>,
    pub rx: Receiver<BRes>,
}

struct Shared {
    fs: Arc<dyn Fs>,
    store_dir: PathBuf,
    blocked: AtomicUsize,
    /// The live places and when they were taken (a place whose request does not
    /// come back is given up after the file system's patience).
    slots: Mutex<Vec<(std::time::Instant, Arc<AtomicBool>)>>,
    /// The token of the preview that is rendering (a newer one cancels it).
    preview: Mutex<Option<axross_printer_core::CancelToken>>,
    answers: Mutex<HashMap<u64, Sender<Option<Answer>>>>,
}

/// Counts a request as waiting on the file system while it lives. A request that
/// does not come back within the file system's patience (a hung mount: its thread
/// cannot be stopped) is given up: its place is free again, so a few stuck folders
/// never switch the browser off for the rest of the session. (The thread itself
/// ends when the system call does.)
struct Slot {
    sh: Arc<Shared>,
    done: Arc<AtomicBool>,
}

impl Slot {
    fn take(s: &Arc<Shared>) -> Option<Slot> {
        let patience = s.fs.patience();
        {
            let mut live = s.slots.lock().unwrap_or_else(|e| e.into_inner());
            live.retain(|(t, f)| {
                if f.load(Ordering::SeqCst) {
                    return false;
                }
                if t.elapsed() > patience {
                    if !f.swap(true, Ordering::SeqCst) {
                        s.blocked.fetch_sub(1, Ordering::SeqCst);
                    }
                    return false;
                }
                true
            });
        }
        if s.blocked.fetch_add(1, Ordering::SeqCst) >= MAX_BLOCKED {
            s.blocked.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        let done = Arc::new(AtomicBool::new(false));
        s.slots.lock().unwrap_or_else(|e| e.into_inner()).push((std::time::Instant::now(), done.clone()));
        Some(Slot { sh: s.clone(), done })
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        if !self.done.swap(true, Ordering::SeqCst) {
            self.sh.blocked.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

fn no_thread() -> String {
    t!("gui.files.no_worker")
}

fn too_many() -> String {
    t!("gui.files.too_many_requests")
}

pub fn start(egui_ctx: egui::Context, store_dir: PathBuf, fs: Arc<dyn Fs>) -> BrowserWorker {
    let (tx, req_rx) = channel::<BReq>();
    let (res_tx, rx) = channel::<BRes>();
    let shared = Arc::new(Shared {
        fs,
        store_dir,
        blocked: AtomicUsize::new(0),
        slots: Mutex::new(Vec::new()),
        preview: Mutex::new(None),
        answers: Mutex::new(HashMap::new()),
    });
    std::thread::Builder::new()
        .name("browser-dispatch".into())
        .spawn(move || {
            axross_printer_diag::register_thread();
            while let Ok(req) = req_rx.recv() {
                // an answer to a question just reaches the operation that asked
                if let BReq::Answer { op, answer } = req {
                    if let Some(s) = shared.answers.lock().unwrap_or_else(|e| e.into_inner()).get(&op) {
                        let _ = s.send(answer);
                    }
                    continue;
                }
                let (shared, res_tx, egui_ctx) = (shared.clone(), res_tx.clone(), egui_ctx.clone());
                let (fail_tx, fail_ctx) = (res_tx.clone(), egui_ctx.clone());
                let send = move |r: BRes| {
                    let _ = res_tx.send(r);
                    egui_ctx.request_repaint();
                };
                let name = match &req {
                    BReq::List { .. } => "browser-list",
                    BReq::Search { .. } => "browser-search",
                    BReq::Op { .. } => "browser-op",
                    BReq::Preview { .. } => "browser-preview",
                    _ => "browser-req",
                };
                // the window waits for an answer to these: give one if the thread does not start
                let fail: Option<BRes> = match &req {
                    BReq::List { seq, dir, .. } => {
                        Some(BRes::Listed { seq: *seq, dir: dir.clone(), result: Err(no_thread()) })
                    }
                    BReq::Search { seq, .. } => Some(BRes::SearchDone { seq: *seq, stats: SearchStats::default() }),
                    BReq::Op { id, kind, .. } => Some(BRes::OpDone {
                        id: *id,
                        kind: *kind,
                        report: OpReport { errors: vec![(PathBuf::new(), no_thread())], ..Default::default() },
                    }),
                    BReq::Preview { id, .. } => Some(BRes::Preview { id: *id, result: Err(no_thread()) }),
                    BReq::Rename { path, .. } => Some(BRes::Renamed { from: path.clone(), result: Err(no_thread()) }),
                    BReq::NewFolder { .. } => Some(BRes::Folder(Err(no_thread()))),
                    _ => None,
                };
                let r = std::thread::Builder::new().name(name.into()).spawn(move || {
                    axross_printer_diag::register_thread();
                    handle(req, &shared, &send);
                });
                if let Err(e) = r {
                    log::error!("cannot start a browser thread: {e}");
                    let _ = fail_tx.send(fail.unwrap_or_else(|| BRes::Note(no_thread())));
                    fail_ctx.request_repaint();
                }
            }
        })
        .expect("browser dispatcher thread");
    BrowserWorker { tx, rx }
}

fn handle(req: BReq, sh: &Arc<Shared>, send: &dyn Fn(BRes)) {
    match req {
        BReq::List { seq, dir, sort, desc } => {
            let Some(_slot) = Slot::take(sh) else {
                return send(BRes::Listed { seq, dir, result: Err(too_many()) });
            };
            let result = sh.fs.list(&dir).map_err(|e| format!("{}: {}", dir.display(), e)).map(|mut v| {
                fsops::sort_entries(&mut v, sort, desc);
                v
            });
            send(BRes::Listed { seq, dir, result });
        }
        BReq::Search { seq, root, query, case_sensitive, limits, cancel } => {
            let Some(_slot) = Slot::take(sh) else {
                return send(BRes::SearchDone { seq, stats: SearchStats::default() });
            };
            let m = Matcher::new(&query, case_sensitive);
            let stats = fsops::search(sh.fs.as_ref(), &root, &m, &limits, &cancel, &mut |entries, stats| {
                if !entries.is_empty() {
                    send(BRes::Hits { seq, entries, stats: *stats });
                }
            });
            send(BRes::SearchDone { seq, stats });
        }
        BReq::Op { id, kind, srcs, dest, cancel } => {
            let Some(_slot) = Slot::take(sh) else {
                let report = OpReport { errors: vec![(PathBuf::new(), too_many())], ..Default::default() };
                return send(BRes::OpDone { id, kind, report });
            };
            let (atx, arx) = channel::<Option<Answer>>();
            sh.answers.lock().unwrap_or_else(|e| e.into_inner()).insert(id, atx);
            let report = {
                let mut last = std::time::Instant::now() - Duration::from_secs(1);
                let mut prog = |p: &Progress| {
                    // (at most about 20 updates a second)
                    if last.elapsed() >= Duration::from_millis(50) || p.files_done >= p.files_total {
                        last = std::time::Instant::now();
                        send(BRes::Progress { op: id, p: p.clone() });
                    }
                };
                let mut ask = |dest: &Path| -> Option<Answer> {
                    send(BRes::Conflict { op: id, dest: dest.to_path_buf() });
                    loop {
                        if cancel.load(Ordering::Relaxed) {
                            return None;
                        }
                        match arx.recv_timeout(Duration::from_millis(100)) {
                            Ok(a) => return a,
                            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                            Err(_) => return None,
                        }
                    }
                };
                match kind {
                    OpKind::Copy => fsops::transfer(&srcs, &dest, false, &cancel, &mut ask, &mut prog),
                    OpKind::Move => fsops::transfer(&srcs, &dest, true, &cancel, &mut ask, &mut prog),
                    OpKind::Delete => fsops::delete(&srcs, &cancel, &mut prog),
                }
            };
            sh.answers.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
            send(BRes::OpDone { id, kind, report });
        }
        BReq::Answer { .. } => {}
        BReq::NewFolder { parent, name } => {
            let Some(_slot) = Slot::take(sh) else { return send(BRes::Folder(Err(too_many()))) };
            send(BRes::Folder(fsops::new_folder(&parent, &name)))
        }
        BReq::Rename { path, name, choice } => {
            let Some(_slot) = Slot::take(sh) else {
                return send(BRes::Renamed { from: path, result: Err(too_many()) });
            };
            match fsops::rename_checked(&path, &name, choice) {
                Err(fsops::RenameError::Exists(_)) if choice != Some(fsops::Choice::Skip) => {
                    send(BRes::RenameTaken { path, name })
                }
                Err(fsops::RenameError::Exists(_)) => {
                    send(BRes::Renamed { from: path, result: Err("cancelled".into()) })
                }
                Err(e) => send(BRes::Renamed { from: path, result: Err(e.to_string()) }),
                Ok(p) => send(BRes::Renamed { from: path, result: Ok(p) }),
            }
        }
        BReq::Preview { id, path } => {
            let Some(_slot) = Slot::take(sh) else {
                return send(BRes::Preview { id, result: Err(too_many()) });
            };
            let token = axross_printer_core::CancelToken::new();
            if let Some(old) = sh.preview.lock().unwrap_or_else(|e| e.into_inner()).replace(token.clone()) {
                old.cancel();
            }
            send(BRes::Preview { id, result: preview(&path, &sh.store_dir, token) });
        }
        BReq::Classify { id, paths, recursive, printer } => {
            let Some(_slot) = Slot::take(sh) else {
                return send(BRes::Note(too_many()));
            };
            let (mut files, mut dirs, mut errors) = (Vec::new(), Vec::new(), Vec::new());
            let left_out = paths.len().saturating_sub(MAX_CLASSIFY);
            for p in paths.into_iter().take(MAX_CLASSIFY) {
                match std::fs::metadata(&p) {
                    Ok(m) if m.is_dir() => dirs.push(fsops::printable_in(sh.fs.as_ref(), &p, recursive, false)),
                    Ok(m) if m.is_file() => files.push(p),
                    Ok(_) => errors.push((p, t!("gui.files.not_regular"))),
                    Err(e) => errors.push((p, e.to_string())),
                }
            }
            send(BRes::Classified { id, printer, files, dirs, errors, recursive, left_out });
        }
        BReq::Places => {
            let Some(_slot) = Slot::take(sh) else { return };
            send(BRes::Places(places()));
        }
        BReq::Reveal(dir) => {
            let Some(_slot) = Slot::take(sh) else { return send(BRes::Note(too_many())) };
            reveal(&dir, send)
        }
        BReq::LoadSettings => {
            send(BRes::Settings(Store::at(&sh.store_dir).load_ui().map_err(|e| e.to_string())));
        }
        BReq::SaveSettings(u) => {
            if let Err(e) = Store::at(&sh.store_dir).update_ui(|x| *x = *u.clone()) {
                send(BRes::Note(t!("gui.files.settings_not_saved", error = e.to_string())));
            }
        }
    }
}

// ------------------------------------------------------------------ preview

/// The most a preview reads of a picture or a PDF.
pub const PREVIEW_MAX_FILE: u64 = 32 << 20;

/// A cheap, bounded look at a file: the first lines of a text, the first page
/// of a PDF or a picture through the same parsers and budgets as printing
/// (a file over [`PREVIEW_MAX_FILE`], or anything that is not a plain file,
/// gets no picture). Printer-language files are not rendered.
fn preview(path: &Path, store_dir: &Path, cancel: axross_printer_core::CancelToken) -> Result<PreviewData, String> {
    use fsops::Kind;
    let md = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if !md.is_file() {
        return Ok(PreviewData::Info(t!("gui.files.not_plain")));
    }
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let kind = fsops::kind_of(&name, false);
    match kind {
        Kind::Text => {
            use std::io::Read;
            let mut buf = Vec::new();
            std::fs::File::open(path).and_then(|f| f.take(8192).read_to_end(&mut buf)).map_err(|e| e.to_string())?;
            if buf.iter().take(1024).any(|b| *b == 0) {
                return Ok(PreviewData::Info(t!("gui.files.binary")));
            }
            let text = String::from_utf8_lossy(&buf);
            let lines: Vec<String> =
                text.lines().take(24).map(|l| axross_printer_core::text::sanitize(l, 120)).collect();
            Ok(PreviewData::Text(lines.join("\n")))
        }
        Kind::Pdf | Kind::Image => {
            if md.len() > PREVIEW_MAX_FILE {
                return Ok(PreviewData::Info(t!(
                    "gui.files.too_large",
                    name = axross_printer_core::text::human_bytes(md.len())
                )));
            }
            // pwg and urf are printer rasters the picture pipeline does not open
            if name.to_ascii_lowercase().ends_with(".pwg") || name.to_ascii_lowercase().ends_with(".urf") {
                return Ok(PreviewData::Info(t!("gui.files.raster_no_preview")));
            }
            let store = Store::at(store_dir);
            let mut ctx = axross_printer_engine::Ctx::new(&store);
            ctx.job_budget = Duration::from_secs(8);
            ctx.cancel = cancel;
            ctx.max_pages = 1000;
            let opts = axross_printer_core::JobOptions::default();
            let (page, pages) =
                axross_printer_engine::run::preview(&path.to_string_lossy(), None, None, &opts, 0, 360, &ctx)
                    .map_err(|e| axross_printer_core::text::sanitize(&e.to_string(), 160))?;
            Ok(PreviewData::Image { page: Box::new(page), pages })
        }
        Kind::PostScript | Kind::Pcl => Ok(PreviewData::Info(t!("gui.files.printer_lang_no_preview"))),
        _ => Ok(PreviewData::Info(t!("gui.files.no_preview"))),
    }
}

// ------------------------------------------------------------------- places

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// The XDG user directories (`user-dirs.dirs`), when the file is there.
fn xdg_dir(home: &Path, key: &str) -> Option<PathBuf> {
    let cfg = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"));
    let text = std::fs::read_to_string(cfg.join("user-dirs.dirs")).ok()?;
    for l in text.lines() {
        if let Some(v) = l.strip_prefix(&format!("{key}=")) {
            let v = v.trim().trim_matches('"');
            let p = v.replace("$HOME", &home.to_string_lossy());
            if !p.is_empty() && !p.contains("$") {
                return Some(PathBuf::from(p));
            }
        }
    }
    None
}

/// Home, Desktop, Documents, Downloads (those that exist) and the mounted volumes.
fn places() -> Vec<Place> {
    let mut v = Vec::new();
    if let Some(h) = home() {
        v.push(Place { name: t!("gui.files.home"), path: h.clone(), kind: PlaceKind::Home });
        for (name, key, fallback) in [
            (t!("gui.files.place_desktop"), "XDG_DESKTOP_DIR", "Desktop"),
            (t!("gui.files.place_documents"), "XDG_DOCUMENTS_DIR", "Documents"),
            (t!("gui.files.place_downloads"), "XDG_DOWNLOAD_DIR", "Downloads"),
        ] {
            let p = xdg_dir(&h, key).unwrap_or_else(|| h.join(fallback));
            if p.is_dir() && p != h {
                v.push(Place { name, path: p, kind: PlaceKind::Folder });
            }
        }
    }
    volumes(&mut v);
    v
}

#[cfg(target_os = "linux")]
fn volumes(v: &mut Vec<Place>) {
    // what is mounted below /media, /run/media and /mnt
    let Ok(text) = std::fs::read_to_string("/proc/mounts") else { return };
    for l in text.lines().take(2000) {
        let mut f = l.split_whitespace();
        let (_dev, mp) = (f.next(), f.next());
        let Some(mp) = mp else { continue };
        let mp = mp.replace("\\040", " ");
        if mp.starts_with("/media/") || mp.starts_with("/run/media/") || mp.starts_with("/mnt/") {
            let name = Path::new(&mp).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(mp.clone());
            if !v.iter().any(|p| p.path == Path::new(&mp)) {
                v.push(Place { name, path: PathBuf::from(mp), kind: PlaceKind::Volume });
            }
        }
    }
}

#[cfg(target_os = "macos")]
fn volumes(v: &mut Vec<Place>) {
    if let Ok(rd) = std::fs::read_dir("/Volumes") {
        for e in rd.flatten().take(64) {
            v.push(Place {
                name: e.file_name().to_string_lossy().into_owned(),
                path: e.path(),
                kind: PlaceKind::Volume,
            });
        }
    }
}

#[cfg(windows)]
fn volumes(v: &mut Vec<Place>) {
    for c in b'A'..=b'Z' {
        let p = PathBuf::from(format!("{}:\\", c as char));
        if p.exists() {
            v.push(Place { name: format!("{}:", c as char), path: p, kind: PlaceKind::Volume });
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn volumes(_v: &mut Vec<Place>) {}

// ------------------------------------------------------------------- reveal

/// What the tests asked to show (nothing is started in a test).
#[cfg(test)]
pub static REVEALED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

#[cfg(test)]
fn reveal(dir: &Path, _send: &dyn Fn(BRes)) {
    REVEALED.lock().unwrap_or_else(|e| e.into_inner()).push(reveal_target(dir));
}

#[cfg(not(test))]
fn reveal(dir: &Path, send: &dyn Fn(BRes)) {
    reveal_now(dir, send);
}

/// What the file manager is given: always an absolute path, so a folder whose name starts with
/// `-` can never be read as an option (`xdg-open -x` is not `xdg-open ./-x`).
pub(crate) fn reveal_target(dir: &Path) -> PathBuf {
    if dir.is_absolute() {
        dir.to_path_buf()
    } else {
        match std::env::current_dir() {
            Ok(c) => c.join(dir),
            Err(_) => Path::new(".").join(dir),
        }
    }
}

#[cfg(not(test))]
fn reveal_now(dir: &Path, send: &dyn Fn(BRes)) {
    let target = reveal_target(dir);
    #[cfg(target_os = "macos")]
    let prog = "open";
    #[cfg(windows)]
    let prog = "explorer.exe";
    #[cfg(not(any(target_os = "macos", windows)))]
    let prog = "xdg-open";
    // the child gets no credentials from this program's environment
    match std::process::Command::new(prog)
        .arg(&target)
        .env_remove("AXROSS_PRINTER_PASSWORD")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        Ok(mut child) => {
            let _ = child.wait();
        }
        Err(e) => send(BRes::Note(t!("gui.files.no_file_manager", prog = prog.to_string(), error = e.to_string()))),
    }
}
