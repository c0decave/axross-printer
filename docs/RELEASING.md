# Releasing axross-printer

Back to the [README](../README.md) (the full one: [README-full.md](README-full.md)).

A release is built by CI and signed by the maintainer: the signing key never goes to CI, into a
repository or into a package. The programs' update (`crates/axross-printer-update`; the command line's
`axross-printer update`, the window's Settings › Check for updates…) takes no release without a valid
signature of its `SHA256SUMS` by the key pinned in the program (`UPDATE_PUBLIC_KEY`, in
`TRUSTED_KEYS`).

## The key (once, before the first release)

`UPDATE_PUBLIC_KEY` in `crates/axross-printer-update/src/lib.rs` is **still the all-zero placeholder**.
A weak key (all-zero, of small order, non-canonical) verifies nothing: until a real key is pinned, the
programs ask GitHub for nothing and only point to the releases page, `scripts/sign_release.py` refuses
to sign, and `release.yml` stops at its first job ("the release key is still the all-zero placeholder").

1. On the maintainer's machine (Python 3.11+ with `cryptography`), outside every checkout, in a folder
   of mode 0700:

   ```sh
   python3 -I scripts/sign_release.py keygen --key PATH/axross-printer-signing.pem --encrypt
   python3 -I scripts/sign_release.py pubkey --key PATH/axross-printer-signing.pem
   ```

   `keygen` refuses a path inside a git work tree and a folder others may read; it writes the private
   key (PEM, PKCS#8, mode 0600) and prints the public half as base64 and as Rust bytes. Back the private
   key up offline: without it no release can be signed for the copies installed.
2. Paste the Rust bytes into `UPDATE_PUBLIC_KEY` (`TRUSTED_KEYS` already lists it) and the base64 into
   `release.toml` (`[keys] field_keys`). Commit both with the first release.
3. Rotating later: pin the new key beside the old one in `TRUSTED_KEYS`, release with the old one; from
   the release after that, sign with the new key; drop the old one once the releases still pinning only
   it are no longer in use.

A test (`tests/weak_keys.rs` of the update crate) checks that no weak key and no release-spec test key is
pinned and that every vector of axross-shared's release-spec is classed as the spec says; the signer
refuses pins holding a weak key or a test key too.

## Steps

1. Before the tag, on `main`:
   - the version in `Cargo.toml` (`[workspace.package]`) and `Cargo.lock`; in `CHANGELOG.md` the heading
     `## Unreleased (X.Y.Z)` becomes `## X.Y.Z - DATE` (the release's notes are that section; the
     release job stops without it);
   - a `<release>` entry at the top of
     `crates/axross-printer-gui/packaging/io.github.c0decave.axross-printer.metainfo.xml`;
   - the READMEs say what the release has;
   - `cargo fmt --all --check`; `cargo clippy --workspace --all-targets --locked -- -D warnings` (also
     `--target x86_64-pc-windows-gnu` and `--target aarch64-apple-darwin`); `cargo test --workspace`;
   - `python3 -I scripts/kit/kit_sync.py check`, `scripts/kit/check_catalogs.py --strict`,
     `scripts/kit/no_telemetry.py Cargo.lock security/telemetry-denylist.txt`;
   - the supply-chain gate (`security/supply-chain-cargo.toml`: every crate of `Cargo.lock` reviewed in
     `security/cargo_baseline/`) and a full dependency audit: the lock's diff against the last tag, every
     new transitive package looked at;
   - `THIRD_PARTY_LICENSES.md` made again if the lock changed:
     `python3 -I scripts/kit/third_party_licenses.py --root crates/axross-printer-gui --licenses-dir scripts/licenses --config scripts/third_party_licenses.json --target x86_64-unknown-linux-gnu --output THIRD_PARTY_LICENSES.md`;
   - CI green on `main`.
2. Tag `vX.Y.Z` on that commit and push the tag: `.github/workflows/release.yml` checks that the tag,
   `Cargo.toml` and the CHANGELOG name one version and that the release key is no placeholder, runs the
   tests and the gate again (ci.yml), builds Linux (both programs in AlmaLinux 9 - glibc 2.34 as the
   floor, checked - and an AppImage of the window), macOS (universal binaries and a DMG with the .app)
   and Windows (x64; the window's PE subsystem is GUI, the command line's console), writes `SHA256SUMS`
   (checked against release.toml's asset names), the provenance attestation, and makes a **draft**
   release. Protect `v*` tags with a GitHub ruleset (no update, no deletion).
3. On the maintainer's machine (Python 3.11+ with `cryptography`, the GitHub CLI 2.49+ logged in):

   ```sh
   python3 -I scripts/sign_release.py release vX.Y.Z --key PATH/axross-printer-signing.pem
   ```

   It downloads the draft's `SHA256SUMS`, checks every file of the draft against it, checks the build
   provenance of every file, refuses a key that is not pinned, signs, checks the signature and uploads
   `SHA256SUMS.sig`.
4. Look at the draft (the files, the notes), then publish it: the same command with `--publish`, or
   `gh release edit vX.Y.Z --draft=false --latest`.
5. crates.io: the owner decides (the workspace's crates are published in dependency order: core, diag,
   desktop, update, ipp, raw, discover, usb, raster, render, engine, then cli and gui; crates uploads need
   the host's approval).

A release published without `SHA256SUMS.sig` is never offered by the update; signing later (step 3 on the
published release) is enough. Distribution packages build with
`--no-default-features --features system-certs`: no update check at all, the package manager updates the
program, and the system's certificate store is used.

## What the files are

| File | What |
|---|---|
| `axross-printer-X-linux-x86_64`, `axross-printer-gui-X-linux-x86_64` | the program alone (what the updates fetch) |
| `axross-printer-gui-X-x86_64.AppImage` | the window as an AppImage (updates replace the AppImage file itself) |
| `axross-printer-X-linux-x86_64.tar.gz` | both programs, the licences, the desktop entry, the icon, the AppStream data |
| `axross-printer-X-macos-universal` (+ `-gui-`), `….tar.gz`, `….dmg` | arm64 and x86_64 in one file; the DMG holds axross-printer.app |
| `axross-printer-X-windows-x64.exe` (+ `-gui-`), `….zip` | x64 |
| `SHA256SUMS`, `SHA256SUMS.sig` | every file's SHA-256, and the raw 64-byte Ed25519 signature of its exact bytes |
