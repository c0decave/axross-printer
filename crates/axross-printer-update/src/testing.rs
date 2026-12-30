//! A fake GitHub for the tests of the updater (this crate's and its callers'):
//! the API's answer, the release's files and their redirects, all served from
//! memory, signed with a key made for the test. Never part of a program.

use super::*;
use ring::signature::{Ed25519KeyPair, KeyPair};
use std::collections::HashMap;
use std::io::Cursor;
use std::sync::Mutex;

/// A folder of a test's own under the temporary directory, emptied first
/// and removed when the test is done (also when it fails).
#[derive(Debug)]
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new(name: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("axp-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl std::ops::Deref for Scratch {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for Scratch {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The Linux program's file in the release, and its name's end.
pub const BIN: &str = "axross-printer-99.0.0-linux-x86_64";
pub const SUFFIX: &str = "linux-x86_64";
pub const TAG: &str = "v99.0.0";
pub const PROGRAM: &[u8] = b"the new axross-printer\x7fELF...";

/// The signing key of a fake release.
pub type Key = Ed25519KeyPair;

pub fn keypair() -> Ed25519KeyPair {
    let rng = ring::rand::SystemRandom::new();
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
    Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap()
}

pub fn public(key: &Ed25519KeyPair) -> [u8; 32] {
    key.public_key().as_ref().try_into().unwrap()
}

pub fn sha(data: &[u8]) -> String {
    hex(ring::digest::digest(&SHA256, data).as_ref())
}

/// One answer of the fake: status, Location, body, and a Content-Length
/// that may lie.
#[derive(Clone)]
pub struct Canned {
    pub status: u16,
    pub location: Option<String>,
    pub body: Vec<u8>,
    pub length: Option<u64>,
}

pub fn ok(body: &[u8]) -> Canned {
    Canned { status: 200, location: None, body: body.to_vec(), length: Some(body.len() as u64) }
}

pub fn redirect(to: &str) -> Canned {
    Canned { status: 302, location: Some(to.into()), body: Vec::new(), length: Some(0) }
}

#[derive(Default)]
pub struct FakeGitHub {
    pub answers: Mutex<HashMap<String, Canned>>,
    pub asked: Mutex<Vec<String>>,
}

impl Fetch for FakeGitHub {
    fn get(&self, url: &str) -> Result<Reply, String> {
        self.asked.lock().unwrap().push(url.to_string());
        let canned = self.answers.lock().unwrap().get(url).cloned().unwrap_or(Canned {
            status: 404,
            location: None,
            body: Vec::new(),
            length: Some(0),
        });
        Ok(Reply {
            status: canned.status,
            location: canned.location,
            length: canned.length,
            body: Box::new(Cursor::new(canned.body)),
        })
    }
}

impl FakeGitHub {
    pub fn set(&self, url: &str, canned: Canned) {
        self.answers.lock().unwrap().insert(url.into(), canned);
    }

    pub fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}

pub fn url(name: &str) -> String {
    format!("{DOWNLOAD_PREFIX}{TAG}/{name}")
}

pub fn blob(name: &str) -> String {
    format!("https://release-assets.githubusercontent.com/github-production-release-asset/1/{name}")
}

/// A release of 99.0.0 for the Linux binary, signed with *key*; its files
/// redirect to release-assets as github.com's do.
pub fn release(github: &FakeGitHub, key: &Ed25519KeyPair) -> Release {
    release_named(github, key, BIN)
}

/// The same for the program file `name` (the window's, say).
pub fn release_named(github: &FakeGitHub, key: &Ed25519KeyPair, name: &str) -> Release {
    let sums = format!("{}  {name}\n{}  axross-printer-99.0.0-x86_64.AppImage\n", sha(PROGRAM), sha(b"appimage"));
    let sig = key.sign(sums.as_bytes());
    for (file, body) in
        [(name, PROGRAM.to_vec()), (SUMS_NAME, sums.as_bytes().to_vec()), (SIG_NAME, sig.as_ref().to_vec())]
    {
        github.set(&url(file), redirect(&blob(file)));
        github.set(&blob(file), ok(&body));
    }
    let asset = |name: &str, size: usize| {
        serde_json::json!({
            "name": name, "size": size, "browser_download_url": url(name),
        })
    };
    let api = serde_json::json!({
        "tag_name": TAG, "draft": false, "prerelease": false, "body": "Notes\u{202e}",
        "assets": [asset(name, PROGRAM.len()), asset(SUMS_NAME, sums.len()), asset(SIG_NAME, 64)],
    });
    github.set(LATEST_URL, ok(api.to_string().as_bytes()));
    latest(github).unwrap()
}

pub fn linux(dir: &Path) -> Install {
    install_of(Product::Cli, dir)
}

/// The installed program of `product` in `dir`, as a Linux binary.
pub fn install_of(product: Product, dir: &Path) -> Install {
    let target = dir.join(product.name());
    fs::write(&target, b"the old axross-printer").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).unwrap();
    }
    detect(product, "linux", "x86_64", &target, None, None)
}

/// A shell script at `path`, to be run by a test. Written by a process of its own: a file this one
/// held open for writing while another test started a program cannot be run for a moment ("Text
/// file busy").
#[cfg(unix)]
pub fn write_script(path: &Path, body: &str) {
    let done = std::process::Command::new("/bin/sh")
        .args(["-c", r#"printf '#!/bin/sh\n%s\n' "$2" > "$1" && chmod 755 "$1""#, "sh"])
        .arg(path)
        .arg(body)
        .status()
        .unwrap();
    assert!(done.success());
}
