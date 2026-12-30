//! The updater against a fake GitHub (testing.rs): the API's answer, the
//! release's files and their redirects, all served from memory.

use super::*;
use crate::testing::*;
use std::sync::Mutex;

fn run(
    release: &Release,
    install: &Install,
    github: &FakeGitHub,
    keys: &[[u8; 32]],
    cache: &Path,
) -> Result<Downloaded, String> {
    download(release, install, Version(0, 15, 0), github, keys, cache, &mut |_, _| {}, &AtomicBool::new(false))
}

fn leftovers(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> =
        fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
}

#[test]
fn happy_a_signed_release_replaces_the_program_and_keeps_the_old_one_until_the_new_starts() {
    let dir = Scratch::new("update-happy");
    let github = FakeGitHub::default();
    let key = keypair();
    let release = release(&github, &key);
    assert_eq!(release.version, Version(99, 0, 0));
    assert_eq!(release.notes, "Notes");
    let inst = linux(&dir);
    let mut seen = Vec::new();
    let got = download(
        &release,
        &inst,
        Version(0, 15, 0),
        &github,
        &[public(&key)],
        &dir.join("cache"),
        &mut |done, total| seen.push((done, total)),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(got.in_place);
    assert_eq!(seen.last(), Some(&(PROGRAM.len() as u64, PROGRAM.len() as u64)));
    // the signature is fetched and checked before the program
    let asked = github.asked();
    let first_program = asked.iter().position(|u| u.ends_with(SUFFIX)).unwrap();
    assert!(asked.iter().position(|u| u.ends_with(SIG_NAME)).unwrap() < first_program);
    let done = install(&got, |_, _, _| Ok(())).unwrap();
    assert_eq!(fs::read(&done.path).unwrap(), PROGRAM);
    assert_eq!(fs::read(&done.previous).unwrap(), b"the old axross-printer");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(&done.path).unwrap().permissions().mode() & 0o777, 0o755);
    }
    assert_eq!(leftovers(&dir), ["axross-printer", "axross-printer.previous"]);
    restart_checks_the_file(&done);
    cleanup_previous(&done.path);
    assert_eq!(leftovers(&dir), ["axross-printer"]);
}

fn restart_checks_the_file(done: &Installed) {
    let mut wrong = done.sha256;
    wrong[0] ^= 1;
    assert!(restart(&done.path, &wrong, Duration::ZERO).unwrap_err().to_string().contains("changed"));
}

#[test]
fn sad_a_bad_signature_is_refused_before_the_program_is_fetched() {
    let dir = Scratch::new("update-badsig");
    let github = FakeGitHub::default();
    let key = keypair();
    let release = release(&github, &key);
    let mut sig = key.sign(b"something else").as_ref().to_vec();
    sig[0] ^= 0x55;
    github.set(&blob(SIG_NAME), ok(&sig));
    let err = run(&release, &linux(&dir), &github, &[public(&key)], &dir.join("c")).unwrap_err();
    assert!(err.contains("not signed with axross-printer's release key"), "{err}");
    assert!(!github.asked().iter().any(|u| u.ends_with(SUFFIX)));
    assert_eq!(leftovers(&dir), ["axross-printer"]);
}

#[test]
fn sad_a_signature_by_another_key_is_refused() {
    let dir = Scratch::new("update-wrongkey");
    let github = FakeGitHub::default();
    let theirs = keypair();
    let release = release(&github, &theirs);
    let err = run(&release, &linux(&dir), &github, &[public(&keypair())], &dir.join("c")).unwrap_err();
    assert!(err.contains("not signed"), "{err}");
    // and the key pinned in the program is not a test key
    assert!(verify_signature(b"x", theirs.sign(b"x").as_ref(), TRUSTED_KEYS).is_err());
}

#[test]
fn sad_no_signature_or_one_of_another_size() {
    let dir = Scratch::new("update-nosig");
    let github = FakeGitHub::default();
    let key = keypair();
    let mut release = release(&github, &key);
    github.set(&blob(SIG_NAME), ok(&[0u8; 65]));
    let err = run(&release, &linux(&dir), &github, &[public(&key)], &dir.join("c")).unwrap_err();
    assert!(err.contains("larger") || err.contains("bytes"), "{err}");
    release.assets.retain(|a| a.name != SIG_NAME);
    let err = run(&release, &linux(&dir), &github, &[public(&key)], &dir.join("c")).unwrap_err();
    assert!(err.contains("not signed"), "{err}");
}

#[test]
fn sad_a_downgrade_or_the_same_version_is_not_fetched() {
    let dir = Scratch::new("update-downgrade");
    let github = FakeGitHub::default();
    let key = keypair();
    let release = release(&github, &key);
    let asked = github.asked().len();
    for current in [Version(99, 0, 0), Version(99, 0, 1), Version(100, 0, 0)] {
        let err = download(
            &release,
            &linux(&dir),
            current,
            &github,
            &[public(&key)],
            &dir.join("c"),
            &mut |_, _| {},
            &AtomicBool::new(false),
        )
        .unwrap_err();
        assert!(err.contains("not newer"), "{err}");
    }
    assert_eq!(github.asked().len(), asked);
}

#[test]
fn sad_hostile_names_never_become_files() {
    let api = serde_json::json!({
        "tag_name": TAG,
        "assets": [
            {"name": "../axross-printer", "size": 1, "browser_download_url": url("../axross-printer")},
            {"name": ".hidden", "size": 1, "browser_download_url": url(".hidden")},
            {"name": "a b", "size": 1, "browser_download_url": url("a b")},
            {"name": "ok", "size": 1, "browser_download_url": "https://evil.example/ok"},
            {"name": "ok2", "size": 1, "browser_download_url": format!("{DOWNLOAD_PREFIX}v1.0.0/ok2")},
            {"name": "good", "size": 1, "browser_download_url": url("good")},
        ],
    });
    let release = parse_release(api.to_string().as_bytes()).unwrap();
    let names: Vec<&str> = release.assets.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["good"]);
    let line = format!("{}  ../../.bashrc\n", sha(b"x"));
    assert!(parse_sums(&line).is_err());
    let twice = format!("{0}  a\n{0}  a\n", sha(b"x"));
    assert!(parse_sums(&twice).is_err());
    assert!(parse_sums(&format!("{} *a\n", sha(b"x"))).unwrap().contains_key("a"));
    for tag in ["99.0.0", "v99.0", "v99.0.0-rc1", "v99.0.0\n", "v1234567.0.0"] {
        let api = serde_json::json!({"tag_name": tag, "assets": []});
        assert!(parse_release(api.to_string().as_bytes()).is_err(), "{tag:?}");
    }
    let draft = serde_json::json!({"tag_name": TAG, "draft": true, "assets": []});
    assert!(parse_release(draft.to_string().as_bytes()).is_err());
}

#[test]
fn sad_an_oversized_download_is_cut_off_and_removed() {
    let dir = Scratch::new("update-big");
    let github = FakeGitHub::default();
    let key = keypair();
    let release = release(&github, &key);
    // the body longer than the release says (the length header lying)
    let mut longer = PROGRAM.to_vec();
    longer.extend_from_slice(&[0u8; 100_000]);
    github.set(&blob(BIN), Canned { status: 200, location: None, body: longer, length: None });
    let err = run(&release, &linux(&dir), &github, &[public(&key)], &dir.join("c")).unwrap_err();
    assert!(err.contains("larger"), "{err}");
    assert_eq!(leftovers(&dir), ["axross-printer"]);
    // a release that states a size over the cap is not fetched at all
    let mut huge = release.clone();
    huge.assets.iter_mut().for_each(|a| {
        if a.name.ends_with(SUFFIX) {
            a.size = MAX_ASSET_BYTES + 1;
        }
    });
    let err = run(&huge, &linux(&dir), &github, &[public(&key)], &dir.join("c")).unwrap_err();
    assert!(err.contains("at most"), "{err}");
    // and the API's answer is bounded too
    github.set(
        LATEST_URL,
        Canned { status: 200, location: None, body: vec![b' '; MAX_API_BYTES as usize + 10], length: None },
    );
    assert!(latest(&github).unwrap_err().contains("larger"));
}

#[test]
fn sad_a_file_whose_sha256_is_not_the_signed_one() {
    let dir = Scratch::new("update-sha");
    let github = FakeGitHub::default();
    let key = keypair();
    let release = release(&github, &key);
    let mut evil = PROGRAM.to_vec();
    evil[0] ^= 1;
    github.set(&blob(BIN), ok(&evil));
    let err = run(&release, &linux(&dir), &github, &[public(&key)], &dir.join("c")).unwrap_err();
    assert!(err.contains("SHA-256"), "{err}");
    assert_eq!(leftovers(&dir), ["axross-printer"]);
    // GitHub's digest disagreeing with the signed sums
    let mut other = release.clone();
    other.assets.iter_mut().for_each(|a| a.digest = Some([7; 32]));
    github.set(&blob(BIN), ok(PROGRAM));
    let err = run(&other, &linux(&dir), &github, &[public(&key)], &dir.join("c")).unwrap_err();
    assert!(err.contains("digest"), "{err}");
}

#[test]
fn sad_a_redirect_to_another_host_or_over_http_is_not_followed() {
    let github = FakeGitHub::default();
    for to in [
        "https://evil.example/axross-printer",
        "http://release-assets.githubusercontent.com/x",
        "https://user@github.com/x",
        "https://github.com:8443/x",
        "/relative",
    ] {
        github.set(LATEST_URL, redirect(to));
        let err = latest(&github).unwrap_err();
        assert!(!err.is_empty());
        assert!(!github.asked().iter().any(|u| u.contains("evil") || u.starts_with("http:")));
    }
    // a chain that never ends
    github.set(LATEST_URL, redirect("https://github.com/a"));
    github.set("https://github.com/a", redirect("https://github.com/b"));
    github.set("https://github.com/b", redirect("https://github.com/a"));
    assert!(latest(&github).unwrap_err().contains("redirects"));
    // GitHub's rate limit in words
    github.set(LATEST_URL, Canned { status: 403, location: None, body: vec![], length: Some(0) });
    assert!(latest(&github).unwrap_err().contains("too many checks"));
}

#[test]
fn edge_allowed_urls() {
    assert_eq!(allowed_url("https://api.github.com/repos").unwrap(), "api.github.com");
    assert_eq!(allowed_url("https://GitHub.com:443/x").unwrap(), "github.com");
    for bad in [
        "https://github.com.evil.example/",
        "https://evilgithub.com/",
        "ftp://github.com/",
        "https://github.com@evil.example/",
    ] {
        assert!(allowed_url(bad).is_err(), "{bad}");
    }
}

#[test]
fn edge_a_folder_that_cannot_be_written_keeps_the_program_and_says_where_the_file_is() {
    let dir = Scratch::new("update-readonly");
    let github = FakeGitHub::default();
    let key = keypair();
    let release = release(&github, &key);
    // (its folder does not exist: nothing can be written beside it)
    let install = detect(Product::Cli, "linux", "x86_64", &dir.join("gone/axross-printer"), None, None);
    let got = run(&release, &install, &github, &[public(&key)], &dir.join("cache")).unwrap();
    assert!(!got.in_place);
    assert_eq!(got.path, dir.join("cache").join(BIN));
    assert_eq!(fs::read(&got.path).unwrap(), PROGRAM);
    assert!(install_err(&got).contains(&got.path.display().to_string()));
}

fn install_err(got: &Downloaded) -> String {
    install(got, |_, _, _| Ok(())).unwrap_err()
}

#[test]
fn edge_how_the_program_runs_picks_the_file() {
    let v = Version(1, 2, 3);
    let name = |i: &Install| asset_name(i, v);
    let bin = detect(Product::Cli, "linux", "x86_64", Path::new("/opt/amp/axross-printer"), None, None);
    assert_eq!(name(&bin).as_deref(), Some("axross-printer-1.2.3-linux-x86_64"));
    let image = detect(
        Product::Gui,
        "linux",
        "x86_64",
        Path::new("/tmp/.mount_axrossX/usr/bin/axross-printer-gui"),
        Some("/opt/u/Apps/axross-printer-1.0.0-x86_64.AppImage".into()),
        Some("/tmp/.mount_axrossX".into()),
    );
    assert_eq!(image.kind, Kind::AppImage);
    assert_eq!(image.target, Path::new("/opt/u/Apps/axross-printer-1.0.0-x86_64.AppImage"));
    assert_eq!(name(&image).as_deref(), Some("axross-printer-gui-1.2.3-x86_64.AppImage"));
    // APPDIR=/ set by hand is no runtime mount: the binary
    let root = detect(
        Product::Gui,
        "linux",
        "x86_64",
        Path::new("/opt/amp/axross-printer-gui"),
        Some("/opt/u/x.AppImage".into()),
        Some("/".into()),
    );
    assert_eq!(root.kind, Kind::Binary);
    // the unpacked copy of APPIMAGE_EXTRACT_AND_RUN
    let unpacked = detect(
        Product::Gui,
        "linux",
        "x86_64",
        Path::new("/tmp/appimage_extracted_ab/usr/bin/axross-printer-gui"),
        Some("/opt/u/x.AppImage".into()),
        Some("/tmp/appimage_extracted_ab".into()),
    );
    assert_eq!(unpacked.kind, Kind::AppImage);
    // APPIMAGE set by hand, the program not inside APPDIR: the binary
    let hand = detect(
        Product::Cli,
        "linux",
        "x86_64",
        Path::new("/opt/amp/axross-printer"),
        Some("/opt/u/x.AppImage".into()),
        Some("/tmp/.mount_x".into()),
    );
    assert_eq!(hand.kind, Kind::Binary);
    let app = detect(
        Product::Cli,
        "macos",
        "aarch64",
        Path::new("/Applications/axross-printer.app/Contents/MacOS/axross-printer"),
        None,
        None,
    );
    assert_eq!(app.kind, Kind::MacApp);
    assert_eq!(name(&app).as_deref(), Some("axross-printer-1.2.3-macos-universal"));
    let win = detect(Product::Cli, "windows", "x86_64", Path::new(r"C:\Tools\axross-printer.exe"), None, None);
    assert_eq!(name(&win).as_deref(), Some("axross-printer-1.2.3-windows-x64.exe"));
    let cargo = detect(Product::Cli, "linux", "x86_64", Path::new("/opt/u/.cargo/bin/axross-printer"), None, None);
    assert_eq!(cargo.kind, Kind::Cargo);
    assert!(cargo.why_not().unwrap().contains("cargo install"));
    let tree = detect(Product::Cli, "linux", "x86_64", Path::new("/src/amp/target/release/axross-printer"), None, None);
    assert_eq!(tree.kind, Kind::Source);
    let arm = detect(Product::Cli, "linux", "aarch64", Path::new("/opt/amp/axross-printer"), None, None);
    assert_eq!(arm.kind, Kind::Unsupported);
    assert_eq!(name(&arm), None);
}

#[test]
fn edge_versions() {
    assert_eq!(Version::parse("v0.15.0"), Some(Version(0, 15, 0)));
    assert!(Version(0, 15, 10) > Version(0, 15, 9));
    for bad in ["", "1.2", "1.2.3.4", "1.2.x", "01.2.3a", "1.2.-3", "1234567.0.0"] {
        assert_eq!(Version::parse(bad), None, "{bad}");
    }
    assert_eq!(Version::current().to_string(), env!("CARGO_PKG_VERSION"));
}

#[test]
fn edge_the_start_check_is_off_unless_asked_for() {
    assert!(!start_check_allowed(false, None));
    assert!(start_check_allowed(true, None));
    assert!(!start_check_allowed(true, Some("1")));
    assert!(!start_check_allowed(true, Some(" Yes ")));
    assert!(start_check_allowed(true, Some("0")));
}

#[test]
fn edge_cleanup_takes_a_file_only() {
    let dir = Scratch::new("update-cleanup");
    let target = dir.join("axross-printer");
    fs::create_dir(previous_of(&target)).unwrap();
    cleanup_previous(&target);
    assert!(previous_of(&target).is_dir());
}

/// A new program that does not start here (its self-test fails) is not
/// put in place: the old one stays as it was (it was never
/// run before it replaced the old one).
#[test]
fn sad_a_new_program_that_does_not_start_here_is_not_put_in_place() {
    let dir = Scratch::new("update-selftest");
    let github = FakeGitHub::default();
    let key = keypair();
    let release = release(&github, &key);
    let inst = linux(&dir);
    let got = run(&release, &inst, &github, &[public(&key)], &dir.join("cache")).unwrap();
    let asked = Mutex::new(Vec::new());
    let err = install(&got, |_, path, version| {
        asked.lock().unwrap().push((path.to_path_buf(), version));
        Err("it does not start here (exit status: 127: version `GLIBC_2.99' not found)".into())
    })
    .unwrap_err();
    assert!(err.contains("not installed") && err.contains("GLIBC_2.99"), "{err}");
    // it was asked of the file downloaded, for the release's version
    assert_eq!(*asked.lock().unwrap(), [(got.path.clone(), Version(99, 0, 0))]);
    assert_eq!(fs::read(&inst.target).unwrap(), b"the old axross-printer");
    // (nothing left but the note of the version refused here: never put
    // in place by itself again)
    assert_eq!(leftovers(&dir), ["axross-printer", "axross-printer.refused"]);
    assert_eq!(refused(&inst.target), [Version(99, 0, 0)]);
}

/// The self-test runs the program and wants its answer.
#[cfg(unix)]
#[test]
fn the_self_test_runs_the_new_program() {
    use std::os::unix::fs::PermissionsExt;
    let dir = Scratch::new("update-selftest-run");
    let script = |name: &str, body: &str| {
        let path = dir.join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    };
    let v = Version(99, 0, 0);
    let good = script("good", &format!("[ \"$1\" = --self-test ] && echo '{}'", self_test_answer(Product::Cli, v)));
    assert_eq!(self_test(Product::Cli, &good, v), Ok(()));
    // another version, a failure, a program that is no program
    assert!(self_test(Product::Cli, &good, Version(98, 0, 0)).is_err());
    let failing = script("failing", "echo 'error while loading shared libraries: libfoo.so' >&2; exit 127");
    let err = self_test(Product::Cli, &failing, v).unwrap_err();
    assert!(err.contains("libfoo.so"), "{err}");
    let junk = dir.join("junk");
    fs::write(&junk, PROGRAM).unwrap();
    fs::set_permissions(&junk, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(self_test(Product::Cli, &junk, v).is_err());
}

/// A new program that ends at its start (Restart now): said, and the old
/// one put back in its place; one that starts is left running.
#[cfg(unix)]
#[test]
fn a_new_program_that_ends_at_its_start_is_rolled_back() {
    let dir = Scratch::new("update-rollback");
    let target = script(&dir, "axross-printer", "exit 3");
    let previous = previous_of(&target);
    fs::write(&previous, b"the old axross-printer").unwrap();
    let installed = Installed {
        path: target.clone(),
        previous: previous.clone(),
        sha256: sha256_of(&target).unwrap(),
        version: Version(99, 0, 0),
    };
    let wait = std::time::Duration::from_secs(5);
    let err = restart(&target, &installed.sha256, wait).unwrap_err();
    assert!(err.to_string().contains("ended"), "{err}");
    roll_back(&installed).unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"the old axross-printer");
    assert!(!previous.exists());
    // one that still runs after the wait has started
    let slow = script(&dir, "slow", "sleep 3");
    let short = std::time::Duration::from_millis(500);
    assert_eq!(restart(&slow, &sha256_of(&slow).unwrap(), short), Ok(()));
}

/// Restart now starts the new program with the argument that tells it so.
#[test]
fn the_new_program_is_started_to_take_over_the_name() {
    assert_eq!(RESTART_ARGS, ["--after-update"]);
}

/// A build in a cargo folder of any name is no release file (not only a
/// folder named "target").
#[test]
fn edge_a_build_in_a_custom_target_dir_is_a_source_build() {
    let dir = Scratch::new("update-custom-target");
    let profile = dir.join("my-build/debug");
    fs::create_dir_all(&profile).unwrap();
    fs::write(profile.join(".cargo-lock"), b"").unwrap();
    let exe = profile.join("axross-printer");
    fs::write(&exe, b"x").unwrap();
    assert_eq!(detect(Product::Cli, "linux", "x86_64", &exe, None, None).kind, Kind::Source);
    // the tests' binaries, deeper (build/<crate>/<hash>/out)
    let top = dir.join("shared-target");
    let deep = top.join("debug/build/axross-printer/0123456789abcdef/out");
    fs::create_dir_all(&deep).unwrap();
    fs::write(top.join("debug/.cargo-lock"), b"").unwrap();
    let test = deep.join("update_window-0123456789abcdef");
    fs::write(&test, b"x").unwrap();
    assert_eq!(detect(Product::Cli, "linux", "x86_64", &test, None, None).kind, Kind::Source);
    // a release file copied elsewhere: one
    let plain = dir.join("opt/axross-printer");
    fs::create_dir_all(plain.parent().unwrap()).unwrap();
    fs::write(&plain, b"x").unwrap();
    assert_eq!(detect(Product::Cli, "linux", "x86_64", &plain, None, None).kind, Kind::Binary);
}

/// A download that ended with its program (a closed window, a crash)
/// leaves nothing for good: an hour old, it is removed at the next start.
#[test]
fn edge_a_download_left_behind_is_removed() {
    let dir = Scratch::new("update-leftover");
    let old = dir.join(".axross-printer-update-123-abcdef");
    let fresh = dir.join(".axross-printer-update-456-012345");
    let other = dir.join("axross-printer");
    for p in [&old, &fresh, &other] {
        fs::write(p, b"x").unwrap();
    }
    let hours_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(7200);
    File::options().write(true).open(&old).unwrap().set_modified(hours_ago).unwrap();
    File::options().write(true).open(&other).unwrap().set_modified(hours_ago).unwrap();
    cleanup_downloads(&dir);
    assert_eq!(leftovers(&dir), [".axross-printer-update-456-012345", "axross-printer"]);
}

/// The checks in the background: at the start, then every 24 hours; an
/// hour after one that could not be made.
#[test]
fn the_checks_come_at_the_start_and_then_once_a_day() {
    let h = |hours: u64| Some(Duration::from_secs(hours * 3600));
    assert!(check_due(None, false), "at the start");
    assert!(!check_due(h(1), false));
    assert!(!check_due(h(23), false));
    assert!(check_due(h(24), false), "a day later");
    assert!(!check_due(Some(Duration::from_secs(600)), true));
    assert!(check_due(h(1), true), "an hour after one not made");
    // the settings' words
    for m in UpdateMode::ALL {
        assert_eq!(UpdateMode::from_key(m.key()), Some(m));
    }
    assert_eq!(UpdateMode::from_key("sometimes"), None);
}

/// The release key is pinned (RELEASING.md): a usable, strong key - never the all-zero
/// placeholder, a weak key or a test key.
#[test]
fn the_release_key_is_pinned_and_strong() {
    assert!(TRUSTED_KEYS.contains(&UPDATE_PUBLIC_KEY));
    assert_ne!(UPDATE_PUBLIC_KEY, [0; 32], "the placeholder is no release key");
    assert!(usable_key(TRUSTED_KEYS));
    assert!(!weak_key(&UPDATE_PUBLIC_KEY));
}

#[test]
fn an_all_zero_key_verifies_nothing() {
    // (signed by any key at all: never accepted against the zero key -
    // updates stay off, as with the placeholder)
    let key = keypair();
    let sig = key.sign(b"sums");
    assert!(verify_signature(b"sums", sig.as_ref(), &[[0u8; 32]]).is_err());
    assert!(verify_signature(b"sums", sig.as_ref(), &[public(&key)]).is_ok());
}

#[test]
fn a_packaged_program_is_never_updated() {
    let dir = Scratch::new("update-packaged");
    let mut install = linux(&dir);
    assert!(install.can_update());
    install.kind = Kind::Packaged;
    assert!(!install.can_update());
    assert!(install.why_not().unwrap().contains("package manager"));
    assert_eq!(asset_name(&install, Version(99, 0, 0)), None);
}

/// A build without the feature `updater` is packaged; with it, only the
/// marker file makes it so.
#[test]
fn the_updater_feature_decides_unless_the_marker_is_there() {
    if !cfg!(feature = "updater") {
        assert!(packaged());
        assert_eq!(Install::current(Product::Cli).kind, Kind::Packaged);
    } else if !Path::new(DISTRIBUTION_MARKER).exists() {
        assert!(!packaged());
        assert_ne!(Install::current(Product::Cli).kind, Kind::Packaged);
    }
}

/// A program put in place: its first start watched, wherever it comes. The first frame drawn ends the
/// watch; a start of that version that finds the one before never drew its window puts the old program
/// back, to run instead, and that version is never put in place by itself again.
#[test]
fn the_first_start_of_a_program_put_in_place_is_watched() {
    let dir = Scratch::new("update-first-start");
    let target = dir.join("axross-printer");
    let previous = previous_of(&target);
    let installed =
        Installed { path: target.clone(), previous: previous.clone(), sha256: [0; 32], version: Version(99, 0, 0) };
    // it starts, draws its window: nothing more
    fs::write(&target, b"the new axross-printer").unwrap();
    fs::write(&previous, b"the old axross-printer").unwrap();
    mark_first_start(&installed);
    assert_eq!(first_start(&target, Version(99, 0, 0)), FirstStart::Watched);
    first_start_done(&target);
    assert_eq!(first_start(&target, Version(99, 0, 0)), FirstStart::None);
    assert_eq!(fs::read(&target).unwrap(), b"the new axross-printer");
    // it starts and never draws its window: at its next start, the old one
    // is back (and run), that version refused
    mark_first_start(&installed);
    assert_eq!(first_start(&target, Version(99, 0, 0)), FirstStart::Watched);
    assert_eq!(first_start(&target, Version(99, 0, 0)), FirstStart::RolledBack(target.clone()));
    assert_eq!(fs::read(&target).unwrap(), b"the old axross-printer");
    assert!(refused(&target).contains(&Version(99, 0, 0)));
    assert!(!first_start_of(&target).exists());
    // the old program's start: nothing to watch
    assert_eq!(first_start(&target, Version(0, 15, 0)), FirstStart::None);
    // a marker of another version (the program replaced by hand) is let go
    mark_first_start(&installed);
    assert_eq!(first_start(&target, Version(98, 0, 0)), FirstStart::None);
    assert!(!first_start_of(&target).exists());
}

/// What the updaters fetch is what release.toml requires of a release (the signer refuses a release
/// without those files) and what release.yml builds - both ways: no file is fetched that the signer
/// does not demand, none is demanded that no updater fetches.
#[test]
fn the_files_the_updaters_fetch_are_the_files_release_toml_requires() {
    let toml = include_str!("../../../release.toml");
    let required: Vec<String> = toml
        .split("required = [")
        .nth(1)
        .and_then(|rest| rest.split(']').next())
        .unwrap()
        .lines()
        .filter_map(|l| l.trim().trim_end_matches(',').strip_prefix('"').and_then(|l| l.strip_suffix('"')))
        .map(|l| l.replace("{version}", "1.2.3"))
        .collect();
    let v = Version(1, 2, 3);
    let mut fetched = Vec::new();
    for product in [Product::Cli, Product::Gui] {
        for (kind, os) in [
            (Kind::Binary, "linux"),
            (Kind::Binary, "macos"),
            (Kind::Binary, "windows"),
            (Kind::MacApp, "macos"),
            (Kind::AppImage, "linux"),
        ] {
            let install = Install {
                product,
                kind,
                target: PathBuf::from("/x/y"),
                os: if os == "linux" {
                    "linux"
                } else if os == "macos" {
                    "macos"
                } else {
                    "windows"
                },
                arch: "x86_64",
                seen: None,
            };
            if let Some(name) = asset_name(&install, v)
                && !fetched.contains(&name)
            {
                fetched.push(name);
            }
        }
    }
    fetched.sort();
    let mut required = required;
    required.sort();
    assert_eq!(fetched, required);
}

/// A file system that behaves like Windows: a file that runs cannot be replaced by a rename (or
/// removed), but it can be renamed away. Files are names with a content.
struct WinFs {
    files: Mutex<HashMap<PathBuf, String>>,
    running: PathBuf,
    /// the rename that is to fail (by its target's name), for the "second step fails" case
    fail_to: Option<PathBuf>,
    log: Mutex<Vec<String>>,
}

impl WinFs {
    fn new(running: &Path, files: &[(&Path, &str)]) -> WinFs {
        WinFs {
            files: Mutex::new(files.iter().map(|(p, c)| (p.to_path_buf(), c.to_string())).collect()),
            running: running.to_path_buf(),
            fail_to: None,
            log: Mutex::new(Vec::new()),
        }
    }
    fn content(&self, p: &Path) -> Option<String> {
        self.files.lock().unwrap().get(p).cloned()
    }
}

impl RollbackFs for WinFs {
    fn copy(&self, from: &Path, to: &Path) -> std::io::Result<()> {
        let mut files = self.files.lock().unwrap();
        let c = files.get(from).cloned().ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))?;
        files.insert(to.to_path_buf(), c);
        Ok(())
    }
    fn rename(&self, from: &Path, to: &Path) -> std::io::Result<()> {
        use std::io::{Error, ErrorKind};
        self.log.lock().unwrap().push(format!("{} -> {}", from.display(), to.display()));
        let mut files = self.files.lock().unwrap();
        // the running image is a file that is open: it cannot be the target of a replacing rename
        if to == self.running && files.contains_key(to) && files.contains_key(&self.running) {
            return Err(Error::new(ErrorKind::PermissionDenied, "access denied"));
        }
        if self.fail_to.as_deref() == Some(to) {
            return Err(Error::new(ErrorKind::PermissionDenied, "access denied"));
        }
        let c = files.remove(from).ok_or_else(|| Error::from(ErrorKind::NotFound))?;
        files.insert(to.to_path_buf(), c);
        Ok(())
    }
}

#[test]
fn windows_the_first_start_rollback_moves_the_running_program_aside_first() {
    let dir = Path::new("/p");
    let target = dir.join("axross-printer-gui.exe");
    let previous = previous_of(&target);
    let fs = WinFs::new(&target, &[(&target, "new"), (&previous, "old")]);
    // renaming over the running program is what Windows refuses: the old way cannot work
    assert!(fs.rename(&previous, &target).is_err());
    assert!(put_previous_back(&fs, &target, &previous, true));
    assert_eq!(fs.content(&target).as_deref(), Some("old"));
    assert_eq!(fs.content(&previous), None);
    assert_eq!(fs.content(&aside_of(&target)).as_deref(), Some("new"), "the broken program is kept aside");
}

#[test]
fn windows_the_rollback_puts_the_running_program_back_when_the_second_step_fails() {
    let dir = Path::new("/p");
    let target = dir.join("axross-printer-gui.exe");
    let previous = previous_of(&target);
    let mut fs = WinFs::new(&target, &[(&target, "new"), (&previous, "old")]);
    fs.running = PathBuf::from("/nowhere"); // (so that only the injected failure is in play)
    fs.fail_to = Some(target.clone());
    // the first step (target -> aside) is fine; the move onto the target is refused ...
    // ... but the aside program must be moved back too, which is refused as well here: so the
    // rollback reports failure and the program is still on disk under one of its names
    assert!(!put_previous_back(&fs, &target, &previous, true));
    assert_eq!(fs.content(&target).as_deref(), Some("old"), "a copy: a program is at the path");
    let files = fs.files.lock().unwrap();
    assert!(files.values().any(|c| c == "new") && files.values().any(|c| c == "old"), "{files:?}");
    drop(files);
    // and when only the middle step fails, the restore succeeds
    let mut fs = WinFs::new(&target, &[(&target, "new")]);
    fs.running = PathBuf::from("/nowhere");
    assert!(!put_previous_back(&fs, &target, &previous, true), "no .previous: nothing to put back");
    assert_eq!(fs.content(&target).as_deref(), Some("new"), "the program is back in its place");
}

#[test]
fn unix_the_rollback_is_one_plain_rename() {
    let dir = Path::new("/p");
    let target = dir.join("axross-printer-gui");
    let previous = previous_of(&target);
    let mut fs = WinFs::new(&target, &[(&target, "new"), (&previous, "old")]);
    fs.running = PathBuf::from("/nowhere");
    assert!(put_previous_back(&fs, &target, &previous, false));
    assert_eq!(fs.content(&target).as_deref(), Some("old"));
    assert_eq!(fs.log.lock().unwrap().len(), 1, "no aside file on Unix");
}

#[test]
fn the_aside_files_of_a_rollback_are_removed_at_a_later_start() {
    let dir = Scratch::new("update-asides");
    let keep = [
        "axross-printer-gui.exe",
        "axross-printer-gui.exe.previous",
        "other.broken-12",
        // (another program's, a folder of downloads holds it)
        "axross-printer-1.0.0-x86_64.AppImage.broken-5",
        "axross-printer-gui.exe.broken-x",
    ];
    let gone = ["axross-printer-gui.exe.broken-4242", "axross-printer-gui.exe.broken-7"];
    for n in keep.iter().chain(gone.iter()) {
        fs::write(dir.path().join(n), b"x").unwrap();
    }
    cleanup_asides(&dir.join("axross-printer-gui.exe"));
    let left = leftovers(dir.path());
    for n in keep {
        assert!(left.contains(&n.to_string()), "{n} stays: {left:?}");
    }
    for n in gone {
        assert!(!left.contains(&n.to_string()), "{n} goes: {left:?}");
    }
}

#[test]
fn the_real_first_start_rolls_back_on_this_platform() {
    let dir = Scratch::new("update-first-start-real");
    let target = dir.path().join("axross-printer-gui");
    fs::write(&target, b"new").unwrap();
    fs::write(previous_of(&target), b"old").unwrap();
    fs::write(first_start_of(&target), "99.0.0\nstarting\n").unwrap();
    assert_eq!(first_start(&target, Version(99, 0, 0)), FirstStart::RolledBack(target.clone()));
    assert_eq!(fs::read(&target).unwrap(), b"old");
}

#[test]
fn a_download_that_takes_too_long_is_given_up() {
    let github = FakeGitHub::default();
    github.set(LATEST_URL, ok(b"some bytes"));
    let run = |time| fetch_within(time, &github, LATEST_URL, 1000, &mut |_| Ok(()), &AtomicBool::new(false));
    assert!(run(Duration::ZERO).unwrap_err().contains("took too long"));
    assert_eq!(run(MAX_FETCH_TIME), Ok(10));
}

#[cfg(unix)]
fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let p = dir.join(name);
    crate::testing::write_script(&p, body);
    p
}

#[cfg(unix)]
#[test]
fn a_new_program_closed_again_within_the_watch_is_not_a_failed_start() {
    let dir = Scratch::new("update-closed");
    let p = script(&dir, "closed", "exit 0");
    assert_eq!(restart(&p, &sha256_of(&p).unwrap(), Duration::from_secs(5)), Ok(()));
}

/// A new program that vanished before *Restart now* (a virus scanner took it): a failed start, and
/// the old one is put back.
#[test]
fn a_new_program_that_is_gone_at_restart_is_rolled_back() {
    let dir = Scratch::new("update-gone");
    let github = FakeGitHub::default();
    let key = keypair();
    let release = release(&github, &key);
    let inst = linux(&dir);
    let got = run(&release, &inst, &github, &[public(&key)], &dir.join("cache")).unwrap();
    let installed = install(&got, |_, _, _| Ok(())).unwrap();
    fs::remove_file(&inst.target).unwrap();
    assert!(matches!(restart(&inst.target, &installed.sha256, Duration::ZERO), Err(RestartError::Failed(_))));
    roll_back(&installed).unwrap();
    assert_eq!(fs::read(&inst.target).unwrap(), b"the old axross-printer");
}

#[cfg(unix)]
#[test]
fn a_program_another_update_changed_is_neither_started_nor_rolled_back_over() {
    let dir = Scratch::new("update-other");
    let github = FakeGitHub::default();
    let key = keypair();
    let release = release(&github, &key);
    let inst = linux(&dir);
    let got = run(&release, &inst, &github, &[public(&key)], &dir.join("cache")).unwrap();
    let installed = install(&got, |_, _, _| Ok(())).unwrap();
    fs::write(&inst.target, b"v3 by another update").unwrap();
    assert!(matches!(restart(&inst.target, &installed.sha256, Duration::ZERO), Err(RestartError::Changed(_))));
    assert!(roll_back(&installed).unwrap_err().contains("not the program"));
    assert_eq!(fs::read(&inst.target).unwrap(), b"v3 by another update");
    assert!(refused(&inst.target).is_empty());
    assert_eq!(fs::read(&installed.previous).unwrap(), b"the old axross-printer");
    // while another copy puts a program in place, nothing is put back
    fs::write(&inst.target, PROGRAM).unwrap();
    fs::write(beside(&inst.target, ".update-lock"), "").unwrap();
    assert!(roll_back(&installed).unwrap_err().contains("another axross-printer"));
    assert_eq!(fs::read(&inst.target).unwrap(), PROGRAM);
}

/// Flatpak and Scoop keep their installs up to date: told apart from a downloaded program, which is.
#[test]
fn flatpak_and_scoop_installs_are_not_replaced() {
    let id = std::ffi::OsStr::new("io.github.c0decave.axross-printer");
    let flatpak = Path::new("/app/lib/axross-printer/axross-printer-gui");
    assert_eq!(managed("linux", flatpak, Some(id)), Some(Kind::Flatpak));
    assert_eq!(managed("linux", flatpak, None), None);
    // (a download run from a terminal inside another Flatpak)
    assert_eq!(managed("linux", Path::new("/home/u/axross-printer"), Some(id)), None);
    for exe in ["axross-printer.exe", "axross-printer-gui.exe"] {
        let scoop = format!("/c/Users/u/scoop/apps/axross-printer/0.1.1/{exe}");
        assert_eq!(managed("windows", Path::new(&scoop), None), Some(Kind::Scoop));
    }
    for other in ["/c/Users/u/Downloads/axross-printer.exe", "/c/apps/axross-printer/1/axross-printer.exe"] {
        assert_eq!(managed("windows", Path::new(other), None), None, "{other}");
    }
    // (Scoop in a folder of any name: its install.json beside the program)
    let dir = Scratch::new("update-scoop");
    let version = dir.join("apps").join("axross-printer").join("0.1.1");
    fs::create_dir_all(&version).unwrap();
    fs::write(version.join("install.json"), "{}").unwrap();
    assert_eq!(managed("windows", &version.join("axross-printer.exe"), None), Some(Kind::Scoop));
    for kind in [Kind::Flatpak, Kind::Scoop] {
        let mut install = linux(&dir);
        install.kind = kind;
        assert!(install.externally_managed() && !install.can_update());
        assert_eq!(asset_name(&install, Version(99, 0, 0)), None);
    }
}
