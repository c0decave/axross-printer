//! The printer store: `printers.toml` (saved printers with their profiles)
//! and `known_printers.toml` (TLS pins, like `known_hosts`). Plain files in
//! the user's config folder; no keyring, no secrets in here.

use crate::error::{Error, Result};
use crate::lang::Language;
use crate::uri::PrinterUri;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// A saved printer. For raw 9100, LPD and USB printers the profile is what
/// tells the tool the language: it never guesses (docs/DESIGN.md 4.3).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct SavedPrinter {
    pub name: String,
    pub uri: String,
    /// The language to send to a raw/LPD/USB printer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<Language>,
    /// Resolution in dpi for raster output on raw printers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dpi: Option<u32>,
    #[serde(default = "yes")]
    pub color: bool,
    #[serde(default)]
    pub duplex: bool,
    /// Default paper (`a4`, `letter`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paper: Option<String>,
    /// Per-printer opt-in to plain `ipp://` (docs/DESIGN.md 5.1).
    #[serde(default)]
    pub allow_plain_ipp: bool,
    /// Wrap raw jobs in PJL (`@PJL ENTER LANGUAGE=`), for PJL-capable printers.
    #[serde(default)]
    pub pjl: bool,
    /// Ask the printer for status through SNMP (community `public`).
    #[serde(default = "yes")]
    pub snmp: bool,
    /// Send files to this printer as they are (`Some(true)`: whenever it takes
    /// the format), always convert (`Some(false)`), or follow the general
    /// setting (`None`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub as_is: Option<bool>,
    /// "Do not probe": no traffic at all to look for other protocols of this
    /// printer (docs/DESIGN.md 2.7).
    #[serde(default)]
    pub no_probe: bool,
    /// "Never for this printer": stop suggesting (and looking for) a better
    /// protocol.
    #[serde(default)]
    pub upgrade_never: bool,
    /// The profile this printer had before the last switch to a better
    /// protocol (one level deep); `upgrade --revert` and "Switch back" restore it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback: Option<Box<SavedPrinter>>,
}

fn yes() -> bool {
    true
}

impl SavedPrinter {
    pub fn parsed_uri(&self) -> Result<PrinterUri> {
        PrinterUri::parse(&self.uri)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Config {
    #[serde(default, rename = "printer")]
    pub printers: Vec<SavedPrinter>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
struct PinFile {
    #[serde(default, rename = "pin")]
    pins: Vec<Pin>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
struct Pin {
    /// `host:port`
    host: String,
    /// SHA-256 of the DER leaf certificate, lowercase hex.
    sha256: String,
}

/// General settings (`settings.toml`), read by the CLI and the GUI alike.
/// The CLI's flags override them for one run.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// Warn about printer-control commands and PostScript that runs code the
    /// scanner cannot check, in documents that are sent as they are. On by
    /// default; off means the scanner does not even run.
    #[serde(default = "yes")]
    pub scan_warnings: bool,
    /// Opt-in strict mode: refuse files with printer-control commands, and
    /// ask before sending code that cannot be checked (the old default).
    #[serde(default)]
    pub strict_scan: bool,
    /// Send a file as it is, without rendering it here, whenever the printer
    /// takes its format (off by default; a printer can override it).
    #[serde(default)]
    pub as_is: bool,
    /// Switch a printer to IPPS by itself when the same printer offers it
    /// (off by default; a certificate seen for the first time is still
    /// confirmed by the user).
    #[serde(default)]
    pub auto_upgrade_ipps: bool,
    /// How many files of a "send all at once" batch are sent at the same time
    /// (1 to [`Settings::MAX_PARALLEL`]; each one holds its file in memory).
    #[serde(default = "three")]
    pub parallel_jobs: u8,
    /// The language of the texts: `de`, `en`, `pl`, `es`, or none for the system's
    /// (`--lang` and `AXROSS_LANG` win over it).
    #[serde(default)]
    pub language: Option<String>,
    /// How new releases are looked for: `off` (the default: nothing is asked of GitHub), `notify`
    /// (one request a day, a word when one is out) or `install` (fetched, checked and put in place
    /// by itself, never a restart). Another word counts as `off`.
    #[serde(default = "off")]
    pub update_mode: String,
}

fn off() -> String {
    "off".into()
}

fn three() -> u8 {
    3
}

impl Settings {
    pub const MAX_PARALLEL: u8 = 8;

    /// The cap on parallel jobs, kept in range whatever the file says.
    pub fn parallel_cap(&self) -> usize {
        self.parallel_jobs.clamp(1, Self::MAX_PARALLEL) as usize
    }
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            scan_warnings: true,
            strict_scan: false,
            as_is: false,
            auto_upgrade_ipps: false,
            parallel_jobs: 3,
            language: None,
            update_mode: off(),
        }
    }
}

/// One endpoint another protocol of a printer was found on (the cache of the
/// capability probe, `alternatives.toml`). Plain strings: the engine owns
/// their meaning.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct AltEndpoint {
    pub uri: String,
    /// `same`, `different` or `unproven`.
    pub verdict: String,
    /// What proved it (`uuid`, `serial`, `mac`, `dns-sd uuid`, ...).
    #[serde(default)]
    pub proof: String,
    /// IPPS: the certificate is not pinned, the user has to confirm it.
    #[serde(default)]
    pub needs_trust: bool,
    /// What the endpoint offers (`status`, `supplies`, `formats:5`, `duplex`, ...).
    #[serde(default)]
    pub features: Vec<String>,
    #[serde(default)]
    pub note: String,
}

/// What the last probe of one printer found.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct AltEntry {
    pub name: String,
    /// The printer's address when it was checked (a change re-checks).
    pub uri: String,
    /// Unix seconds.
    pub checked: u64,
    /// The last connection to the printer failed (re-check at the next success).
    #[serde(default)]
    pub failed: bool,
    /// "Not now": do not suggest `snooze_uri` until `snooze_until` (unix seconds).
    #[serde(default)]
    pub snooze_uri: String,
    #[serde(default)]
    pub snooze_until: u64,
    #[serde(default)]
    pub uuid: String,
    #[serde(default)]
    pub serial: String,
    #[serde(default)]
    pub mac: String,
    #[serde(default, rename = "endpoint")]
    pub endpoints: Vec<AltEndpoint>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
struct AltFile {
    #[serde(default, rename = "printer")]
    printers: Vec<AltEntry>,
}

pub fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// What the GUI's file browser remembers (`ui.toml`): bookmarks, the folders
/// last visited, the filter and the sort. Paths only, never file contents.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct UiSettings {
    #[serde(default)]
    pub bookmarks: Vec<String>,
    #[serde(default)]
    pub recent: Vec<String>,
    #[serde(default)]
    pub last_dir: Option<String>,
    /// Show only what can be printed (the toggle shows everything).
    #[serde(default = "yes")]
    pub printable_only: bool,
    #[serde(default)]
    pub show_hidden: bool,
    /// `name`, `size`, `type` or `modified`.
    #[serde(default = "default_sort")]
    pub sort: String,
    #[serde(default)]
    pub sort_desc: bool,
    /// Send a batch to an IPP printer all at once instead of one by one.
    #[serde(default)]
    pub send_all_at_once: bool,
}

fn default_sort() -> String {
    "name".into()
}

impl Default for UiSettings {
    fn default() -> UiSettings {
        UiSettings {
            bookmarks: Vec::new(),
            recent: Vec::new(),
            last_dir: None,
            printable_only: true,
            show_hidden: false,
            sort: default_sort(),
            sort_desc: false,
            send_all_at_once: false,
        }
    }
}

impl UiSettings {
    pub const MAX_BOOKMARKS: usize = 64;
    pub const MAX_RECENT: usize = 15;

    /// Cut to the limits (a hand-edited file may hold anything).
    fn tidy(mut self) -> UiSettings {
        let ok = |p: &String| !p.is_empty() && p.len() <= 4096 && !p.contains('\0');
        self.bookmarks.retain(ok);
        self.bookmarks.truncate(Self::MAX_BOOKMARKS);
        self.recent.retain(ok);
        self.recent.truncate(Self::MAX_RECENT);
        self.last_dir = self.last_dir.filter(ok);
        if !matches!(self.sort.as_str(), "name" | "size" | "type" | "modified") {
            self.sort = default_sort();
        }
        self
    }
}

/// A print job that was not finished when the program ended (a signal, the Dock's Quit, "quit
/// anyway"): its name and printer only, never a path or content. Kept in `interrupted.toml` until
/// the next start has said so.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InterruptedJob {
    pub name: String,
    pub printer: String,
    /// It had been handed to the sender: some or all of it may be on paper. A note that does not
    /// say counts as started (never claim "not printed" without knowing).
    #[serde(default = "yes")]
    pub started: bool,
}

#[derive(Default, Serialize, Deserialize)]
struct InterruptedFile {
    #[serde(default, rename = "job")]
    jobs: Vec<InterruptedJob>,
}

impl InterruptedJob {
    /// At most this many are kept, with names cut to this many characters.
    pub const MAX_JOBS: usize = 500;
    const MAX_NAME: usize = 200;

    fn tidy(self) -> InterruptedJob {
        InterruptedJob {
            name: crate::text::sanitize(&self.name, Self::MAX_NAME),
            printer: crate::text::sanitize(&self.printer, Self::MAX_NAME),
            started: self.started,
        }
    }
}

/// The settings as they were saved the last time: what stays in force if `settings.toml` is damaged.
const LAST_GOOD: &str = "settings.last-good.toml";

/// The settings a program runs with, and what to tell the user if the file was damaged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingsLoad {
    pub settings: Settings,
    pub warning: Option<String>,
}

pub struct Store {
    dir: PathBuf,
}

const MAX_FILE: u64 = 1 << 20;

impl Store {
    pub fn at(dir: &Path) -> Store {
        Store { dir: dir.to_path_buf() }
    }

    pub fn user() -> Result<Store> {
        Ok(Store { dir: config_dir()? })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Run a read-modify-write of the store's files while holding an advisory
    /// lock on `<dir>/.lock` (the GUI and the CLI may write at the same time:
    /// without it one of two updates is lost). The lock belongs to the open
    /// file, so a process that dies releases it. Waits up to 10 s.
    fn locked<T>(&self, f: impl FnOnce() -> Result<T>) -> Result<T> {
        std::fs::create_dir_all(&self.dir).map_err(|e| Error::Local(format!("{}: {e}", self.dir.display())))?;
        let path = self.dir.join(".lock");
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|e| Error::Local(format!("{}: {e}", path.display())))?;
        let start = std::time::Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => break,
                Err(std::fs::TryLockError::WouldBlock) if start.elapsed() < std::time::Duration::from_secs(10) => {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(std::fs::TryLockError::WouldBlock) => {
                    return Err(Error::Local(t!("err.store.busy")));
                }
                Err(std::fs::TryLockError::Error(e)) => {
                    return Err(Error::Local(format!("{}: {e}", path.display())));
                }
            }
        }
        let r = f();
        let _ = file.unlock();
        r
    }

    fn read(&self, file: &str) -> Result<String> {
        let p = self.dir.join(file);
        match std::fs::metadata(&p) {
            Ok(m) if m.len() > MAX_FILE => Err(Error::Local(t!("err.store.too_large", path = p.display().to_string()))),
            Ok(_) => std::fs::read_to_string(&p).map_err(|e| Error::Local(format!("{}: {e}", p.display()))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
            Err(e) => Err(Error::Local(format!("{}: {e}", p.display()))),
        }
    }

    fn write(&self, file: &str, text: &str) -> Result<()> {
        std::fs::create_dir_all(&self.dir).map_err(|e| Error::Local(format!("{}: {e}", self.dir.display())))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&self.dir, std::fs::Permissions::from_mode(0o700));
        }
        // a temporary file of its own name (process, time, counter), made new
        // (never followed through a link), private (0600), written to disk
        // before the rename replaces the old file
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let nanos =
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
        let tmp = self.dir.join(format!(
            ".{file}.tmp{}-{nanos}-{}",
            std::process::id(),
            N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let res = (|| -> std::io::Result<()> {
            use std::io::Write;
            let mut o = std::fs::OpenOptions::new();
            o.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                o.mode(0o600);
            }
            let mut f = o.open(&tmp)?;
            f.write_all(text.as_bytes())?;
            f.sync_all()?;
            drop(f);
            std::fs::rename(&tmp, self.dir.join(file))
        })();
        if let Err(e) = res {
            let _ = std::fs::remove_file(&tmp);
            return Err(Error::Local(format!("{file}: {e}")));
        }
        Ok(())
    }

    pub fn load(&self) -> Result<Config> {
        let t = self.read("printers.toml")?;
        toml::from_str(&t).map_err(|e| Error::Local(format!("printers.toml: {e}")))
    }

    pub fn save(&self, c: &Config) -> Result<()> {
        let t = toml::to_string(c).map_err(|e| Error::Local(format!("printers.toml: {e}")))?;
        self.write("printers.toml", &t)
    }

    pub fn find(&self, name: &str) -> Result<Option<SavedPrinter>> {
        Ok(self.load()?.printers.into_iter().find(|p| p.name == name))
    }

    /// Add or replace (by name).
    pub fn upsert(&self, p: SavedPrinter) -> Result<()> {
        valid_name(&p.name)?;
        PrinterUri::parse(&p.uri)?;
        self.locked(|| {
            let mut c = self.load()?;
            match c.printers.iter_mut().find(|x| x.name == p.name) {
                Some(x) => *x = p,
                None => c.printers.push(p),
            }
            self.save(&c)
        })
    }

    pub fn remove(&self, name: &str) -> Result<bool> {
        self.locked(|| {
            let mut c = self.load()?;
            let n = c.printers.len();
            c.printers.retain(|p| p.name != name);
            let removed = c.printers.len() != n;
            if removed {
                self.save(&c)?;
                // (the probe cache of a printer that is gone goes with it)
                let mut a = self.alt_file().unwrap_or_default();
                let m = a.printers.len();
                a.printers.retain(|e| e.name != name);
                if a.printers.len() != m {
                    let _ = self.write_alt(&a);
                }
            }
            Ok(removed)
        })
    }

    fn alt_file(&self) -> Result<AltFile> {
        let t = self.read("alternatives.toml")?;
        toml::from_str(&t).map_err(|e| Error::Local(format!("alternatives.toml: {e}")))
    }

    fn write_alt(&self, a: &AltFile) -> Result<()> {
        let t = toml::to_string(a).map_err(|e| Error::Local(format!("alternatives.toml: {e}")))?;
        self.write("alternatives.toml", &t)
    }

    /// What the last probe of `name` found (a damaged cache is no cache).
    pub fn load_alt(&self, name: &str) -> Option<AltEntry> {
        self.alt_file().ok()?.printers.into_iter().find(|e| e.name == name)
    }

    /// Read, change and write the cache entry of a printer under the lock.
    /// `f` gets the entry (a new empty one for a printer not seen yet).
    pub fn update_alt(&self, name: &str, f: impl FnOnce(&mut AltEntry)) -> Result<()> {
        self.locked(|| {
            let mut a = self.alt_file().unwrap_or_default();
            let i = match a.printers.iter().position(|e| e.name == name) {
                Some(i) => i,
                None => {
                    a.printers.push(AltEntry { name: name.to_string(), ..Default::default() });
                    a.printers.len() - 1
                }
            };
            f(&mut a.printers[i]);
            a.printers[i].endpoints.truncate(16);
            a.printers.truncate(256);
            self.write_alt(&a)
        })
    }

    /// Note jobs that were not finished (added to those already noted; the file's own cap holds).
    pub fn add_interrupted(&self, jobs: &[InterruptedJob]) -> Result<()> {
        if jobs.is_empty() {
            return Ok(());
        }
        self.locked(|| {
            let mut f = self
                .read("interrupted.toml")
                .ok()
                .and_then(|t| toml::from_str::<InterruptedFile>(&t).ok())
                .unwrap_or_default();
            f.jobs.extend(jobs.iter().cloned().map(InterruptedJob::tidy));
            let skip = f.jobs.len().saturating_sub(InterruptedJob::MAX_JOBS);
            f.jobs.drain(..skip);
            let t = toml::to_string(&f).map_err(|e| Error::Local(format!("interrupted.toml: {e}")))?;
            self.write("interrupted.toml", &t)
        })
    }

    /// The jobs the last run did not finish; the note is removed (said once). A damaged file counts
    /// as none and is removed too.
    pub fn take_interrupted(&self) -> Vec<InterruptedJob> {
        self.locked(|| {
            let jobs = self
                .read("interrupted.toml")
                .ok()
                .and_then(|t| toml::from_str::<InterruptedFile>(&t).ok())
                .map(|f| f.jobs.into_iter().map(InterruptedJob::tidy).take(InterruptedJob::MAX_JOBS).collect())
                .unwrap_or_default();
            let _ = std::fs::remove_file(self.dir.join("interrupted.toml"));
            Ok(jobs)
        })
        .unwrap_or_default()
    }

    /// The browser's settings (defaults when there is no file yet).
    pub fn load_ui(&self) -> Result<UiSettings> {
        let t = self.read("ui.toml")?;
        toml::from_str::<UiSettings>(&t).map(UiSettings::tidy).map_err(|e| Error::Local(format!("ui.toml: {e}")))
    }

    /// Read, change and write the browser's settings under the store's lock
    /// (written to a temporary file and renamed, like every store file).
    pub fn update_ui(&self, f: impl FnOnce(&mut UiSettings)) -> Result<()> {
        self.locked(|| {
            // a damaged file is replaced rather than blocking every save
            let mut u = self.load_ui().unwrap_or_default();
            f(&mut u);
            let u = u.tidy();
            let t = toml::to_string(&u).map_err(|e| Error::Local(format!("ui.toml: {e}")))?;
            self.write("ui.toml", &t)
        })
    }

    /// The general settings (defaults when there is no file yet).
    pub fn load_settings(&self) -> Result<Settings> {
        let t = self.read("settings.toml")?;
        toml::from_str(&t).map_err(|e| Error::Local(format!("settings.toml: {e}")))
    }

    /// The general settings for a program that must go on: a damaged or mistyped file
    /// never relaxes anything silently. The last settings that were saved
    /// (`settings.last-good.toml`) stay in force; without them the defaults are used, and
    /// strict scanning stays ON when the damaged file so much as mentions it. The damaged
    /// file is copied to `settings.toml.damaged-TIME-N` first (it is never lost), and the
    /// caller gets a warning to show, loudly.
    pub fn load_settings_safe(&self) -> SettingsLoad {
        match self.load_settings() {
            Ok(s) => {
                // the first good file becomes the "last known" one
                if !self.dir.join(LAST_GOOD).exists()
                    && let Ok(t) = toml::to_string(&s)
                {
                    let _ = self.write(LAST_GOOD, &t);
                }
                SettingsLoad { settings: s, warning: None }
            }
            Err(e) => {
                let raw = self.read("settings.toml").unwrap_or_default();
                let kept = self.keep_damaged("settings.toml", &raw);
                let last = self
                    .read(LAST_GOOD)
                    .ok()
                    .filter(|t| !t.trim().is_empty())
                    .and_then(|t| toml::from_str::<Settings>(&t).ok());
                let mut how =
                    if last.is_some() { t!("settings.damaged.last") } else { t!("settings.damaged.defaults") };
                let mut s = last.unwrap_or_default();
                if !s.strict_scan && raw.to_ascii_lowercase().contains("strict") {
                    s.strict_scan = true;
                    how.push_str(&format!("; {}", t!("settings.damaged.strict")));
                }
                let kept = kept.map(|k| format!("; {}", t!("settings.damaged.kept", name = k))).unwrap_or_default();
                SettingsLoad {
                    settings: s,
                    warning: Some(format!("{}{kept}", t!("settings.damaged", error = e.to_string(), how = how))),
                }
            }
        }
    }

    /// Copy a damaged file next to itself (`NAME.damaged-SECONDS-N`) unless the same bytes are
    /// kept already; at most 5 copies are made. Returns the file name that holds it.
    fn keep_damaged(&self, file: &str, raw: &str) -> Option<String> {
        if raw.is_empty() {
            return None;
        }
        let prefix = format!("{file}.damaged-");
        let mut n = 0;
        if let Ok(rd) = std::fs::read_dir(&self.dir) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if name.starts_with(&prefix) {
                    n += 1;
                    if std::fs::read_to_string(e.path()).is_ok_and(|t| t == raw) {
                        return Some(name);
                    }
                }
            }
        }
        if n >= 5 {
            return None;
        }
        let name = format!("{prefix}{}-{n}", now_secs());
        self.write(&name, raw).ok().map(|()| name)
    }

    /// Read, change and write the general settings under the store's lock. A damaged file
    /// is not replaced by plain defaults: the change starts from what
    /// [`Store::load_settings_safe`] keeps in force, and the old file is kept.
    pub fn update_settings(&self, f: impl FnOnce(&mut Settings)) -> Result<()> {
        self.locked(|| {
            let mut s = self.load_settings_safe().settings;
            f(&mut s);
            let t = toml::to_string(&s).map_err(|e| Error::Local(format!("settings.toml: {e}")))?;
            self.write("settings.toml", &t)?;
            let _ = self.write(LAST_GOOD, &t);
            Ok(())
        })
    }

    fn pins(&self) -> Result<PinFile> {
        let t = self.read("known_printers.toml")?;
        toml::from_str(&t).map_err(|e| Error::Local(format!("known_printers.toml: {e}")))
    }

    /// The pinned certificate hash of `host:port`. Host names are not
    /// case-sensitive: `Printer.local:631` and `printer.local:631` are one pin.
    pub fn pin(&self, hostport: &str) -> Result<Option<String>> {
        let key = hostport.to_ascii_lowercase();
        Ok(self.pins()?.pins.into_iter().find(|p| p.host.to_ascii_lowercase() == key).map(|p| p.sha256))
    }

    /// Pin (or, for "replace pin", re-pin) a certificate.
    pub fn set_pin(&self, hostport: &str, sha256: &str) -> Result<()> {
        if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Error::Local(t!("err.store.pin")));
        }
        self.locked(|| {
            let mut f = self.pins()?;
            let sha = sha256.to_ascii_lowercase();
            let key = hostport.to_ascii_lowercase();
            match f.pins.iter_mut().find(|p| p.host.to_ascii_lowercase() == key) {
                Some(p) => p.sha256 = sha,
                None => f.pins.push(Pin { host: key, sha256: sha }),
            }
            let t = toml::to_string(&f).map_err(|e| Error::Local(format!("known_printers.toml: {e}")))?;
            self.write("known_printers.toml", &t)
        })
    }

    pub fn remove_pin(&self, hostport: &str) -> Result<()> {
        self.locked(|| {
            let mut f = self.pins()?;
            let key = hostport.to_ascii_lowercase();
            f.pins.retain(|p| p.host.to_ascii_lowercase() != key);
            let t = toml::to_string(&f).map_err(|e| Error::Local(format!("known_printers.toml: {e}")))?;
            self.write("known_printers.toml", &t)
        })
    }
}

pub fn valid_name(n: &str) -> Result<()> {
    if n.is_empty() || n.len() > 64 || !n.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ' ')) {
        return Err(Error::Usage(t!("err.store.name", v = n)));
    }
    Ok(())
}

pub fn config_dir() -> Result<PathBuf> {
    let env = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    #[cfg(target_os = "windows")]
    let base = env("APPDATA");
    #[cfg(target_os = "macos")]
    let base = env("HOME").map(|h| h.join("Library/Application Support"));
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let base = env("XDG_CONFIG_HOME").or_else(|| env("HOME").map(|h| h.join(".config")));
    base.map(|b| b.join("axross-printer")).ok_or_else(|| Error::Local(t!("err.store.no_home")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupted_jobs_are_kept_until_they_are_taken_once() {
        let dir = tmp("interrupted");
        let s = Store::at(&dir);
        assert!(s.take_interrupted().is_empty());
        let job = |n: &str| InterruptedJob { name: n.into(), printer: "office".into(), started: false };
        s.add_interrupted(&[job("a.pdf"), job("b\u{202e}.pdf")]).unwrap();
        s.add_interrupted(&[job("c.pdf")]).unwrap();
        let got = s.take_interrupted();
        assert_eq!(got.iter().map(|j| j.name.as_str()).collect::<Vec<_>>(), ["a.pdf", "b.pdf", "c.pdf"]);
        assert!(s.take_interrupted().is_empty(), "said once");
        // a damaged file is no jobs, and is gone
        std::fs::write(dir.join("interrupted.toml"), "job = [[[").unwrap();
        assert!(s.take_interrupted().is_empty());
        assert!(!dir.join("interrupted.toml").exists());
        // the cap
        let many: Vec<_> = (0..InterruptedJob::MAX_JOBS + 20).map(|i| job(&format!("{i}"))).collect();
        s.add_interrupted(&many).unwrap();
        let got = s.take_interrupted();
        assert_eq!(got.len(), InterruptedJob::MAX_JOBS);
        assert_eq!(got.last().unwrap().name, format!("{}", InterruptedJob::MAX_JOBS + 19));
    }

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("axp-core-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn printers_round_trip() {
        let d = tmp("p");
        let s = Store::at(&d);
        assert!(s.load().unwrap().printers.is_empty());
        let p = SavedPrinter {
            name: "office".into(),
            uri: "socket://10.0.0.5".into(),
            language: Some(Language::Pclxl),
            dpi: Some(600),
            color: false,
            duplex: true,
            ..Default::default()
        };
        s.upsert(p.clone()).unwrap();
        assert_eq!(s.find("office").unwrap().unwrap(), p);
        assert!(s.upsert(SavedPrinter { name: "x".into(), uri: "nonsense".into(), ..Default::default() }).is_err());
        assert!(s.remove("office").unwrap());
        assert!(!s.remove("office").unwrap());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn pins() {
        let d = tmp("pins");
        let s = Store::at(&d);
        assert_eq!(s.pin("h:631").unwrap(), None);
        s.set_pin("h:631", &"AB".repeat(32)).unwrap();
        assert_eq!(s.pin("h:631").unwrap().unwrap(), "ab".repeat(32));
        s.set_pin("h:631", &"cd".repeat(32)).unwrap();
        assert_eq!(s.pin("h:631").unwrap().unwrap(), "cd".repeat(32));
        assert!(s.set_pin("h:631", "short").is_err());
        // the host name is not case-sensitive: one pin, whatever the spelling
        s.set_pin("Printer.Local:631", &"ef".repeat(32)).unwrap();
        assert_eq!(s.pin("printer.local:631").unwrap().unwrap(), "ef".repeat(32));
        s.set_pin("PRINTER.LOCAL:631", &"01".repeat(32)).unwrap();
        assert_eq!(s.pin("Printer.local:631").unwrap().unwrap(), "01".repeat(32));
        // private files, no temporary files left behind
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let m = std::fs::metadata(d.join("known_printers.toml")).unwrap().permissions().mode();
            assert_eq!(m & 0o777, 0o600);
        }
        assert!(std::fs::read_dir(&d).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().contains(".tmp")));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn settings_default_to_warnings_on_and_strict_off() {
        let d = tmp("settings");
        let s = Store::at(&d);
        assert_eq!(
            s.load_settings().unwrap(),
            Settings {
                auto_upgrade_ipps: false,
                scan_warnings: true,
                strict_scan: false,
                as_is: false,
                parallel_jobs: 3,
                language: None,
                update_mode: "off".into()
            }
        );
        s.update_settings(|x| x.strict_scan = true).unwrap();
        assert_eq!(
            s.load_settings().unwrap(),
            Settings {
                auto_upgrade_ipps: false,
                scan_warnings: true,
                strict_scan: true,
                as_is: false,
                parallel_jobs: 3,
                language: None,
                update_mode: "off".into()
            }
        );
        s.update_settings(|x| {
            x.strict_scan = false;
            x.scan_warnings = false;
        })
        .unwrap();
        let t = std::fs::read_to_string(d.join("settings.toml")).unwrap();
        assert!(t.contains("scan_warnings = false") && t.contains("strict_scan = false"), "{t}");
        // a missing key keeps its default
        std::fs::write(d.join("settings.toml"), "strict_scan = true\n").unwrap();
        assert_eq!(
            s.load_settings().unwrap(),
            Settings {
                auto_upgrade_ipps: false,
                scan_warnings: true,
                strict_scan: true,
                as_is: false,
                parallel_jobs: 3,
                language: None,
                update_mode: "off".into()
            }
        );
        std::fs::write(d.join("settings.toml"), "= broken").unwrap();
        assert!(s.load_settings().is_err());
        s.update_settings(|x| x.strict_scan = true).unwrap();
        assert!(s.load_settings().unwrap().strict_scan, "a damaged file is replaced, not a blocker");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_damaged_settings_file_fails_closed_and_is_kept() {
        crate::use_english_for_tests();
        let d = tmp("settings-damaged");
        let s = Store::at(&d);
        let strict = |s: &Store| s.load_settings_safe();
        // strict on, then the file is damaged in every way a typo can: nothing relaxes
        s.update_settings(|x| x.strict_scan = true).unwrap();
        for bad in [
            "strict_scan = true\n= broken",
            "strict-scan = true\n",
            "strict_scan = \"yes\"\n",
            "strict_scan = true\nunknown_key = 1\n",
        ] {
            std::fs::write(d.join("settings.toml"), bad).unwrap();
            let l = strict(&s);
            assert!(l.settings.strict_scan, "{bad:?}: strict stays on");
            let w = l.warning.expect("a loud warning");
            assert!(w.contains("settings.toml is damaged") && w.contains("damaged-"), "{w}");
        }
        // the damaged texts are kept, not lost
        let kept: Vec<_> = std::fs::read_dir(&d)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("settings.toml.damaged-"))
            .collect();
        assert_eq!(kept.len(), 4, "{kept:?}");
        // saving something else from a damaged state starts from what stays in force, and keeps the old file
        std::fs::write(d.join("settings.toml"), "strict_scan = tru\n").unwrap();
        s.update_settings(|x| x.as_is = true).unwrap();
        let now = s.load_settings().unwrap();
        assert!(now.strict_scan && now.as_is, "{now:?}");
        assert!(s.load_settings_safe().warning.is_none());
        // no history at all and a damaged file that does not mention strict: the defaults, with the warning
        let d2 = tmp("settings-damaged-2");
        std::fs::create_dir_all(&d2).unwrap();
        let s2 = Store::at(&d2);
        std::fs::write(d2.join("settings.toml"), "scan_warnings = nope\n").unwrap();
        let l = s2.load_settings_safe();
        assert_eq!(l.settings, Settings::default());
        let w = l.warning.unwrap();
        assert!(w.contains("the defaults are used"), "{w}");
        // a file that mentions strict but has no good copy: strict is the safe side
        std::fs::write(d2.join("settings.toml"), "strict_scan = ?\n").unwrap();
        assert!(s2.load_settings_safe().settings.strict_scan);
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::remove_dir_all(&d2);
    }

    #[test]
    fn ui_settings_round_trip_and_limits() {
        let d = tmp("ui");
        let s = Store::at(&d);
        assert_eq!(s.load_ui().unwrap(), UiSettings::default());
        s.update_ui(|u| {
            u.bookmarks = vec!["/a".into(), "/b".into()];
            u.last_dir = Some("/a".into());
            u.sort = "size".into();
            u.sort_desc = true;
            u.printable_only = false;
        })
        .unwrap();
        let u = s.load_ui().unwrap();
        assert_eq!((u.bookmarks.len(), u.sort.as_str(), u.sort_desc, u.printable_only), (2, "size", true, false));
        // a hand-edited file is cut to the limits and a bad sort name falls back
        std::fs::write(
            d.join("ui.toml"),
            format!(
                "sort = \"nonsense\"\nbookmarks = [{}]\n",
                (0..200).map(|i| format!("\"/p{i}\"")).collect::<Vec<_>>().join(",")
            ),
        )
        .unwrap();
        let u = s.load_ui().unwrap();
        assert_eq!((u.bookmarks.len(), u.sort.as_str()), (UiSettings::MAX_BOOKMARKS, "name"));
        // a damaged file does not block saving
        std::fs::write(d.join("ui.toml"), "= not toml").unwrap();
        assert!(s.load_ui().is_err());
        s.update_ui(|u| u.show_hidden = true).unwrap();
        assert!(s.load_ui().unwrap().show_hidden);
        assert!(std::fs::read_dir(&d).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().contains(".tmp")));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn names() {
        assert!(valid_name("Office 2nd-floor").is_ok());
        assert!(valid_name("a/b").is_err());
        assert!(valid_name("").is_err());
    }

    #[test]
    fn concurrent_writers_lose_no_update() {
        // many threads (the lock is per open file, so threads of one process
        // take turns like two processes do) add one printer and one pin each
        let d = tmp("lock");
        let store = std::sync::Arc::new(Store::at(&d));
        let threads: Vec<_> = (0..12)
            .map(|i| {
                let s = store.clone();
                std::thread::spawn(move || {
                    s.upsert(SavedPrinter {
                        name: format!("p{i}"),
                        uri: "socket://10.0.0.5".into(),
                        ..Default::default()
                    })
                    .unwrap();
                    s.set_pin(&format!("host{i}:631"), &format!("{i:064x}")).unwrap();
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(store.load().unwrap().printers.len(), 12);
        for i in 0..12 {
            assert_eq!(store.pin(&format!("HOST{i}:631")).unwrap().unwrap(), format!("{i:064x}"));
        }
        // removing a pin ignores the case, like looking it up
        store.remove_pin("Host3:631").unwrap();
        assert_eq!(store.pin("host3:631").unwrap(), None);
        let _ = std::fs::remove_dir_all(&d);
    }
}
