//! Desktop integration for an axross tool: the opt-in "Add to application
//! menu" for installs without a package (cargo install, a release archive, an
//! AppImage, a repository run), its exact removal, and the checks behind the
//! packaged `.desktop` file and icons.
//!
//! From axross-shared (`desktop-entry/desktop_entry.rs`), copied into each
//! tool unchanged and listed in its `kit.lock`. The design is in
//! axross-shared `docs/desktop-entry.md`. Only `std`: no crate.
//!
//! * One id per tool, `io.github.c0decave.<tool>`: the `.desktop` file's name,
//!   the icon name, the Wayland app_id (`ViewportBuilder::with_app_id`), the X11
//!   WM_CLASS and `StartupWMClass`. A dock matches a window to its entry by it.
//! * [`Entry::install`] writes `$XDG_DATA_HOME/applications/<id>.desktop` (the
//!   packaged file with `Exec`/`TryExec` set to this program's absolute path,
//!   or `$APPIMAGE`) and the icons under `$XDG_DATA_HOME/icons/hicolor`, and
//!   first a manifest of exactly those files with their SHA-256 in
//!   `$XDG_STATE_HOME/axross-desktop-entry/<id>.manifest`.
//!   [`Entry::remove`] deletes the files of the manifest that are still as
//!   written (an edited one is kept and named), then the manifest.
//! * [`State::offer`]: the first-run question is asked only when no package
//!   installed an entry of this id (`$XDG_DATA_DIRS`), no other user entry is
//!   there, the program is not in Flatpak or Snap, and nobody said "don't ask
//!   again" ([`Entry::decline`]). `AXROSS_NO_DESKTOP_ENTRY_OFFER` (any value)
//!   turns the question off (tests, kiosk setups); Settings still work.
//! * Nothing here runs on the GUI thread: [`Task`] runs the file work on a
//!   thread of its own and wakes the GUI when done.
//! * `update-desktop-database` and `gtk-update-icon-cache` run after a change
//!   only if they are installed, with a time limit, and their failure is a note,
//!   never an error. The icon cache is refreshed only where one already exists
//!   (a new cache would go stale and hide later icons).
//! * On systems without freedesktop menus (Windows, macOS) [`State::supported`]
//!   is false and nothing is offered: there the installer or the app bundle
//!   carries the icon.

use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// A freedesktop system (Linux, the BSDs): menus are `.desktop` files.
pub const FREEDESKTOP: bool = cfg!(all(
    unix,
    not(target_os = "macos"),
    not(target_os = "ios"),
    not(target_os = "android")
));

/// The two command-line switches every tool takes.
pub const INSTALL_FLAG: &str = "--install-desktop-entry";
pub const REMOVE_FLAG: &str = "--remove-desktop-entry";

/// Set (to anything) to never ask the first-run question.
pub const NO_OFFER_ENV: &str = "AXROSS_NO_DESKTOP_ENTRY_OFFER";

const MANIFEST_DIR: &str = "axross-desktop-entry";
const MANIFEST_MAGIC: &str = "axross-desktop-entry 1";
const TOOL_TIMEOUT: Duration = Duration::from_secs(10);

/// One tool's desktop identity, all of it compiled in.
#[derive(Debug)]
pub struct Entry {
    /// `io.github.c0decave.<tool>`.
    pub id: &'static str,
    /// The packaged `.desktop` file (`include_str!`); its `Exec` names the
    /// program by its bare name, which [`Entry::install`] replaces.
    pub desktop: &'static str,
    /// The hicolor PNGs: (pixels, PNG bytes), from the tool's `icons.lock` set.
    pub pngs: &'static [(u32, &'static [u8])],
    /// The scalable icon.
    pub svg: &'static [u8],
    /// Desktop ids the tool's packages used before (a system entry by one of
    /// these names counts as installed too).
    pub legacy_ids: &'static [&'static str],
}

/// Where things are, read once from the process environment (or made up by
/// a test: nothing below reads the environment itself).
#[derive(Clone, Debug, Default)]
pub struct Env {
    /// `$XDG_DATA_HOME`, else `~/.local/share`.
    pub data_home: Option<PathBuf>,
    /// `$XDG_DATA_DIRS`, else `/usr/local/share:/usr/share`.
    pub data_dirs: Vec<PathBuf>,
    /// `$XDG_STATE_HOME`, else `~/.local/state`.
    pub state_home: Option<PathBuf>,
    /// The program a menu entry starts: `$APPIMAGE`, else this executable.
    pub exe: Option<PathBuf>,
    /// `Some("Flatpak")` / `Some("Snap")` inside one.
    pub sandbox: Option<&'static str>,
    /// `$PATH`, to find the cache tools.
    pub path: Vec<PathBuf>,
    /// `AXROSS_NO_DESKTOP_ENTRY_OFFER` was set.
    pub no_offer: bool,
}

fn abs_var(name: &str) -> Option<PathBuf> {
    abs_in(&|n| std::env::var_os(n), name)
}

fn abs_in(get: &dyn Fn(&str) -> Option<std::ffi::OsString>, name: &str) -> Option<PathBuf> {
    get(name).map(PathBuf::from).filter(|p| p.is_absolute())
}

impl Env {
    pub fn from_process() -> Env {
        let mut env = Env::from_lookup(&|n| std::env::var_os(n));
        env.exe = abs_var("APPIMAGE")
            .filter(|p| p.is_file())
            .or_else(|| std::env::current_exe().ok().map(live_path));
        env
    }

    /// The folders from `$HOME` and the XDG variables as `get` reads them
    /// (`$HOME` first - never the passwd entry's home: a test or a sandbox
    /// that sets `HOME` is followed; `$XDG_DATA_HOME` and `$XDG_STATE_HOME`
    /// win over it, as the freedesktop base-directory spec says).
    pub fn from_lookup(get: &dyn Fn(&str) -> Option<std::ffi::OsString>) -> Env {
        let home = abs_in(get, "HOME");
        let data_dirs: Vec<PathBuf> = get("XDG_DATA_DIRS")
            .map(|v| {
                std::env::split_paths(&v)
                    .filter(|p| p.is_absolute())
                    .collect()
            })
            .filter(|v: &Vec<PathBuf>| !v.is_empty())
            .unwrap_or_else(|| vec!["/usr/local/share".into(), "/usr/share".into()]);
        let sandbox =
            if std::env::var_os("FLATPAK_ID").is_some() || Path::new("/.flatpak-info").exists() {
                Some("Flatpak")
            } else if std::env::var_os("SNAP").is_some() {
                Some("Snap")
            } else {
                None
            };
        Env {
            data_home: abs_in(get, "XDG_DATA_HOME")
                .or_else(|| home.as_ref().map(|h| h.join(".local/share"))),
            data_dirs,
            state_home: abs_in(get, "XDG_STATE_HOME")
                .or_else(|| home.as_ref().map(|h| h.join(".local/state"))),
            exe: None,
            sandbox,
            path: get("PATH")
                .map(|v| std::env::split_paths(&v).collect())
                .unwrap_or_default(),
            no_offer: get(NO_OFFER_ENV).is_some(),
        }
    }
}

/// `/proc/self/exe` of a program replaced while it runs reads "<path> (deleted)":
/// the menu entry should start the new file at that path.
fn live_path(p: PathBuf) -> PathBuf {
    if let Some(s) = p.to_str()
        && let Some(base) = s.strip_suffix(" (deleted)")
        && Path::new(base).is_file()
    {
        return PathBuf::from(base);
    }
    p
}

/// What is installed now, and so what Settings may offer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    /// A freedesktop system with a data folder to write to.
    pub supported: bool,
    /// Inside Flatpak or Snap: the sandbox's own export holds the entry.
    pub sandbox: Option<&'static str>,
    /// A package's entry (`$XDG_DATA_DIRS/applications/<id>.desktop`).
    pub system: Option<PathBuf>,
    /// A user entry of this id this module did not write.
    pub foreign: Option<PathBuf>,
    /// The entry this module wrote, and the program it starts.
    pub ours: Option<PathBuf>,
    /// `ours` starts this very program.
    pub current: bool,
    /// "Don't ask again" was chosen.
    pub declined: bool,
    /// The first-run question is switched off for this process.
    pub no_offer: bool,
}

impl State {
    /// Ask on this start?
    pub fn offer(&self) -> bool {
        self.can_add() && self.ours.is_none() && !self.declined && !self.no_offer
    }

    /// Settings may show "Add to application menu" (or "Update" when `ours`
    /// starts another copy of the program).
    pub fn can_add(&self) -> bool {
        self.supported
            && self.sandbox.is_none()
            && self.system.is_none()
            && self.foreign.is_none()
            && !(self.ours.is_some() && self.current)
    }

    /// Settings may show "Remove from application menu".
    pub fn can_remove(&self) -> bool {
        self.ours.is_some()
    }

    /// One line for Settings or Help.
    pub fn summary(&self) -> String {
        if !self.supported {
            return "This system has no freedesktop application menu.".into();
        }
        if let Some(s) = self.sandbox {
            return format!("Installed as a {s}: the {s} adds the menu entry.");
        }
        if let Some(p) = &self.system {
            return format!(
                "In the application menu (installed by a package: {}).",
                p.display()
            );
        }
        if let Some(p) = &self.ours {
            return if self.current {
                "In the application menu (added from here).".into()
            } else {
                format!("In the application menu, but it starts {}.", p.display())
            };
        }
        if let Some(p) = &self.foreign {
            return format!(
                "A menu entry exists that this program did not write: {}.",
                p.display()
            );
        }
        "Not in the application menu.".into()
    }
}

/// What [`Entry::install`] or [`Entry::remove`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// Files written or deleted.
    pub files: Vec<PathBuf>,
    /// Files left alone (changed since they were written).
    pub kept: Vec<PathBuf>,
    /// Cache tools that were missing or failed (never an error).
    pub notes: Vec<String>,
}

impl Report {
    /// A short sentence for a status line.
    pub fn summary(&self, verb: &str) -> String {
        let mut s = format!("{verb} {} file(s).", self.files.len());
        if !self.kept.is_empty() {
            let _ = write!(s, " Kept {} changed file(s):", self.kept.len());
            for k in &self.kept {
                let _ = write!(s, " {}", k.display());
            }
        }
        s
    }
}

impl Entry {
    fn desktop_path(&self, data_home: &Path) -> PathBuf {
        data_home
            .join("applications")
            .join(format!("{}.desktop", self.id))
    }

    fn manifest_path(&self, state_home: &Path) -> PathBuf {
        state_home
            .join(MANIFEST_DIR)
            .join(format!("{}.manifest", self.id))
    }

    fn declined_path(&self, state_home: &Path) -> PathBuf {
        state_home
            .join(MANIFEST_DIR)
            .join(format!("{}.declined", self.id))
    }

    /// The window icon: the largest PNG up to 256 px.
    pub fn window_icon_png(&self) -> &'static [u8] {
        self.pngs
            .iter()
            .filter(|(px, _)| *px <= 256)
            .max_by_key(|(px, _)| *px)
            .or_else(|| self.pngs.first())
            .map(|(_, png)| *png)
            .unwrap_or(&[])
    }

    /// Every file an install writes, with its bytes (the `.desktop` text needs
    /// the program's path).
    fn files(&self, data_home: &Path, exe: &Path) -> Result<Vec<(PathBuf, Vec<u8>)>, String> {
        let mut out = vec![(
            self.desktop_path(data_home),
            user_desktop_text(self, exe)?.into_bytes(),
        )];
        let hicolor = data_home.join("icons").join("hicolor");
        for (px, png) in self.pngs {
            out.push((
                hicolor
                    .join(format!("{px}x{px}"))
                    .join("apps")
                    .join(format!("{}.png", self.id)),
                png.to_vec(),
            ));
        }
        out.push((
            hicolor
                .join("scalable/apps")
                .join(format!("{}.svg", self.id)),
            self.svg.to_vec(),
        ));
        Ok(out)
    }

    /// What is installed now (reads a few small files: run it in a [`Task`]).
    pub fn state(&self, env: &Env) -> State {
        let mut st = State {
            supported: FREEDESKTOP && env.data_home.is_some() && env.state_home.is_some(),
            sandbox: env.sandbox,
            no_offer: env.no_offer,
            ..State::default()
        };
        if !st.supported {
            return st;
        }
        let (Some(data_home), Some(state_home)) = (&env.data_home, &env.state_home) else {
            return st;
        };
        let names: Vec<String> = std::iter::once(self.id)
            .chain(self.legacy_ids.iter().copied())
            .map(|n| format!("{n}.desktop"))
            .collect();
        st.system = env
            .data_dirs
            .iter()
            .filter(|d| *d != data_home)
            .flat_map(|d| names.iter().map(move |n| d.join("applications").join(n)))
            .find(|p| p.is_file());
        let manifest = read_manifest(&self.manifest_path(state_home));
        let desktop = self.desktop_path(data_home);
        match &manifest {
            Some(m) if m.files.iter().any(|(_, p)| *p == desktop) => {
                st.current = env.exe.as_ref() == Some(&m.exec);
                st.ours = Some(m.exec.clone());
            }
            _ => {}
        }
        if st.ours.is_none() && desktop.exists() {
            st.foreign = Some(desktop);
        }
        st.declined = self.declined_path(state_home).exists();
        st
    }

    /// Write the menu entry and the icons (see the module text).
    pub fn install(&self, env: &Env) -> Result<Report, String> {
        let st = self.state(env);
        if !st.supported {
            return Err(st.summary());
        }
        if let Some(s) = st.sandbox {
            return Err(format!("Not inside {s}: the {s} adds the menu entry."));
        }
        if let Some(p) = &st.system {
            return Err(format!(
                "A package installed the menu entry already: {}.",
                p.display()
            ));
        }
        if let Some(p) = &st.foreign {
            return Err(format!(
                "{} exists and was not written by this program; it is left alone.",
                p.display()
            ));
        }
        let (Some(data_home), Some(state_home)) = (&env.data_home, &env.state_home) else {
            return Err(st.summary());
        };
        let exe = env
            .exe
            .as_deref()
            .ok_or("The program's own path is unknown.")?;
        let files = self.files(data_home, exe)?;
        let manifest_path = self.manifest_path(state_home);
        let old = read_manifest(&manifest_path);
        // an existing file must be one we wrote and nobody changed since
        for (path, bytes) in &files {
            if !path.exists() {
                continue;
            }
            let have = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
            if have == *bytes {
                continue;
            }
            let ours = old.as_ref().is_some_and(|m| {
                m.files
                    .iter()
                    .any(|(h, p)| p == path && *h == hex(&sha256(&have)))
            });
            if !ours {
                return Err(format!(
                    "{} exists and was not written by this program; it is left alone.",
                    path.display()
                ));
            }
        }
        for (path, _) in &files {
            check_line(path)?;
        }
        // the manifest first: a crash half-way leaves only files it names
        let mut text = format!("{MANIFEST_MAGIC}\nid {}\nexec {}\n", self.id, line_of(exe)?);
        for (path, bytes) in &files {
            let _ = writeln!(text, "file {} {}", hex(&sha256(bytes)), line_of(path)?);
        }
        // files of an older manifest this install no longer writes (a dropped size)
        let mut report = Report::default();
        if let Some(m) = &old {
            for (h, p) in &m.files {
                if !files.iter().any(|(q, _)| q == p) {
                    remove_if_unchanged(p, h, &mut report);
                }
            }
            report.files.clear();
        }
        write_atomic(&manifest_path, text.as_bytes())?;
        for (path, bytes) in &files {
            write_atomic(path, bytes)?;
            report.files.push(path.clone());
        }
        refresh_caches(data_home, &env.path, &mut report.notes);
        Ok(report)
    }

    /// Delete exactly what [`Entry::install`] wrote (an edited file is kept).
    pub fn remove(&self, env: &Env) -> Result<Report, String> {
        let (Some(data_home), Some(state_home)) = (&env.data_home, &env.state_home) else {
            return Err("No data folder: nothing to remove.".into());
        };
        let manifest_path = self.manifest_path(state_home);
        let Some(m) = read_manifest(&manifest_path) else {
            return Err("This program added no menu entry: nothing to remove.".into());
        };
        let mut report = Report::default();
        for (h, p) in &m.files {
            remove_if_unchanged(p, h, &mut report);
        }
        std::fs::remove_file(&manifest_path)
            .map_err(|e| format!("{}: {e}", manifest_path.display()))?;
        refresh_caches(data_home, &env.path, &mut report.notes);
        Ok(report)
    }

    /// "Don't ask again".
    pub fn decline(&self, env: &Env) -> Result<(), String> {
        let state_home = env.state_home.as_ref().ok_or("No state folder.")?;
        write_atomic(&self.declined_path(state_home), b"declined\n")
    }

    /// `--install-desktop-entry` / `--remove-desktop-entry`: `Some(exit code)`
    /// when `arg` is one of them (the result on stdout, an error on stderr).
    pub fn cli(&self, arg: &str) -> Option<i32> {
        type Run = fn(&Entry, &Env) -> Result<Report, String>;
        let (verb, run): (&str, Run) = match arg {
            INSTALL_FLAG => ("Wrote", Entry::install),
            REMOVE_FLAG => ("Removed", Entry::remove),
            _ => return None,
        };
        let env = Env::from_process();
        Some(match run(self, &env) {
            Ok(r) => {
                for f in &r.files {
                    println!("{}", f.display());
                }
                for n in &r.notes {
                    println!("note: {n}");
                }
                println!("{}", r.summary(verb));
                0
            }
            Err(e) => {
                eprintln!("{e}");
                1
            }
        })
    }

    /// [`Entry::state`] on a thread of its own.
    pub fn state_task(&'static self, wake: impl FnOnce() + Send + 'static) -> Task<State> {
        Task::spawn(move || self.state(&Env::from_process()), wake)
    }

    /// [`Entry::install`] on a thread of its own; the result carries the new state.
    pub fn install_task(
        &'static self,
        wake: impl FnOnce() + Send + 'static,
    ) -> Task<(Result<Report, String>, State)> {
        Task::spawn(
            move || {
                let env = Env::from_process();
                (self.install(&env), self.state(&env))
            },
            wake,
        )
    }

    /// [`Entry::remove`] on a thread of its own; the result carries the new state.
    pub fn remove_task(
        &'static self,
        wake: impl FnOnce() + Send + 'static,
    ) -> Task<(Result<Report, String>, State)> {
        Task::spawn(
            move || {
                let env = Env::from_process();
                (self.remove(&env), self.state(&env))
            },
            wake,
        )
    }

    /// [`Entry::decline`] on a thread of its own.
    pub fn decline_task(
        &'static self,
        wake: impl FnOnce() + Send + 'static,
    ) -> Task<Result<(), String>> {
        Task::spawn(move || self.decline(&Env::from_process()), wake)
    }
}

/// Work on a thread of its own; the GUI polls it each frame.
pub struct Task<T> {
    rx: mpsc::Receiver<T>,
    out: Option<T>,
    /// The result came (it may have been taken since).
    arrived: bool,
}

impl<T: Send + 'static> Task<T> {
    /// Run `work`, then `wake` (a repaint request).
    pub fn spawn(
        work: impl FnOnce() -> T + Send + 'static,
        wake: impl FnOnce() + Send + 'static,
    ) -> Task<T> {
        let (tx, rx) = mpsc::channel();
        let job = move || {
            let _ = tx.send(work());
            wake();
        };
        // no thread: the sender is dropped with `job`, and `failed` says so
        let _ = std::thread::Builder::new()
            .name("desktop-entry".into())
            .spawn(job);
        Task {
            rx,
            out: None,
            arrived: false,
        }
    }

    /// The result, once there.
    pub fn poll(&mut self) -> Option<&T> {
        self.receive();
        self.out.as_ref()
    }

    fn receive(&mut self) -> bool {
        if !self.arrived {
            match self.rx.try_recv() {
                Ok(v) => {
                    self.out = Some(v);
                    self.arrived = true;
                }
                Err(mpsc::TryRecvError::Disconnected) => return false,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        true
    }

    /// The result, taken out (later calls give `None`).
    pub fn take(&mut self) -> Option<T> {
        self.poll();
        self.out.take()
    }

    /// The thread ended without a result (it panicked or never started).
    pub fn failed(&mut self) -> bool {
        !self.receive()
    }
}

// ------------------------------------------------------------ the .desktop

/// Characters that make an `Exec` argument need quotes (Desktop Entry Spec,
/// "The Exec key").
const RESERVED: &[char] = &[
    ' ', '\t', '\n', '"', '\'', '\\', '>', '<', '~', '|', '&', ';', '$', '*', '?', '#', '(', ')',
    '`',
];

/// One `Exec` argument for a path, escaped for the quoting rules and then
/// for the string value the key is.
pub fn exec_arg(path: &Path) -> Result<String, String> {
    let s = path
        .to_str()
        .ok_or_else(|| format!("{}: not UTF-8", path.display()))?;
    if s.contains(['\n', '\r']) || s.chars().any(char::is_control) {
        return Err(format!("{s:?}: a control character in the path"));
    }
    let mut arg = if s.contains(RESERVED) {
        let mut q = String::from("\"");
        for c in s.chars() {
            if matches!(c, '"' | '`' | '$' | '\\') {
                q.push('\\');
            }
            q.push(c);
        }
        q.push('"');
        q
    } else {
        s.to_string()
    };
    arg = arg.replace('%', "%%");
    Ok(arg.replace('\\', "\\\\"))
}

/// A path as a plain string value (`TryExec`).
fn string_value(path: &Path) -> Result<String, String> {
    let s = path
        .to_str()
        .ok_or_else(|| format!("{}: not UTF-8", path.display()))?;
    if s.chars().any(char::is_control) {
        return Err(format!("{s:?}: a control character in the path"));
    }
    Ok(s.replace('\\', "\\\\"))
}

/// The value after the program of an `Exec` value (`axross-amp %U` -> ` %U`).
fn exec_rest(value: &str) -> &str {
    if let Some(quoted) = value.strip_prefix('"') {
        let mut esc = false;
        for (i, c) in quoted.char_indices() {
            match c {
                '\\' if !esc => esc = true,
                '"' if !esc => return &quoted[i + 1..],
                _ => esc = false,
            }
        }
        ""
    } else {
        value.find(' ').map_or("", |i| &value[i..])
    }
}

/// The packaged `.desktop` text for a user install: `Exec` in every group
/// starts `exe`, `TryExec` is `exe`, and a comment says who wrote it.
pub fn user_desktop_text(entry: &Entry, exe: &Path) -> Result<String, String> {
    validate(entry.desktop)?;
    let program = exec_arg(exe)?;
    let try_exec = string_value(exe)?;
    let mut out = format!(
        "# Written by {} {INSTALL_FLAG}; {REMOVE_FLAG} deletes it.\n",
        exe.file_name().and_then(|n| n.to_str()).unwrap_or(entry.id)
    );
    // the packaged TryExec is replaced; without one, it follows the main Exec
    let mut in_main = false;
    let packaged_try = entry.desktop.lines().any(|l| {
        let t = l.trim_start();
        if t.starts_with('[') {
            in_main = t.starts_with("[Desktop Entry]");
        }
        in_main && t.starts_with("TryExec=")
    });
    in_main = false;
    for line in entry.desktop.lines() {
        let t = line.trim_start();
        if t.starts_with('[') {
            in_main = t.starts_with("[Desktop Entry]");
        }
        if let Some(v) = t.strip_prefix("Exec=") {
            let _ = writeln!(out, "Exec={program}{}", exec_rest(v.trim()));
            if in_main && !packaged_try {
                let _ = writeln!(out, "TryExec={try_exec}");
            }
        } else if t.starts_with("TryExec=") {
            if in_main {
                let _ = writeln!(out, "TryExec={try_exec}");
            }
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    Ok(out)
}

/// A small Desktop Entry check (what `desktop-file-validate` would refuse
/// first): groups, keys, no duplicates, the required keys of an
/// application, booleans, lists ending in `;`, `Exec` field codes.
pub fn validate(text: &str) -> Result<(), String> {
    let mut group: Option<String> = None;
    let mut keys: Vec<String> = Vec::new();
    let mut groups: Vec<String> = Vec::new();
    let mut main: Vec<(String, String)> = Vec::new();
    for (n, raw) in text.lines().enumerate() {
        let n = n + 1;
        let line = raw.trim_end();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(name) = line.strip_prefix('[') {
            let name = name
                .strip_suffix(']')
                .ok_or(format!("line {n}: a group header without ]"))?;
            if name.is_empty() || name.contains(['[', ']']) || name.chars().any(char::is_control) {
                return Err(format!("line {n}: bad group name {name:?}"));
            }
            if groups.iter().any(|g| g == name) {
                return Err(format!("line {n}: group [{name}] twice"));
            }
            if groups.is_empty() && name != "Desktop Entry" {
                return Err(format!("line {n}: the first group must be [Desktop Entry]"));
            }
            groups.push(name.into());
            group = Some(name.into());
            keys.clear();
            continue;
        }
        let Some(g) = &group else {
            return Err(format!("line {n}: a key before [Desktop Entry]"));
        };
        let (key, value) = line
            .split_once('=')
            .ok_or(format!("line {n}: neither key=value nor a comment"))?;
        let key = key.trim_end();
        let value = value.trim_start();
        let base = key.split('[').next().unwrap_or("");
        let locale_ok = key == base
            || (key.ends_with(']')
                && key.len() > base.len() + 2
                && !key[base.len() + 1..key.len() - 1].contains(['[', ']']));
        if base.is_empty()
            || !base.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            || !locale_ok
        {
            return Err(format!("line {n}: bad key {key:?}"));
        }
        if keys.iter().any(|k| k == key) {
            return Err(format!("line {n}: key {key} twice in [{g}]"));
        }
        keys.push(key.into());
        if g == "Desktop Entry" {
            main.push((key.into(), value.into()));
        }
        if matches!(
            base,
            "Terminal"
                | "StartupNotify"
                | "NoDisplay"
                | "Hidden"
                | "SingleMainWindow"
                | "DBusActivatable"
                | "PrefersNonDefaultGPU"
        ) && !matches!(value, "true" | "false")
        {
            return Err(format!("line {n}: {key} must be true or false"));
        }
        if matches!(
            base,
            "Categories"
                | "Keywords"
                | "MimeType"
                | "Actions"
                | "OnlyShowIn"
                | "NotShowIn"
                | "Implements"
        ) && !value.is_empty()
            && !value.ends_with(';')
        {
            return Err(format!("line {n}: {key} must end with ;"));
        }
        if base == "Exec" {
            check_exec(value).map_err(|e| format!("line {n}: Exec: {e}"))?;
        }
    }
    if groups.is_empty() {
        return Err("no [Desktop Entry] group".into());
    }
    let get = |k: &str| {
        main.iter()
            .find(|(key, _)| key == k)
            .map(|(_, v)| v.as_str())
    };
    match get("Type") {
        Some("Application") => {}
        Some(t) => {
            return Err(format!(
                "Type={t}: an application entry is Type=Application"
            ));
        }
        None => return Err("no Type key".into()),
    }
    for k in ["Name", "Exec", "Icon"] {
        if get(k).is_none_or(str::is_empty) {
            return Err(format!("no {k} key"));
        }
    }
    Ok(())
}

fn check_exec(value: &str) -> Result<(), String> {
    let mut chars = value.chars().peekable();
    let mut quoted = false;
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                // a string-level escape; in quotes "\\\\" stands for one backslash
                chars.next();
            }
            '"' => quoted = !quoted,
            '%' => match chars.next() {
                Some('f' | 'F' | 'u' | 'U' | 'i' | 'c' | 'k' | '%') => {}
                Some(x) if "dDnNvm".contains(x) => {}
                other => return Err(format!("unknown field code %{}", other.unwrap_or(' '))),
            },
            _ => {}
        }
    }
    if quoted {
        return Err("an unclosed quote".into());
    }
    Ok(())
}

/// The packaged `.desktop` agrees with the id (the tool's own test calls
/// this): valid, `Icon` and `StartupWMClass` are the id.
pub fn check_packaged(entry: &Entry) -> Result<(), String> {
    validate(entry.desktop)?;
    let mut in_main = false;
    let (mut icon, mut class) = (None, None);
    for line in entry.desktop.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            in_main = t == "[Desktop Entry]";
        } else if in_main {
            if let Some(v) = t.strip_prefix("Icon=") {
                icon = Some(v.trim());
            } else if let Some(v) = t.strip_prefix("StartupWMClass=") {
                class = Some(v.trim());
            }
        }
    }
    if icon != Some(entry.id) {
        return Err(format!(
            "Icon={} is not the id {}",
            icon.unwrap_or("-"),
            entry.id
        ));
    }
    if class != Some(entry.id) {
        return Err(format!(
            "StartupWMClass={} is not the id {}",
            class.unwrap_or("-"),
            entry.id
        ));
    }
    if entry.pngs.is_empty() || entry.svg.is_empty() {
        return Err("no icons compiled in".into());
    }
    for (px, png) in entry.pngs {
        if png_size(png) != Some((*px, *px)) {
            return Err(format!("the {px} px icon is not a {px}x{px} PNG"));
        }
    }
    Ok(())
}

/// Width and height of a PNG.
pub fn png_size(png: &[u8]) -> Option<(u32, u32)> {
    if png.len() < 24 || &png[..8] != b"\x89PNG\r\n\x1a\n" || &png[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes(png[16..20].try_into().ok()?);
    let h = u32::from_be_bytes(png[20..24].try_into().ok()?);
    Some((w, h))
}

/// Check an icon folder against its `icons.lock` (written by axross-shared
/// `icons/make_icons.py`): every listed file present with its SHA-256,
/// nothing unlisted in `hicolor/` or `src/`, no stray `.ico`/`.icns`.
/// Returns the number of files checked.
pub fn check_icon_lock(dir: &Path) -> Result<usize, String> {
    let lock_path = dir.join("icons.lock");
    let text =
        std::fs::read_to_string(&lock_path).map_err(|e| format!("{}: {e}", lock_path.display()))?;
    let mut listed: Vec<(String, String)> = Vec::new();
    let mut id = String::new();
    for (n, line) in text.lines().enumerate() {
        if let Some(h) = line.strip_prefix("# ") {
            if let Some(v) = h.strip_prefix("id ") {
                id = v.to_string();
            }
            continue;
        }
        if line.trim().is_empty() {
            continue;
        }
        let (h, rel) = line
            .split_once("  ")
            .ok_or(format!("icons.lock line {}: not '<sha256>  <path>'", n + 1))?;
        if h.len() != 64
            || rel.starts_with('/')
            || rel.split('/').any(|p| p == ".." || p.is_empty())
        {
            return Err(format!("icons.lock line {}: bad entry", n + 1));
        }
        listed.push((h.to_string(), rel.to_string()));
    }
    if id.is_empty()
        || !listed.iter().any(|(_, r)| r.starts_with("src/"))
        || !listed.iter().any(|(_, r)| !r.starts_with("src/"))
    {
        return Err("icons.lock: no id, sources or outputs".into());
    }
    let mut problems = Vec::new();
    for (h, rel) in &listed {
        match std::fs::read(dir.join(rel)) {
            Ok(b) if hex(&sha256(&b)) == *h => {}
            Ok(_) => problems.push(format!(
                "{rel}: differs from icons.lock (edited without make_icons.py?)"
            )),
            Err(e) => problems.push(format!("{rel}: {e}")),
        }
        if !rel.starts_with("src/") && !rel.contains(id.as_str()) {
            problems.push(format!("{rel}: not named by the id {id}"));
        }
    }
    let mut present = Vec::new();
    for sub in ["hicolor", "src"] {
        walk(&dir.join(sub), &mut present);
    }
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_file() && p.extension().is_some_and(|x| x == "ico" || x == "icns") {
                present.push(p);
            }
        }
    }
    for p in present {
        let rel = p
            .strip_prefix(dir)
            .map(|r| r.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        if !listed.iter().any(|(_, r)| *r == rel) {
            problems.push(format!("{rel}: not in icons.lock"));
        }
    }
    if problems.is_empty() {
        Ok(listed.len())
    } else {
        Err(problems.join("\n"))
    }
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out);
        } else {
            out.push(p);
        }
    }
}

// ------------------------------------------------------------- files

struct Manifest {
    exec: PathBuf,
    files: Vec<(String, PathBuf)>,
}

fn read_manifest(path: &Path) -> Option<Manifest> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut lines = text.lines();
    if lines.next()? != MANIFEST_MAGIC {
        return None;
    }
    let mut exec = None;
    let mut files = Vec::new();
    for line in lines {
        if let Some(p) = line.strip_prefix("exec ") {
            exec = Some(PathBuf::from(p));
        } else if let Some(rest) = line.strip_prefix("file ") {
            let (h, p) = rest.split_once(' ')?;
            let p = PathBuf::from(p);
            if h.len() != 64 || !p.is_absolute() {
                return None;
            }
            files.push((h.to_string(), p));
        }
    }
    Some(Manifest { exec: exec?, files })
}

/// A path as one manifest line (no line breaks).
fn line_of(p: &Path) -> Result<&str, String> {
    let s = p
        .to_str()
        .ok_or_else(|| format!("{}: not UTF-8", p.display()))?;
    check_line(p)?;
    Ok(s)
}

fn check_line(p: &Path) -> Result<(), String> {
    match p.to_str() {
        Some(s) if !s.contains(['\n', '\r']) && p.is_absolute() => Ok(()),
        _ => Err(format!("{}: not a usable path", p.display())),
    }
}

fn remove_if_unchanged(path: &Path, want: &str, report: &mut Report) {
    match std::fs::read(path) {
        Ok(b) if hex(&sha256(&b)) == want => match std::fs::remove_file(path) {
            Ok(()) => report.files.push(path.to_path_buf()),
            Err(e) => report.notes.push(format!("{}: {e}", path.display())),
        },
        Ok(_) => report.kept.push(path.to_path_buf()),
        Err(_) => {} // gone already
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let err = |e: io::Error| format!("{}: {e}", path.display());
    let dir = path
        .parent()
        .ok_or_else(|| format!("{}: no folder", path.display()))?;
    std::fs::create_dir_all(dir).map_err(err)?;
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    std::fs::write(&tmp, bytes).map_err(err)?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        err(e)
    })
}

/// Refresh the menu and icon caches where the tools are installed.
fn refresh_caches(data_home: &Path, path: &[PathBuf], notes: &mut Vec<String>) {
    let apps = data_home.join("applications");
    let hicolor = data_home.join("icons/hicolor");
    if let Some(tool) = find_tool("update-desktop-database", path) {
        run_tool(&tool, &["-q".as_ref(), apps.as_os_str()], notes);
    }
    if hicolor.join("icon-theme.cache").is_file()
        && let Some(tool) = find_tool("gtk-update-icon-cache", path)
    {
        run_tool(
            &tool,
            &[
                "-q".as_ref(),
                "-t".as_ref(),
                "-f".as_ref(),
                hicolor.as_os_str(),
            ],
            notes,
        );
    }
}

fn find_tool(name: &str, path: &[PathBuf]) -> Option<PathBuf> {
    if !FREEDESKTOP {
        return None;
    }
    path.iter()
        .filter(|d| d.is_absolute())
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

fn run_tool(tool: &Path, args: &[&std::ffi::OsStr], notes: &mut Vec<String>) {
    // unix-only: find_tool finds nothing off freedesktop systems
    let child = std::process::Command::new(tool)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => {
            notes.push(format!("{}: {e}", tool.display()));
            return;
        }
    };
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(st)) if st.success() => return,
            Ok(Some(st)) => {
                notes.push(format!("{}: {st}", tool.display()));
                return;
            }
            Ok(None) if start.elapsed() < TOOL_TIMEOUT => {
                std::thread::sleep(Duration::from_millis(20))
            }
            Ok(None) | Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                notes.push(format!(
                    "{}: no answer in {} s, stopped",
                    tool.display(),
                    TOOL_TIMEOUT.as_secs()
                ));
                return;
            }
        }
    }
}

// ------------------------------------------------------------- SHA-256

/// SHA-256 (FIPS 180-4), for the manifest and `icons.lock`.
pub fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&((data.len() as u64).wrapping_mul(8)).to_be_bytes());
    for block in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (i, word) in block.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let mut v = h;
        for i in 0..64 {
            let s1 = v[4].rotate_right(6) ^ v[4].rotate_right(11) ^ v[4].rotate_right(25);
            let ch = (v[4] & v[5]) ^ (!v[4] & v[6]);
            let t1 = v[7]
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = v[0].rotate_right(2) ^ v[0].rotate_right(13) ^ v[0].rotate_right(22);
            let maj = (v[0] & v[1]) ^ (v[0] & v[2]) ^ (v[1] & v[2]);
            let t2 = s0.wrapping_add(maj);
            v[7] = v[6];
            v[6] = v[5];
            v[5] = v[4];
            v[4] = v[3].wrapping_add(t1);
            v[3] = v[2];
            v[2] = v[1];
            v[1] = v[0];
            v[0] = t1.wrapping_add(t2);
        }
        for (a, b) in h.iter_mut().zip(v) {
            *a = a.wrapping_add(b);
        }
    }
    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[4 * i..4 * i + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

/// Lower-case hex.
pub fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 2x2 PNG header is enough for the size checks.
    fn fake_png(px: u32) -> &'static [u8] {
        let mut v = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        v.extend_from_slice(&px.to_be_bytes());
        v.extend_from_slice(&px.to_be_bytes());
        v.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
        Box::leak(v.into_boxed_slice())
    }

    const DESKTOP: &str = "[Desktop Entry]\nType=Application\nName=axross-test\nComment=A test\nExec=axross-test %U\nIcon=io.github.c0decave.axross-test\nTerminal=false\nCategories=Utility;\nStartupWMClass=io.github.c0decave.axross-test\n\n[Desktop Action new]\nName=New window\nExec=axross-test --new\n";

    fn entry() -> &'static Entry {
        Box::leak(Box::new(Entry {
            id: "io.github.c0decave.axross-test",
            desktop: DESKTOP,
            pngs: Box::leak(
                vec![
                    (16, fake_png(16)),
                    (256, fake_png(256)),
                    (512, fake_png(512)),
                ]
                .into_boxed_slice(),
            ),
            svg: b"<svg/>",
            legacy_ids: &["axross-test"],
        }))
    }

    struct Home(PathBuf);
    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A made-up HOME with its own system data folder.
    fn home(tag: &str) -> (Home, Env) {
        // a plain path (no characters Exec would quote), one per test
        let base =
            std::env::temp_dir().join(format!("desktop-entry-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("bin")).unwrap();
        let exe = base.join("bin/axross-test");
        std::fs::write(&exe, b"").unwrap();
        let env = Env {
            data_home: Some(base.join("home/.local/share")),
            data_dirs: vec![base.join("usr/share")],
            state_home: Some(base.join("home/.local/state")),
            exe: Some(exe),
            sandbox: None,
            path: vec![],
            no_offer: false,
        };
        (Home(base), env)
    }

    /// `$HOME` is followed (not the passwd entry's home); the
    /// XDG variables win over it, a relative one is ignored.
    #[test]
    fn the_folders_follow_home_and_the_xdg_variables() {
        let vars = |pairs: Vec<(&'static str, &'static str)>| {
            move |n: &str| {
                pairs
                    .iter()
                    .find(|(k, _)| *k == n)
                    .map(|(_, v)| std::ffi::OsString::from(*v))
            }
        };
        let e = Env::from_lookup(&vars(vec![("HOME", "/tmp/axt-h")]));
        assert_eq!(e.data_home, Some(PathBuf::from("/tmp/axt-h/.local/share")));
        assert_eq!(e.state_home, Some(PathBuf::from("/tmp/axt-h/.local/state")));
        let e = Env::from_lookup(&vars(vec![
            ("HOME", "/tmp/axt-h"),
            ("XDG_DATA_HOME", "/tmp/axt-x/share"),
            ("XDG_STATE_HOME", "relative/state"),
        ]));
        assert_eq!(e.data_home, Some(PathBuf::from("/tmp/axt-x/share")));
        assert_eq!(e.state_home, Some(PathBuf::from("/tmp/axt-h/.local/state")));
        assert_eq!(Env::from_lookup(&vars(vec![])).data_home, None);
    }

    #[test]
    fn sha256_vectors() {
        assert_eq!(
            hex(&sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex(&sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hex(&sha256(
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
            )),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        assert_eq!(
            hex(&sha256(&[b'a'; 1000])),
            "41edece42d63e8d9bf515a9ba6932e1c20cbc9f5a5d134645adb5db1b9737ea3"
        );
    }

    #[test]
    fn the_packaged_entry_checks() {
        check_packaged(entry()).unwrap();
        let bad = Entry {
            desktop: "[Desktop Entry]\nType=Application\nName=x\nExec=x\nIcon=other\n",
            ..*entry()
        };
        assert!(check_packaged(&bad).unwrap_err().contains("Icon"));
    }

    #[test]
    fn validate_refuses_what_desktop_file_validate_would() {
        for (text, why) in [
            ("Type=Application\n", "before"),
            ("[Other]\nType=Application\n", "first group"),
            (
                "[Desktop Entry]\nType=Application\nName=a\nName=b\nExec=a\nIcon=a\n",
                "twice",
            ),
            (
                "[Desktop Entry]\nType=Application\nName=a\nExec=a\n",
                "Icon",
            ),
            (
                "[Desktop Entry]\nType=Link\nName=a\nExec=a\nIcon=a\n",
                "Type",
            ),
            (
                "[Desktop Entry]\nType=Application\nName=a\nExec=a\nIcon=a\nTerminal=yes\n",
                "true or false",
            ),
            (
                "[Desktop Entry]\nType=Application\nName=a\nExec=a\nIcon=a\nCategories=Utility\n",
                "end with",
            ),
            (
                "[Desktop Entry]\nType=Application\nName=a\nExec=a %x\nIcon=a\n",
                "field code",
            ),
            (
                "[Desktop Entry]\nType=Application\nName=a\nExec=\"a\nIcon=a\n",
                "unclosed",
            ),
            (
                "[Desktop Entry]\nType=Application\nName=a\nExec=a\nIcon=a\nbad key=1\n",
                "bad key",
            ),
            (
                "[Desktop Entry]\nType=Application\nName=a\nExec=a\nIcon=a\n[Desktop Entry]\n",
                "twice",
            ),
        ] {
            let e = validate(text).unwrap_err();
            assert!(e.contains(why), "{text:?}: {e}");
        }
        validate("# c\n[Desktop Entry]\nType=Application\nName=a\nName[de]=b\nExec=a %%\nIcon=a\n")
            .unwrap();
    }

    #[test]
    fn exec_quoting_follows_the_spec() {
        assert_eq!(
            exec_arg(Path::new("/usr/bin/axross-amp")).unwrap(),
            "/usr/bin/axross-amp"
        );
        assert_eq!(
            exec_arg(Path::new("/opt/my apps/amp")).unwrap(),
            "\"/opt/my apps/amp\""
        );
        // quoting escapes " ` $ \ with a backslash; the string value doubles each backslash
        assert_eq!(exec_arg(Path::new("/a$b/c")).unwrap(), "\"/a\\\\$b/c\"");
        assert_eq!(exec_arg(Path::new("/a\"b")).unwrap(), "\"/a\\\\\"b\"");
        assert_eq!(exec_arg(Path::new("/100%/x")).unwrap(), "/100%%/x");
        assert!(exec_arg(Path::new("/a\nb")).is_err());
        assert_eq!(exec_rest("axross-amp %U"), " %U");
        assert_eq!(exec_rest("\"/a b/c\" --x"), " --x");
        assert_eq!(exec_rest("axross-amp"), "");
    }

    #[test]
    fn the_user_entry_starts_this_program() {
        let text = user_desktop_text(entry(), Path::new("/home/u/.cargo/bin/axross test")).unwrap();
        validate(&text).unwrap();
        assert!(text.starts_with("# Written by axross test --install-desktop-entry"));
        assert!(
            text.contains("\nExec=\"/home/u/.cargo/bin/axross test\" %U\n"),
            "{text}"
        );
        assert!(
            text.contains("\nExec=\"/home/u/.cargo/bin/axross test\" --new\n"),
            "{text}"
        );
        assert!(
            text.contains("\" %U\nTryExec=/home/u/.cargo/bin/axross test\n"),
            "{text}"
        );
        assert_eq!(text.matches("TryExec=").count(), 1);
        assert!(text.contains("StartupWMClass=io.github.c0decave.axross-test\n"));
    }

    #[test]
    fn install_and_remove_round_trip() {
        let (home, env) = home("roundtrip");
        let e = entry();
        let st = e.state(&env);
        assert_eq!(st.supported, FREEDESKTOP);
        if !FREEDESKTOP {
            assert!(!st.offer());
            return;
        }
        assert!(st.offer() && st.can_add() && !st.can_remove(), "{st:?}");
        let r = e.install(&env).unwrap();
        assert_eq!(r.files.len(), 1 + e.pngs.len() + 1);
        let data = env.data_home.clone().unwrap();
        let desktop = data.join("applications/io.github.c0decave.axross-test.desktop");
        let text = std::fs::read_to_string(&desktop).unwrap();
        assert!(text.contains(&format!("Exec={} %U", env.exe.as_ref().unwrap().display())));
        assert!(
            data.join("icons/hicolor/512x512/apps/io.github.c0decave.axross-test.png")
                .is_file()
        );
        assert!(
            data.join("icons/hicolor/scalable/apps/io.github.c0decave.axross-test.svg")
                .is_file()
        );
        let st = e.state(&env);
        assert!(
            st.ours.is_some() && st.current && !st.offer() && !st.can_add() && st.can_remove(),
            "{st:?}"
        );
        // a second install is a no-op rewrite, not a refusal
        e.install(&env).unwrap();
        // a file of someone else's next to ours stays
        let other = data.join("applications/someone-else.desktop");
        std::fs::write(&other, "x").unwrap();
        let r = e.remove(&env).unwrap();
        assert_eq!(r.files.len(), 1 + e.pngs.len() + 1);
        assert!(r.kept.is_empty());
        assert!(!desktop.exists());
        assert!(other.exists());
        assert!(
            !data
                .join("icons/hicolor/16x16/apps/io.github.c0decave.axross-test.png")
                .exists()
        );
        let st = e.state(&env);
        assert!(st.ours.is_none() && st.offer(), "{st:?}");
        assert!(e.remove(&env).is_err());
        drop(home);
    }

    #[test]
    fn remove_keeps_an_edited_file() {
        let (_home, env) = home("edited");
        if !FREEDESKTOP {
            return;
        }
        let e = entry();
        e.install(&env).unwrap();
        let desktop = env
            .data_home
            .as_ref()
            .unwrap()
            .join("applications/io.github.c0decave.axross-test.desktop");
        std::fs::write(&desktop, "[Desktop Entry]\n# mine now\n").unwrap();
        // install will not overwrite it either
        assert!(
            e.install(&env)
                .unwrap_err()
                .contains("not written by this program")
        );
        let r = e.remove(&env).unwrap();
        assert_eq!(r.kept, vec![desktop.clone()]);
        assert!(desktop.exists());
        // with our manifest gone it is someone else's file now
        let st = e.state(&env);
        assert_eq!(st.foreign.as_ref(), Some(&desktop));
        assert!(!st.offer() && !st.can_add());
    }

    #[test]
    fn not_offered_when_a_package_installed_it() {
        let (_home, env) = home("system");
        if !FREEDESKTOP {
            return;
        }
        let e = entry();
        for name in [
            "io.github.c0decave.axross-test.desktop",
            "axross-test.desktop",
        ] {
            let p = env.data_dirs[0].join("applications").join(name);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, DESKTOP).unwrap();
            let st = e.state(&env);
            assert_eq!(st.system.as_ref(), Some(&p));
            assert!(!st.offer() && !st.can_add(), "{st:?}");
            assert!(e.install(&env).unwrap_err().contains("package"));
            std::fs::remove_file(&p).unwrap();
        }
        assert!(e.state(&env).offer());
    }

    #[test]
    fn not_offered_in_a_sandbox_declined_or_switched_off() {
        let (_home, mut env) = home("sandbox");
        if !FREEDESKTOP {
            return;
        }
        let e = entry();
        env.sandbox = Some("Flatpak");
        assert!(!e.state(&env).offer());
        assert!(e.install(&env).unwrap_err().contains("Flatpak"));
        env.sandbox = None;
        env.no_offer = true;
        let st = e.state(&env);
        assert!(!st.offer() && st.can_add());
        env.no_offer = false;
        e.decline(&env).unwrap();
        let st = e.state(&env);
        assert!(st.declined && !st.offer() && st.can_add(), "{st:?}");
    }

    #[test]
    fn another_copy_of_the_program_may_update_the_entry() {
        let (home, mut env) = home("moved");
        if !FREEDESKTOP {
            return;
        }
        let e = entry();
        e.install(&env).unwrap();
        let moved = home.0.join("bin/axross-test-new");
        std::fs::write(&moved, b"").unwrap();
        env.exe = Some(moved.clone());
        let st = e.state(&env);
        assert!(
            st.ours.is_some() && !st.current && st.can_add() && !st.offer(),
            "{st:?}"
        );
        assert!(st.summary().contains("but it starts"));
        e.install(&env).unwrap();
        let st = e.state(&env);
        assert!(st.current && st.ours == Some(moved));
    }

    #[test]
    fn the_cache_tools_are_optional_and_bounded() {
        let (home, mut env) = home("tools");
        if !FREEDESKTOP {
            return;
        }
        let e = entry();
        // a PATH without the tools: no notes, no error
        let r = e.install(&env).unwrap();
        assert!(r.notes.is_empty(), "{:?}", r.notes);
        // a failing tool is a note, the install still succeeds
        let bin = home.0.join("tools");
        std::fs::create_dir_all(&bin).unwrap();
        let tool = bin.join("update-desktop-database");
        std::fs::write(&tool, "#!/bin/sh\nexit 3\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        env.path = vec![bin];
        let r = e.remove(&env).unwrap();
        assert_eq!(r.notes.len(), 1, "{:?}", r.notes);
    }

    #[test]
    fn a_task_runs_off_the_calling_thread_and_wakes() {
        let caller = std::thread::current().id();
        let (tx, rx) = mpsc::channel();
        let mut t = Task::spawn(
            move || std::thread::current().id(),
            move || tx.send(()).unwrap(),
        );
        rx.recv_timeout(Duration::from_secs(10)).unwrap();
        let ran_on = *t.poll().unwrap();
        assert_ne!(ran_on, caller);
        assert!(t.take().is_some() && t.take().is_none());
        // a taken result is not a failure, and failed() never swallows one
        assert!(!t.failed());
        let (tx, rx) = mpsc::channel();
        let mut t = Task::spawn(|| 7, move || tx.send(()).unwrap());
        rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(!t.failed());
        assert_eq!(t.take(), Some(7));
        assert!(!t.failed());
    }

    #[test]
    fn a_task_that_panics_failed() {
        let mut t: Task<u8> = Task::spawn(|| panic!("on purpose"), || {});
        let start = Instant::now();
        while !t.failed() {
            assert!(start.elapsed() < Duration::from_secs(10));
            std::thread::yield_now();
        }
        assert!(t.poll().is_none());
    }

    #[test]
    fn window_icon_is_the_largest_up_to_256() {
        assert_eq!(png_size(entry().window_icon_png()), Some((256, 256)));
    }

    #[test]
    fn icon_lock_check() {
        let (home, _env) = home("lock");
        let dir = home.0.join("icons");
        let files: [(&str, &[u8]); 3] = [
            ("src/t.svg", b"<svg/>"),
            ("src/t-16.svg", b"<svg/>"),
            ("hicolor/16x16/apps/x.y.t.png", fake_png(16)),
        ];
        let mut lock = String::from("# icons_lock 1\n# id x.y.t\n");
        for (rel, b) in files {
            std::fs::create_dir_all(dir.join(rel).parent().unwrap()).unwrap();
            std::fs::write(dir.join(rel), b).unwrap();
            lock.push_str(&format!("{}  {rel}\n", hex(&sha256(b))));
        }
        std::fs::write(dir.join("icons.lock"), &lock).unwrap();
        assert_eq!(check_icon_lock(&dir).unwrap(), 3);
        std::fs::write(dir.join("src/t.svg"), b"<svg>changed</svg>").unwrap();
        assert!(check_icon_lock(&dir).unwrap_err().contains("src/t.svg"));
        std::fs::write(dir.join("src/t.svg"), b"<svg/>").unwrap();
        std::fs::write(dir.join("x.y.t.ico"), b"stray").unwrap();
        assert!(
            check_icon_lock(&dir)
                .unwrap_err()
                .contains("x.y.t.ico: not in")
        );
    }
}
