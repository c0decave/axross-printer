//! The file browser's file system layer: no egui in here, so it is tested
//! with plain temporary folders. Everything here may block (a stalled network
//! mount) and therefore runs only on the browser's worker threads
//! (browser.rs); the window never calls it.
//!
//! Rules kept throughout: a symlink is never followed out of an operation (it
//! is listed, copied and deleted as the link itself; the search does not
//! descend through one), special files (pipes, devices, sockets) are never
//! opened, nothing is replaced without the user's answer, and an error on one
//! file is recorded and the rest goes on.

use std::collections::VecDeque;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Instant, SystemTime};

// ------------------------------------------------------------------ kinds

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Kind {
    Folder,
    Pdf,
    PostScript,
    Pcl,
    Image,
    Text,
    Other,
}

impl Kind {
    pub fn printable(self) -> bool {
        !matches!(self, Kind::Folder | Kind::Other)
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Folder => "folder",
            Kind::Pdf => "PDF",
            Kind::PostScript => "PostScript",
            Kind::Pcl => "PCL / PCL XL",
            Kind::Image => "image",
            Kind::Text => "text",
            Kind::Other => "file",
        }
    }

    fn rank(self) -> u8 {
        match self {
            Kind::Folder => 0,
            Kind::Pdf => 1,
            Kind::PostScript => 2,
            Kind::Pcl => 3,
            Kind::Image => 4,
            Kind::Text => 5,
            Kind::Other => 6,
        }
    }
}

/// What a file is, by its name (the printing pipeline looks at the bytes
/// itself; this only decides what the browser offers by default).
pub fn kind_of(name: &str, is_dir: bool) -> Kind {
    if is_dir {
        return Kind::Folder;
    }
    let ext = match name.rsplit_once('.') {
        Some((stem, e)) if !stem.is_empty() => e.to_ascii_lowercase(),
        _ => return Kind::Other,
    };
    match ext.as_str() {
        "pdf" => Kind::Pdf,
        "ps" | "eps" => Kind::PostScript,
        "pcl" | "pxl" | "prn" => Kind::Pcl,
        "png" | "jpg" | "jpeg" | "tif" | "tiff" | "pwg" | "urf" => Kind::Image,
        "txt" | "text" | "log" | "md" => Kind::Text,
        _ => Kind::Other,
    }
}

// ---------------------------------------------------------------- entries

#[derive(Clone, Debug, PartialEq)]
pub struct FileEntry {
    pub name: String,
    pub path: PathBuf,
    /// A folder, or a link to one.
    pub is_dir: bool,
    pub is_link: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub hidden: bool,
    pub kind: Kind,
}

impl FileEntry {
    /// An entry for `path` (one stat; never follows more than a link's own target for the flag).
    pub fn of(path: &Path) -> io::Result<FileEntry> {
        let lm = std::fs::symlink_metadata(path)?;
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        Ok(Self::build(name, path.to_path_buf(), &lm, true))
    }

    fn build(name: String, path: PathBuf, lm: &std::fs::Metadata, follow: bool) -> FileEntry {
        let is_link = lm.file_type().is_symlink();
        let target = if is_link && follow { std::fs::metadata(&path).ok() } else { None };
        let md = target.as_ref().unwrap_or(lm);
        let is_dir = md.is_dir();
        FileEntry {
            hidden: is_hidden(&name, lm),
            kind: kind_of(&name, is_dir),
            size: if is_dir { 0 } else { md.len() },
            modified: md.modified().ok(),
            is_dir,
            is_link,
            name,
            path,
        }
    }
}

#[allow(unused_variables)]
fn is_hidden(name: &str, md: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if md.file_attributes() & 0x2 != 0 {
            return true;
        }
    }
    name.starts_with('.')
}

/// The file system as the browser sees it; tests plug in one that stalls.
pub trait Fs: Send + Sync {
    /// The entries of a folder (at most [`MAX_ENTRIES`]); unreadable single
    /// entries are left out.
    fn list(&self, dir: &Path) -> io::Result<Vec<FileEntry>>;
}

pub const MAX_ENTRIES: usize = 100_000;

pub struct RealFs;

impl Fs for RealFs {
    fn list(&self, dir: &Path) -> io::Result<Vec<FileEntry>> {
        let mut v = Vec::new();
        for e in std::fs::read_dir(dir)?.take(MAX_ENTRIES) {
            let Ok(e) = e else { continue };
            let Ok(lm) = e.metadata() else { continue };
            v.push(FileEntry::build(e.file_name().to_string_lossy().into_owned(), e.path(), &lm, true));
        }
        Ok(v)
    }
}

// ------------------------------------------------------------------- sort

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SortKey {
    Name,
    Size,
    Type,
    Modified,
}

impl SortKey {
    pub fn name(self) -> &'static str {
        match self {
            SortKey::Name => "name",
            SortKey::Size => "size",
            SortKey::Type => "type",
            SortKey::Modified => "modified",
        }
    }

    pub fn parse(s: &str) -> SortKey {
        match s {
            "size" => SortKey::Size,
            "type" => SortKey::Type,
            "modified" => SortKey::Modified,
            _ => SortKey::Name,
        }
    }
}

/// Folders first (always), then by the key; the name breaks ties.
pub fn sort_entries(v: &mut [FileEntry], key: SortKey, desc: bool) {
    v.sort_by(|a, b| {
        let by_name = || a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.name.cmp(&b.name));
        let o = match key {
            SortKey::Name => by_name(),
            SortKey::Size => a.size.cmp(&b.size).then_with(by_name),
            SortKey::Type => a.kind.rank().cmp(&b.kind.rank()).then_with(by_name),
            SortKey::Modified => a.modified.cmp(&b.modified).then_with(by_name),
        };
        b.is_dir.cmp(&a.is_dir).then(if desc { o.reverse() } else { o })
    });
}

// ------------------------------------------------------------------ match

/// A file-name matcher: a plain text is a substring, a text with `*` or `?`
/// is a glob that must match the whole name. Case-insensitive by default.
#[derive(Clone, Debug)]
pub struct Matcher {
    pat: Vec<char>,
    glob: bool,
    case_sensitive: bool,
}

impl Matcher {
    pub fn new(query: &str, case_sensitive: bool) -> Matcher {
        let q = query.trim();
        let glob = q.contains('*') || q.contains('?');
        let pat = if case_sensitive { q.chars().collect() } else { q.to_lowercase().chars().collect() };
        Matcher { pat, glob, case_sensitive }
    }

    pub fn is_empty(&self) -> bool {
        self.pat.is_empty()
    }

    pub fn is_match(&self, name: &str) -> bool {
        if self.pat.is_empty() {
            return true;
        }
        let n: Vec<char> =
            if self.case_sensitive { name.chars().collect() } else { name.to_lowercase().chars().collect() };
        if self.glob { glob_match(&self.pat, &n) } else { n.windows(self.pat.len()).any(|w| w == self.pat.as_slice()) }
    }
}

/// `*` any run, `?` one character; iterative, linear in practice (no
/// exponential backtracking on `a*a*a*a*b`).
fn glob_match(p: &[char], n: &[char]) -> bool {
    let (mut pi, mut ni) = (0usize, 0usize);
    let (mut star, mut mark) = (None::<usize>, 0usize);
    while ni < n.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == n[ni]) && p[pi] != '*' {
            pi += 1;
            ni += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ni;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ni = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

// ----------------------------------------------------------------- search

#[derive(Clone, Debug)]
pub struct SearchLimits {
    pub max_depth: usize,
    pub max_results: usize,
    pub max_dirs: usize,
    pub show_hidden: bool,
    pub printable_only: bool,
}

impl Default for SearchLimits {
    fn default() -> SearchLimits {
        SearchLimits { max_depth: 12, max_results: 2000, max_dirs: 20_000, show_hidden: false, printable_only: false }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SearchEnd {
    #[default]
    Done,
    Cancelled,
    ResultLimit,
    DirLimit,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SearchStats {
    pub dirs: usize,
    /// Folders that could not be read (permissions, vanished, errors).
    pub unreadable: usize,
    pub found: usize,
    pub end: SearchEnd,
}

/// A breadth-first search below `root` (nearest hits first). Hits are handed
/// to `emit` in batches as they are found. Symlinked folders are not entered
/// (so a link loop cannot trap it), unreadable folders are counted and
/// skipped, hidden ones are skipped unless asked for. `cancel` is looked at
/// for every folder and every few hundred entries.
pub fn search(
    fs: &dyn Fs,
    root: &Path,
    m: &Matcher,
    lim: &SearchLimits,
    cancel: &AtomicBool,
    emit: &mut dyn FnMut(Vec<FileEntry>, &SearchStats),
) -> SearchStats {
    let mut st = SearchStats::default();
    let mut queue: VecDeque<(PathBuf, usize)> = VecDeque::new();
    queue.push_back((root.to_path_buf(), 0));
    let mut batch: Vec<FileEntry> = Vec::new();
    let mut last_emit = Instant::now();
    let mut seen = 0usize;
    'outer: while let Some((dir, depth)) = queue.pop_front() {
        if cancel.load(Ordering::Relaxed) {
            st.end = SearchEnd::Cancelled;
            break;
        }
        if st.dirs >= lim.max_dirs {
            st.end = SearchEnd::DirLimit;
            break;
        }
        st.dirs += 1;
        let entries = match fs.list(&dir) {
            Ok(e) => e,
            Err(_) => {
                st.unreadable += 1;
                continue;
            }
        };
        for e in entries {
            seen += 1;
            if seen.is_multiple_of(256) && cancel.load(Ordering::Relaxed) {
                st.end = SearchEnd::Cancelled;
                break 'outer;
            }
            if e.hidden && !lim.show_hidden {
                continue;
            }
            if e.is_dir && !e.is_link && depth < lim.max_depth {
                queue.push_back((e.path.clone(), depth + 1));
            }
            if !m.is_match(&e.name) || (lim.printable_only && !e.is_dir && !e.kind.printable()) {
                continue;
            }
            st.found += 1;
            batch.push(e);
            if st.found >= lim.max_results {
                st.end = SearchEnd::ResultLimit;
                break 'outer;
            }
            if batch.len() >= 50 || last_emit.elapsed().as_millis() > 100 {
                emit(std::mem::take(&mut batch), &st);
                last_emit = Instant::now();
            }
        }
        // what was found so far is shown before the next folder is opened (it may not answer)
        if !batch.is_empty() {
            emit(std::mem::take(&mut batch), &st);
            last_emit = Instant::now();
        }
    }
    emit(batch, &st);
    st
}

// ------------------------------------------------------------- operations

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Choice {
    Replace,
    Skip,
    KeepBoth,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Answer {
    pub choice: Choice,
    /// Use this answer for every further conflict of this operation.
    pub all: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub files_done: usize,
    pub files_total: usize,
    pub current: String,
}

#[derive(Clone, Debug, Default)]
pub struct OpReport {
    pub done: usize,
    pub skipped: usize,
    pub errors: Vec<(PathBuf, String)>,
    pub cancelled: bool,
    /// What now exists at the destination (for selecting it afterwards).
    pub created: Vec<PathBuf>,
}

pub type AskFn<'a> = dyn FnMut(&Path) -> Option<Answer> + 'a;
pub type ProgressFn<'a> = dyn FnMut(&Progress) + 'a;

fn err_text(e: &io::Error) -> String {
    match e.kind() {
        io::ErrorKind::PermissionDenied => "permission denied".into(),
        io::ErrorKind::NotFound => "no longer there".into(),
        io::ErrorKind::AlreadyExists => "already exists".into(),
        _ => e.to_string(),
    }
}

/// A name for a new file or folder: no separators, no `.` or `..`, not empty,
/// at most 255 bytes, no control characters.
pub fn valid_file_name(name: &str) -> Result<(), String> {
    let n = name.trim();
    if n.is_empty() {
        return Err("the name is empty".into());
    }
    if n == "." || n == ".." {
        return Err("that name is not allowed".into());
    }
    if n.len() > 255 {
        return Err("the name is longer than 255 bytes".into());
    }
    if n.chars().any(|c| c == '/' || c == '\\' || c == '\0' || c.is_control()) {
        return Err("a name cannot hold / \\ or control characters".into());
    }
    if cfg!(windows) && n.chars().any(|c| matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|')) {
        return Err("a name cannot hold : * ? \" < > |".into());
    }
    Ok(())
}

pub fn new_folder(parent: &Path, name: &str) -> Result<PathBuf, String> {
    valid_file_name(name)?;
    let p = parent.join(name.trim());
    std::fs::create_dir(&p).map_err(|e| format!("{}: {}", p.display(), err_text(&e)))?;
    Ok(p)
}

/// Rename inside the same folder. Never replaces anything.
pub fn rename(path: &Path, new_name: &str) -> Result<PathBuf, String> {
    valid_file_name(new_name)?;
    let parent = path.parent().ok_or("this cannot be renamed")?;
    let target = parent.join(new_name.trim());
    if target == path {
        return Ok(target);
    }
    let old = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    let case_only = old == new_name.trim().to_lowercase();
    if !case_only && std::fs::symlink_metadata(&target).is_ok() {
        return Err(format!("{} already exists", new_name.trim()));
    }
    std::fs::rename(path, &target).map_err(|e| format!("{}: {}", path.display(), err_text(&e)))?;
    Ok(target)
}

/// `name (copy).ext`, `name (copy 2).ext`, ... the first that is free.
pub fn unique_name(dir: &Path, name: &str) -> PathBuf {
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.to_string(), String::new()),
    };
    for n in 1..10_000 {
        let cand = if n == 1 { format!("{stem} (copy){ext}") } else { format!("{stem} (copy {n}){ext}") };
        let p = dir.join(&cand);
        if std::fs::symlink_metadata(&p).is_err() {
            return p;
        }
    }
    dir.join(format!("{stem} (copy {}){ext}", std::process::id()))
}

fn exists_nofollow(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok()
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    }
}

/// The bytes and files below the sources (links count as one file of no
/// size; nothing is followed). Stops counting after a million entries.
fn measure(srcs: &[PathBuf], cancel: &AtomicBool) -> (u64, usize) {
    let (mut bytes, mut files, mut seen) = (0u64, 0usize, 0usize);
    let mut stack: Vec<PathBuf> = srcs.to_vec();
    while let Some(p) = stack.pop() {
        seen += 1;
        if seen > 1_000_000 || cancel.load(Ordering::Relaxed) {
            break;
        }
        let Ok(m) = std::fs::symlink_metadata(&p) else { continue };
        if m.is_dir() {
            if let Ok(rd) = std::fs::read_dir(&p) {
                stack.extend(rd.flatten().map(|e| e.path()));
            }
        } else {
            files += 1;
            if m.is_file() {
                bytes += m.len();
            }
        }
    }
    (bytes, files)
}

struct Copier<'a, 'b> {
    cancel: &'a AtomicBool,
    ask: &'a mut AskFn<'b>,
    progress: &'a mut ProgressFn<'b>,
    remembered: Option<Choice>,
    prog: Progress,
    rep: OpReport,
    last_report: Instant,
    last_bytes: u64,
}

enum Flow {
    Go,
    Stop,
}

impl Copier<'_, '_> {
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    fn tick(&mut self, force: bool) {
        // every 40 ms, and after every 4 MiB (a fast disk moves a lot in 40 ms)
        if force || self.last_report.elapsed().as_millis() >= 40 || self.prog.bytes_done - self.last_bytes >= 4 << 20 {
            self.last_report = Instant::now();
            self.last_bytes = self.prog.bytes_done;
            (self.progress)(&self.prog);
        }
    }

    fn fail(&mut self, p: &Path, e: impl Into<String>) {
        self.rep.errors.push((p.to_path_buf(), e.into()));
    }

    /// Settle a name that is taken: what to do about `dest`. `None`: skip it.
    fn resolve(&mut self, src: &Path, dest: &Path, dir_ok: bool) -> Result<Option<PathBuf>, Flow> {
        if !exists_nofollow(dest) {
            return Ok(Some(dest.to_path_buf()));
        }
        // a folder meeting a folder is merged (the files inside are asked about)
        let dest_is_dir = std::fs::symlink_metadata(dest).map(|m| m.is_dir()).unwrap_or(false);
        if dir_ok && dest_is_dir && !same_file(src, dest) {
            return Ok(Some(dest.to_path_buf()));
        }
        // pasting a file onto itself can only mean "a second copy"
        if same_file(src, dest) {
            let name = dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            return Ok(Some(unique_name(dest.parent().unwrap_or(Path::new(".")), &name)));
        }
        let choice = match self.remembered {
            Some(c) => c,
            None => match (self.ask)(dest) {
                None => return Err(Flow::Stop),
                Some(a) => {
                    if a.all {
                        self.remembered = Some(a.choice);
                    }
                    a.choice
                }
            },
        };
        match choice {
            Choice::Skip => Ok(None),
            Choice::KeepBoth => {
                let name = dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                Ok(Some(unique_name(dest.parent().unwrap_or(Path::new(".")), &name)))
            }
            Choice::Replace => Ok(Some(dest.to_path_buf())),
        }
    }

    fn copy_one(&mut self, src: &Path, dest: &Path, top: bool) -> Flow {
        if self.cancelled() {
            return Flow::Stop;
        }
        let md = match std::fs::symlink_metadata(src) {
            Ok(m) => m,
            Err(e) => {
                self.fail(src, err_text(&e));
                return Flow::Go;
            }
        };
        self.prog.current = src.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let is_dir = md.is_dir();
        let dest = match self.resolve(src, dest, is_dir) {
            Ok(Some(d)) => d,
            Ok(None) => {
                self.rep.skipped += 1;
                self.prog.files_done += 1;
                return Flow::Go;
            }
            Err(f) => return f,
        };
        if is_dir {
            // a folder never goes into itself
            if let (Ok(s), Some(Ok(d))) = (std::fs::canonicalize(src), dest.parent().map(std::fs::canonicalize))
                && (d == s || d.starts_with(&s))
            {
                self.fail(src, "a folder cannot be copied into itself");
                return Flow::Go;
            }
            match std::fs::create_dir(&dest) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists && dest.is_dir() => {}
                Err(e) => {
                    self.fail(src, err_text(&e));
                    return Flow::Go;
                }
            }
            if top {
                self.rep.created.push(dest.clone());
            }
            let rd = match std::fs::read_dir(src) {
                Ok(r) => r,
                Err(e) => {
                    self.fail(src, err_text(&e));
                    return Flow::Go;
                }
            };
            let mut names: Vec<_> = rd.flatten().map(|e| e.file_name()).collect();
            names.sort();
            for n in names {
                if let Flow::Stop = self.copy_one(&src.join(&n), &dest.join(&n), false) {
                    return Flow::Stop;
                }
            }
            #[cfg(unix)]
            {
                let _ = std::fs::set_permissions(&dest, md.permissions());
            }
            return Flow::Go;
        }
        let res = if md.file_type().is_symlink() {
            self.copy_link(src, &dest)
        } else if md.is_file() {
            self.copy_file(src, &dest, &md)
        } else {
            Err("not a regular file (a pipe, device or socket): left alone".into())
        };
        match res {
            Ok(()) => {
                self.rep.done += 1;
                self.prog.files_done += 1;
                if top {
                    self.rep.created.push(dest);
                }
                self.tick(false);
                Flow::Go
            }
            Err(e) if e == "cancelled" => Flow::Stop,
            Err(e) => {
                self.fail(src, e);
                Flow::Go
            }
        }
    }

    fn copy_link(&mut self, src: &Path, dest: &Path) -> Result<(), String> {
        #[cfg(unix)]
        {
            let target = std::fs::read_link(src).map_err(|e| err_text(&e))?;
            if exists_nofollow(dest) {
                let m = std::fs::symlink_metadata(dest).map_err(|e| err_text(&e))?;
                if m.is_dir() {
                    return Err("a folder is in the way".into());
                }
                std::fs::remove_file(dest).map_err(|e| err_text(&e))?;
            }
            std::os::unix::fs::symlink(target, dest).map_err(|e| err_text(&e))
        }
        #[cfg(not(unix))]
        {
            let _ = (src, dest);
            Err("a symbolic link is not copied on this system".into())
        }
    }

    fn copy_file(&mut self, src: &Path, dest: &Path, md: &std::fs::Metadata) -> Result<(), String> {
        use std::io::{Read, Write};
        if std::fs::symlink_metadata(dest).map(|m| m.is_dir()).unwrap_or(false) {
            return Err("a folder is in the way".into());
        }
        let name = dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let tmp = dest.with_file_name(format!(".{name}.axp-part-{}", std::process::id()));
        let mut input = std::fs::File::open(src).map_err(|e| err_text(&e))?;
        let mut out =
            std::fs::OpenOptions::new().write(true).create(true).truncate(true).open(&tmp).map_err(|e| err_text(&e))?;
        let mut buf = vec![0u8; 256 * 1024];
        let r: Result<(), String> = (|| {
            loop {
                if self.cancelled() {
                    return Err("cancelled".into());
                }
                let n = input.read(&mut buf).map_err(|e| err_text(&e))?;
                if n == 0 {
                    break;
                }
                out.write_all(&buf[..n]).map_err(|e| err_text(&e))?;
                self.prog.bytes_done += n as u64;
                self.tick(false);
            }
            out.flush().map_err(|e| err_text(&e))?;
            Ok(())
        })();
        drop(out);
        if let Err(e) = r {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
        let _ = std::fs::set_permissions(&tmp, md.permissions());
        if let Err(e) = std::fs::rename(&tmp, dest) {
            let _ = std::fs::remove_file(&tmp);
            return Err(err_text(&e));
        }
        Ok(())
    }
}

/// Copy (or, with `mv`, move) `srcs` into the folder `dest_dir`. A move
/// first tries a rename; across file systems it copies and then removes the
/// source only if everything of it arrived.
pub fn transfer(
    srcs: &[PathBuf],
    dest_dir: &Path,
    mv: bool,
    cancel: &AtomicBool,
    ask: &mut AskFn<'_>,
    progress: &mut ProgressFn<'_>,
) -> OpReport {
    let (bytes_total, files_total) = measure(srcs, cancel);
    let mut c = Copier {
        cancel,
        ask,
        progress,
        remembered: None,
        prog: Progress { bytes_total, files_total, ..Default::default() },
        rep: OpReport::default(),
        last_report: Instant::now(),
        last_bytes: 0,
    };
    c.tick(true);
    for src in srcs {
        if c.cancelled() {
            break;
        }
        let Some(name) = src.file_name() else {
            c.fail(src, "this cannot be copied");
            continue;
        };
        let dest = dest_dir.join(name);
        if mv {
            // moving something onto itself is nothing to do
            if same_file(src, &dest) && exists_nofollow(&dest) {
                c.rep.skipped += 1;
                continue;
            }
            // a plain rename when the name is free (same file system)
            if !exists_nofollow(&dest) {
                let inside = std::fs::canonicalize(src)
                    .ok()
                    .zip(std::fs::canonicalize(dest_dir).ok())
                    .is_some_and(|(s, d)| src.is_dir() && (d == s || d.starts_with(&s)));
                if inside {
                    c.fail(src, "a folder cannot be moved into itself");
                    continue;
                }
                if std::fs::rename(src, &dest).is_ok() {
                    c.rep.done += 1;
                    c.rep.created.push(dest);
                    continue;
                }
            }
            let (before_errors, before_skipped) = (c.rep.errors.len(), c.rep.skipped);
            let before_created = c.rep.created.len();
            if let Flow::Stop = c.copy_one(src, &dest, true) {
                break;
            }
            // remove the source only when all of it arrived
            if c.rep.errors.len() == before_errors
                && c.rep.skipped == before_skipped
                && c.rep.created.len() > before_created
            {
                let r = match std::fs::symlink_metadata(src) {
                    Ok(m) if m.is_dir() => std::fs::remove_dir_all(src),
                    Ok(_) => std::fs::remove_file(src),
                    Err(e) => Err(e),
                };
                if let Err(e) = r {
                    c.fail(src, format!("copied, but the original could not be removed: {}", err_text(&e)));
                }
            }
        } else if let Flow::Stop = c.copy_one(src, &dest, true) {
            break;
        }
    }
    c.rep.cancelled = c.cancelled();
    c.tick(true);
    c.rep
}

/// Delete for good (see docs/README-full.md, "File browser": no trash).
/// A link is removed, never what it points to. One file failing does not
/// stop the others.
pub fn delete(paths: &[PathBuf], cancel: &AtomicBool, progress: &mut ProgressFn<'_>) -> OpReport {
    let mut rep = OpReport::default();
    let mut prog = Progress { files_total: paths.len(), ..Default::default() };
    for p in paths {
        if cancel.load(Ordering::Relaxed) {
            rep.cancelled = true;
            break;
        }
        prog.current = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        progress(&prog);
        if p.file_name().is_none() || p.parent().is_none() {
            rep.errors.push((p.clone(), "this is a root folder: not deleted".into()));
            continue;
        }
        let r = match std::fs::symlink_metadata(p) {
            Ok(m) if m.is_dir() => std::fs::remove_dir_all(p),
            Ok(_) => std::fs::remove_file(p),
            Err(e) => Err(e),
        };
        match r {
            Ok(()) => rep.done += 1,
            Err(e) => rep.errors.push((p.clone(), err_text(&e))),
        }
        prog.files_done += 1;
    }
    progress(&prog);
    rep
}

// ----------------------------------------------------------- drop helpers

/// What a dropped folder holds that can be printed.
#[derive(Clone, Debug, PartialEq)]
pub struct DirFiles {
    pub path: PathBuf,
    pub files: Vec<PathBuf>,
    /// There were more than the cap.
    pub truncated: bool,
    pub error: Option<String>,
}

pub const MAX_DROP_FILES: usize = 500;

/// The printable files in `dir` (not below it unless `recursive`, then at
/// most 4 levels deep), sorted by name, at most [`MAX_DROP_FILES`].
pub fn printable_in(fs: &dyn Fs, dir: &Path, recursive: bool) -> DirFiles {
    let mut out = DirFiles { path: dir.to_path_buf(), files: Vec::new(), truncated: false, error: None };
    let mut queue = VecDeque::from([(dir.to_path_buf(), 0usize)]);
    while let Some((d, depth)) = queue.pop_front() {
        let mut entries = match fs.list(&d) {
            Ok(e) => e,
            Err(e) => {
                if depth == 0 {
                    out.error = Some(err_text(&e));
                }
                continue;
            }
        };
        sort_entries(&mut entries, SortKey::Name, false);
        for e in entries {
            if e.hidden {
                continue;
            }
            if e.is_dir {
                if recursive && !e.is_link && depth < 4 {
                    queue.push_back((e.path, depth + 1));
                }
            } else if e.kind.printable() {
                if out.files.len() >= MAX_DROP_FILES {
                    out.truncated = true;
                    return out;
                }
                out.files.push(e.path);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("axp-fsops-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn put(p: &Path, data: &str) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, data).unwrap();
    }

    fn no_ask() -> impl FnMut(&Path) -> Option<Answer> {
        |_| panic!("no conflict expected")
    }

    #[test]
    fn kinds_by_name() {
        assert_eq!(kind_of("a.PDF", false), Kind::Pdf);
        assert_eq!(kind_of("a.eps", false), Kind::PostScript);
        assert_eq!(kind_of("a.pxl", false), Kind::Pcl);
        assert_eq!(kind_of("a.urf", false), Kind::Image);
        assert_eq!(kind_of("notes.md", false), Kind::Text);
        assert_eq!(kind_of("a.zip", false), Kind::Other);
        assert_eq!(kind_of(".pdf", false), Kind::Other, "a dot file is not an extension");
        assert_eq!(kind_of("x.pdf", true), Kind::Folder);
        assert!(Kind::Pdf.printable() && !Kind::Other.printable() && !Kind::Folder.printable());
    }

    #[test]
    fn matcher_substring_glob_and_case() {
        let m = Matcher::new("report", false);
        assert!(m.is_match("Quarterly REPORT.pdf") && !m.is_match("notes.txt"));
        assert!(!Matcher::new("report", true).is_match("REPORT.pdf"));
        let g = Matcher::new("*.PDF", false);
        assert!(g.is_match("a.pdf") && g.is_match("b.c.pdf") && !g.is_match("a.pdf.bak"));
        let q = Matcher::new("a?c*", false);
        assert!(q.is_match("abc") && q.is_match("aXcYY") && !q.is_match("ac"));
        assert!(Matcher::new("", false).is_match("anything") && Matcher::new("  ", false).is_empty());
        // no exponential blow-up
        let t = Instant::now();
        assert!(!Matcher::new("a*a*a*a*a*a*a*a*b", false).is_match(&"a".repeat(2000)));
        assert!(t.elapsed().as_millis() < 500);
        // umlauts and the like are matched by characters
        assert!(Matcher::new("ÄPFEL", false).is_match("äpfel.txt"));
    }

    #[test]
    fn sorting_keeps_folders_first() {
        let d = tmp("sort");
        put(&d.join("b.pdf"), "xx");
        put(&d.join("a.txt"), "xxxx");
        put(&d.join("z/inner.txt"), "");
        let mut v = RealFs.list(&d).unwrap();
        sort_entries(&mut v, SortKey::Name, false);
        assert_eq!(v.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["z", "a.txt", "b.pdf"]);
        sort_entries(&mut v, SortKey::Size, true);
        assert_eq!(v.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["z", "a.txt", "b.pdf"]);
        sort_entries(&mut v, SortKey::Name, true);
        assert_eq!(v.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["z", "b.pdf", "a.txt"]);
        sort_entries(&mut v, SortKey::Type, false);
        assert_eq!(v[1].name, "b.pdf", "PDF before text");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn search_finds_nested_files_with_limits_and_skips() {
        let d = tmp("search");
        put(&d.join("a/b/c/deep report.pdf"), "x");
        put(&d.join("a/report.txt"), "x");
        put(&d.join("report-top.ps"), "x");
        put(&d.join(".hidden/report.pdf"), "x");
        let never = AtomicBool::new(false);
        let mut hits = Vec::new();
        let m = Matcher::new("REPORT", false);
        let st = search(&RealFs, &d, &m, &SearchLimits::default(), &never, &mut |b, _| hits.extend(b));
        let names: Vec<_> = hits.iter().map(|e| e.name.clone()).collect();
        assert_eq!(names, ["report-top.ps", "report.txt", "deep report.pdf"], "nearest first, hidden skipped");
        assert_eq!(st.end, SearchEnd::Done);
        // hidden on request, depth limit, result limit, printable filter
        let lim = SearchLimits { show_hidden: true, ..Default::default() };
        let mut n = 0;
        search(&RealFs, &d, &m, &lim, &never, &mut |b, _| n += b.len());
        assert_eq!(n, 4);
        let lim = SearchLimits { max_depth: 1, ..Default::default() };
        let mut n = 0;
        search(&RealFs, &d, &m, &lim, &never, &mut |b, _| n += b.len());
        assert_eq!(n, 2, "the file three levels down is out of reach");
        let lim = SearchLimits { max_results: 2, ..Default::default() };
        let st = search(&RealFs, &d, &m, &lim, &never, &mut |_, _| {});
        assert_eq!((st.found, st.end), (2, SearchEnd::ResultLimit));
        let lim = SearchLimits { printable_only: true, ..Default::default() };
        let mut n = 0;
        search(&RealFs, &d, &Matcher::new("report", false), &lim, &never, &mut |b, _| n += b.len());
        assert_eq!(n, 3, "report.txt is text and printable too");
        let lim = SearchLimits { max_dirs: 2, ..Default::default() };
        assert_eq!(search(&RealFs, &d, &m, &lim, &never, &mut |_, _| {}).end, SearchEnd::DirLimit);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn search_cancels_and_survives_loops_and_unreadable_folders() {
        let d = tmp("search2");
        put(&d.join("x/file.txt"), "x");
        #[cfg(unix)]
        {
            // a link back to the parent: not entered, no endless search
            std::os::unix::fs::symlink(&d, d.join("x/loop")).unwrap();
            std::os::unix::fs::symlink(d.join("x"), d.join("again")).unwrap();
            // a folder nobody may read (root can: then it is simply empty)
            std::fs::create_dir(d.join("locked")).unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(d.join("locked"), std::fs::Permissions::from_mode(0o000)).unwrap();
        }
        let mut hits = Vec::new();
        let st = search(
            &RealFs,
            &d,
            &Matcher::new("file", false),
            &SearchLimits::default(),
            &AtomicBool::new(false),
            &mut |b, _| hits.extend(b),
        );
        assert_eq!(hits.len(), 1, "the link is not followed: {hits:?}");
        assert!(st.dirs <= 4);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(d.join("locked"), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        // cancelled before it starts: nothing is listed
        let st = search(
            &RealFs,
            &d,
            &Matcher::new("file", false),
            &SearchLimits::default(),
            &AtomicBool::new(true),
            &mut |_, _| {},
        );
        assert_eq!((st.end, st.dirs), (SearchEnd::Cancelled, 0));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn new_folder_and_rename_never_replace() {
        let d = tmp("names");
        let f = new_folder(&d, "Projects").unwrap();
        assert!(f.is_dir());
        assert!(new_folder(&d, "Projects").is_err(), "exists");
        for bad in ["", "  ", ".", "..", "a/b", "a\\b", "x\0y", &"n".repeat(256)] {
            assert!(new_folder(&d, bad).is_err(), "{bad:?}");
        }
        put(&d.join("a.txt"), "A");
        put(&d.join("b.txt"), "B");
        assert!(rename(&d.join("a.txt"), "b.txt").is_err());
        assert_eq!(std::fs::read_to_string(d.join("b.txt")).unwrap(), "B", "nothing replaced");
        let r = rename(&d.join("a.txt"), "c.txt").unwrap();
        assert_eq!(std::fs::read_to_string(r).unwrap(), "A");
        assert!(rename(&d.join("nope.txt"), "x.txt").is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn copy_files_and_folders_with_progress() {
        let d = tmp("copy");
        put(&d.join("src/a.txt"), "AAA");
        put(&d.join("src/sub/b.txt"), "BB");
        std::fs::create_dir_all(d.join("dst")).unwrap();
        let mut last = Progress::default();
        let r = transfer(
            &[d.join("src/a.txt"), d.join("src/sub")],
            &d.join("dst"),
            false,
            &AtomicBool::new(false),
            &mut no_ask(),
            &mut |p| last = p.clone(),
        );
        assert_eq!((r.done, r.errors.len(), r.skipped), (2, 0, 0), "{r:?}");
        assert_eq!(std::fs::read_to_string(d.join("dst/sub/b.txt")).unwrap(), "BB");
        assert!(d.join("src/a.txt").exists(), "a copy leaves the original");
        assert_eq!((last.files_done, last.bytes_done, last.bytes_total), (2, 5, 5));
        assert!(
            std::fs::read_dir(d.join("dst")).unwrap().all(|e| !e
                .unwrap()
                .file_name()
                .to_string_lossy()
                .contains("axp-part"))
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn conflicts_replace_skip_keep_both_and_all() {
        let d = tmp("conflict");
        for n in ["one", "two", "three"] {
            put(&d.join(format!("src/{n}.txt")), &format!("new {n}"));
            put(&d.join(format!("dst/{n}.txt")), &format!("old {n}"));
        }
        let srcs: Vec<PathBuf> = ["one", "two", "three"].iter().map(|n| d.join(format!("src/{n}.txt"))).collect();
        let mut asked = Vec::new();
        let answers = [
            Answer { choice: Choice::Replace, all: false },
            Answer { choice: Choice::Skip, all: false },
            Answer { choice: Choice::KeepBoth, all: false },
        ];
        let mut i = 0;
        let r = transfer(
            &srcs,
            &d.join("dst"),
            false,
            &AtomicBool::new(false),
            &mut |p| {
                asked.push(p.to_path_buf());
                i += 1;
                Some(answers[i - 1])
            },
            &mut |_| {},
        );
        assert_eq!(asked.len(), 3);
        assert_eq!((r.done, r.skipped, r.errors.len()), (2, 1, 0), "{r:?}");
        let read = |n: &str| std::fs::read_to_string(d.join("dst").join(n)).unwrap();
        assert_eq!(read("one.txt"), "new one");
        assert_eq!(read("two.txt"), "old two");
        assert_eq!(read("three.txt"), "old three");
        assert_eq!(read("three (copy).txt"), "new three");
        // "for all": asked once
        let mut asks = 0;
        let r = transfer(
            &srcs,
            &d.join("dst"),
            false,
            &AtomicBool::new(false),
            &mut |_| {
                asks += 1;
                Some(Answer { choice: Choice::Skip, all: true })
            },
            &mut |_| {},
        );
        assert_eq!((asks, r.skipped), (1, 3));
        // the user closes the question: the operation stops, nothing is lost
        let r = transfer(&srcs, &d.join("dst"), false, &AtomicBool::new(false), &mut |_| None, &mut |_| {});
        assert_eq!(r.done, 0);
        assert_eq!(read("two.txt"), "old two");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn pasting_onto_itself_makes_a_copy_and_a_folder_never_enters_itself() {
        let d = tmp("self");
        put(&d.join("a.txt"), "A");
        put(&d.join("dir/f.txt"), "F");
        let r = transfer(&[d.join("a.txt")], &d, false, &AtomicBool::new(false), &mut no_ask(), &mut |_| {});
        assert_eq!(r.done, 1);
        assert_eq!(std::fs::read_to_string(d.join("a (copy).txt")).unwrap(), "A");
        let r = transfer(&[d.join("dir")], &d.join("dir"), false, &AtomicBool::new(false), &mut no_ask(), &mut |_| {});
        assert_eq!(r.errors.len(), 1, "{r:?}");
        assert!(r.errors[0].1.contains("into itself"));
        assert!(!d.join("dir/dir").exists());
        let r = transfer(&[d.join("dir")], &d, true, &AtomicBool::new(false), &mut no_ask(), &mut |_| {});
        assert_eq!((r.errors.len(), r.skipped), (0, 1), "moving a folder onto its own place is nothing: {r:?}");
        let r = transfer(&[d.join("dir")], &d.join("dir"), true, &AtomicBool::new(false), &mut no_ask(), &mut |_| {});
        assert_eq!(r.errors.len(), 1, "but never into itself: {r:?}");
        assert!(d.join("dir/f.txt").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn move_renames_and_keeps_the_rest_when_one_fails() {
        let d = tmp("move");
        put(&d.join("s/a.txt"), "A");
        put(&d.join("s/dir/b.txt"), "B");
        std::fs::create_dir_all(d.join("t")).unwrap();
        let r = transfer(
            &[d.join("s/a.txt"), d.join("s/dir"), d.join("s/missing.txt")],
            &d.join("t"),
            true,
            &AtomicBool::new(false),
            &mut no_ask(),
            &mut |_| {},
        );
        assert_eq!((r.done, r.errors.len()), (2, 1), "{r:?}");
        assert!(!d.join("s/a.txt").exists() && d.join("t/a.txt").exists() && d.join("t/dir/b.txt").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn links_are_copied_as_links_and_special_files_are_never_opened() {
        use std::ffi::CString;
        let d = tmp("links");
        put(&d.join("target.txt"), "T");
        std::os::unix::fs::symlink(d.join("target.txt"), d.join("s/ln")).unwrap_or_else(|_| {
            std::fs::create_dir_all(d.join("s")).unwrap();
            std::os::unix::fs::symlink(d.join("target.txt"), d.join("s/ln")).unwrap();
        });
        // a named pipe: opening it for reading would block forever
        let fifo = CString::new(d.join("s/pipe").to_str().unwrap()).unwrap();
        #[allow(unsafe_code)]
        let rc = unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) };
        assert_eq!(rc, 0);
        std::fs::create_dir_all(d.join("t")).unwrap();
        let t = Instant::now();
        let r = transfer(&[d.join("s")], &d.join("t"), false, &AtomicBool::new(false), &mut no_ask(), &mut |_| {});
        assert!(t.elapsed().as_secs() < 5, "the pipe was not opened");
        assert_eq!(r.errors.len(), 1, "{r:?}");
        let copied = std::fs::symlink_metadata(d.join("t/s/ln")).unwrap();
        assert!(copied.file_type().is_symlink(), "copied as a link, not as the file it points to");
        assert!(!d.join("t/s/pipe").exists());
        // deleting a link removes the link, never the target
        let r = delete(&[d.join("t/s/ln")], &AtomicBool::new(false), &mut |_| {});
        assert_eq!(r.done, 1);
        assert!(d.join("target.txt").exists());
        // deleting a link to a folder leaves the folder
        std::os::unix::fs::symlink(d.join("s"), d.join("dirlink")).unwrap();
        assert_eq!(delete(&[d.join("dirlink")], &AtomicBool::new(false), &mut |_| {}).done, 1);
        assert!(d.join("s/a.txt").exists() || d.join("s").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn cancel_stops_a_copy_and_leaves_no_part_file() {
        let d = tmp("cancel");
        let big = vec![7u8; 8 * 1024 * 1024];
        std::fs::create_dir_all(d.join("t")).unwrap();
        std::fs::write(d.join("big.bin"), &big).unwrap();
        let cancel = AtomicBool::new(false);
        let r = transfer(&[d.join("big.bin")], &d.join("t"), false, &cancel, &mut no_ask(), &mut |p| {
            if p.bytes_done > 1_000_000 {
                cancel.store(true, Ordering::Relaxed);
            }
        });
        assert!(r.cancelled);
        assert_eq!(std::fs::read_dir(d.join("t")).unwrap().count(), 0, "neither a half file nor a part file");
        assert!(d.join("big.bin").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn delete_reports_per_file_and_refuses_roots() {
        let d = tmp("delete");
        put(&d.join("a.txt"), "A");
        put(&d.join("dir/x/y.txt"), "Y");
        let r = delete(
            &[d.join("a.txt"), d.join("gone.txt"), d.join("dir"), PathBuf::from("/")],
            &AtomicBool::new(false),
            &mut |_| {},
        );
        assert_eq!((r.done, r.errors.len()), (2, 2), "{r:?}");
        assert!(!d.join("dir").exists() && !d.join("a.txt").exists());
        assert!(Path::new("/").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn dropped_folders_count_printable_files_without_descending_by_default() {
        let d = tmp("drop");
        put(&d.join("f/a.pdf"), "x");
        put(&d.join("f/b.png"), "x");
        put(&d.join("f/c.zip"), "x");
        put(&d.join("f/.hidden.pdf"), "x");
        put(&d.join("f/sub/d.pdf"), "x");
        let flat = printable_in(&RealFs, &d.join("f"), false);
        assert_eq!(flat.files.len(), 2);
        let deep = printable_in(&RealFs, &d.join("f"), true);
        assert_eq!(deep.files.len(), 3);
        let missing = printable_in(&RealFs, &d.join("nope"), false);
        assert!(missing.error.is_some() && missing.files.is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }
}
