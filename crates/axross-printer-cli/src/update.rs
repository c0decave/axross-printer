//! `axross-printer update [--check]`: the one command that asks GitHub for a new release - never by
//! itself, never in the background. `--check` only says whether a newer one is out. Without it the
//! release is fetched, its signature (the pinned release key over SHA256SUMS), its SHA-256 and a run of
//! the new program (`--self-test`) are checked, and it is put in place of this program, the old one
//! kept as `<name>.previous`. All the checks are the `axross-printer-update` crate's, the same the
//! window's update uses.

use axross_printer_core::{Error, Result};
use axross_printer_update as update;
use axross_printer_update::{Fetch, Install, Product, Version};
use std::path::Path;
use std::sync::atomic::AtomicBool;

/// Where releases come from and how they are checked (tests: a fake GitHub and a key of their own).
pub struct Source<'a> {
    pub web: &'a dyn Fetch,
    pub keys: &'a [[u8; 32]],
    pub cache: &'a Path,
    pub self_test: fn(Product, &Path, Version) -> std::result::Result<(), String>,
    pub current: Version,
}

/// The command, against the real GitHub.
pub fn run(rest: &[String]) -> Result<i32> {
    let check = match rest {
        [] => false,
        [one] if one == "--check" => true,
        _ => return Err(Error::Usage(t!("cli.err.update_usage"))),
    };
    let web = update::Web::default();
    let cache = update::cache_dir();
    let source = Source {
        web: &web,
        keys: update::TRUSTED_KEYS,
        cache: &cache,
        self_test: update::self_test,
        current: Version::current(),
    };
    update_with(&Install::current(Product::Cli), &source, check, &mut std::io::stdout().lock())
}

/// The command against `source`; what it says goes to `out`.
pub fn update_with(
    install: &Install,
    source: &Source<'_>,
    check_only: bool,
    out: &mut dyn std::io::Write,
) -> Result<i32> {
    let mut say = |text: String| writeln!(out, "{text}").map_err(|e| Error::Local(e.to_string()));
    say(t!("cli.update.this", version = source.current.to_string()))?;
    // (a distribution's package, or a build without the updater: the package manager updates it - GitHub is not asked)
    if install.externally_managed() {
        let text = match install.kind {
            update::Kind::Flatpak => t!("cli.update.flatpak", url = update::FLATPAK_PAGE),
            update::Kind::Scoop => t!("cli.update.scoop"),
            _ => t!("cli.update.not_here", why = install.why_not().unwrap_or_default().as_str()),
        };
        say(text)?;
        return Ok(0);
    }
    if !update::usable_key(source.keys) {
        say(t!("cli.update.no_key", url = update::RELEASES_PAGE))?;
        return Ok(1);
    }
    let release = update::latest(source.web).map_err(|e| {
        Error::Local(format!("{} {}", t!("cli.update.failed", reason = e.as_str()), t!("cli.update.as_it_was")))
    })?;
    if release.version <= source.current {
        say(t!("cli.update.latest", version = release.version.to_string()))?;
        return Ok(0);
    }
    say(t!(
        "cli.update.is_out",
        version = release.version.to_string(),
        current = source.current.to_string(),
        page = release.page().as_str()
    ))?;
    if check_only {
        return Ok(0);
    }
    if let Some(why) = install.why_not() {
        say(t!("cli.update.not_here", why = why.as_str()))?;
        return Ok(1);
    }
    if update::refused(&install.target).contains(&release.version) {
        return Err(Error::Local(t!(
            "cli.update.refused",
            version = release.version.to_string(),
            path = update::refused_of(&install.target).display().to_string()
        )));
    }
    say(t!("cli.update.downloading", name = install.product.name(), version = release.version.to_string()))?;
    let failed = |e: String| {
        Error::Local(format!("{} {}", t!("cli.update.failed", reason = e.as_str()), t!("cli.update.as_it_was")))
    };
    let got = update::download(
        &release,
        install,
        source.current,
        source.web,
        source.keys,
        source.cache,
        &mut |_, _| {},
        &AtomicBool::new(false),
    )
    .map_err(failed)?;
    if !got.in_place {
        say(t!(
            "cli.update.saved",
            name = install.product.name(),
            version = got.version.to_string(),
            path = got.path.display().to_string()
        ))?;
        return Ok(1);
    }
    let installed = update::install(&got, source.self_test).map_err(failed)?;
    say(t!(
        "cli.update.in_place",
        name = install.product.name(),
        version = installed.version.to_string(),
        previous = installed.previous.display().to_string()
    ))?;
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axross_printer_update::testing::{FakeGitHub, Scratch, install_of, keypair, public, release};
    use axross_printer_update::{Kind, LATEST_URL};

    const OLD: &[u8] = b"the old axross-printer";

    fn source<'a>(
        web: &'a FakeGitHub,
        keys: &'a [[u8; 32]],
        cache: &'a Path,
        self_test: fn(Product, &Path, Version) -> std::result::Result<(), String>,
    ) -> Source<'a> {
        Source { web, keys, cache, self_test, current: Version(0, 1, 0) }
    }

    fn say(install: &Install, s: &Source<'_>, check: bool) -> (Result<i32>, String) {
        let mut out = Vec::new();
        let r = update_with(install, s, check, &mut out);
        (r, String::from_utf8(out).unwrap())
    }

    #[test]
    fn check_says_what_is_out_and_changes_nothing() {
        axross_printer_core::use_english_for_tests();
        let dir = Scratch::new("cli-update-check");
        let (github, key) = (FakeGitHub::default(), keypair());
        release(&github, &key);
        let keys = [public(&key)];
        let cache = dir.join("cache");
        let install = install_of(Product::Cli, &dir);
        let (r, said) = say(&install, &source(&github, &keys, &cache, |_, _, _| Ok(())), true);
        assert_eq!(r.unwrap(), 0);
        assert!(said.contains("99.0.0 is out") && said.contains("0.1.0"), "{said}");
        assert_eq!(std::fs::read(dir.join("axross-printer")).unwrap(), OLD);
        // only the API's answer was asked, no file
        assert!(github.asked().iter().all(|u| u == LATEST_URL), "{:?}", github.asked());
    }

    #[test]
    fn update_puts_the_new_program_in_place_and_keeps_the_old_one() {
        axross_printer_core::use_english_for_tests();
        let dir = Scratch::new("cli-update-install");
        let (github, key) = (FakeGitHub::default(), keypair());
        release(&github, &key);
        let keys = [public(&key)];
        let cache = dir.join("cache");
        let install = install_of(Product::Cli, &dir);
        let (r, said) = say(&install, &source(&github, &keys, &cache, |_, _, _| Ok(())), false);
        assert_eq!(r.unwrap(), 0, "{said}");
        assert!(said.contains("is in place"), "{said}");
        assert_eq!(std::fs::read(dir.join("axross-printer")).unwrap(), axross_printer_update::testing::PROGRAM);
        assert_eq!(std::fs::read(dir.join("axross-printer.previous")).unwrap(), OLD);
    }

    #[test]
    fn a_bad_signature_a_new_program_that_does_not_start_and_no_key_change_nothing() {
        axross_printer_core::use_english_for_tests();
        // another key signed it
        let dir = Scratch::new("cli-update-badsig");
        let (github, theirs, ours) = (FakeGitHub::default(), keypair(), keypair());
        release(&github, &theirs);
        let keys = [public(&ours)];
        let cache = dir.join("cache");
        let install = install_of(Product::Cli, &dir);
        let (r, _) = say(&install, &source(&github, &keys, &cache, |_, _, _| Ok(())), false);
        assert!(r.unwrap_err().to_string().contains("not signed"));
        assert_eq!(std::fs::read(dir.join("axross-printer")).unwrap(), OLD);
        // the new program does not start here
        let dir = Scratch::new("cli-update-selftest");
        let github = FakeGitHub::default();
        release(&github, &ours);
        let install = install_of(Product::Cli, &dir);
        let cache = dir.join("cache");
        let (r, _) =
            say(&install, &source(&github, &keys, &cache, |_, _, _| Err("it does not start here".into())), false);
        assert!(r.unwrap_err().to_string().contains("was not installed"));
        assert_eq!(std::fs::read(dir.join("axross-printer")).unwrap(), OLD);
        assert!(!dir.join("axross-printer.previous").exists());
        // and a refused version is not tried again
        let (r, _) = say(&install, &source(&github, &keys, &cache, |_, _, _| Ok(())), false);
        assert!(r.is_err(), "a refused version was put in place");
        // no usable key (the placeholder): nothing asked
        let github = FakeGitHub::default();
        let zero = [[0u8; 32]];
        let (r, said) = say(&install, &source(&github, &zero, &cache, |_, _, _| Ok(())), true);
        assert_eq!(r.unwrap(), 1);
        assert!(said.contains("no release-signing key"), "{said}");
        assert!(github.asked().is_empty());
    }

    #[test]
    fn up_to_date_a_packaged_build_and_a_source_build() {
        axross_printer_core::use_english_for_tests();
        let dir = Scratch::new("cli-update-misc");
        let (github, key) = (FakeGitHub::default(), keypair());
        release(&github, &key);
        let keys = [public(&key)];
        let cache = dir.join("cache");
        let mut install = install_of(Product::Cli, &dir);
        let mut s = source(&github, &keys, &cache, |_, _, _| Ok(()));
        s.current = Version(99, 0, 0);
        let (r, said) = say(&install, &s, false);
        assert_eq!(r.unwrap(), 0);
        assert!(said.contains("nothing to update"), "{said}");
        // a build from a source tree is told, and not replaced
        s.current = Version(0, 1, 0);
        install.kind = Kind::Source;
        let (r, said) = say(&install, &s, false);
        assert_eq!(r.unwrap(), 1);
        assert!(said.contains("Not updated here"), "{said}");
        assert_eq!(std::fs::read(dir.join("axross-printer")).unwrap(), OLD);
        // a packaged build never asks GitHub
        install.kind = Kind::Packaged;
        let quiet = FakeGitHub::default();
        let (r, said) = say(&install, &source(&quiet, &keys, &cache, |_, _, _| Ok(())), false);
        assert_eq!(r.unwrap(), 0);
        assert!(said.contains("package manager"), "{said}");
        assert!(quiet.asked().is_empty());
    }

    #[test]
    fn flatpak_and_scoop_are_told_how_to_update() {
        axross_printer_core::use_english_for_tests();
        let dir = Scratch::new("cli-update-managed");
        let (github, key) = (FakeGitHub::default(), keypair());
        let keys = [public(&key)];
        let cache = dir.join("cache");
        for (kind, how) in [(Kind::Flatpak, "flatpak update"), (Kind::Scoop, "scoop update axross-printer")] {
            let mut install = install_of(Product::Cli, &dir);
            install.kind = kind;
            for check_only in [true, false] {
                let (r, said) = say(&install, &source(&github, &keys, &cache, |_, _, _| Ok(())), check_only);
                assert_eq!(r.unwrap(), 0);
                assert!(said.contains(how), "{said}");
            }
        }
        assert!(github.asked().is_empty());
    }
}
