# Packaging axross-printer

For distributions that build from source. Our own releases are built by `.github/workflows/release.yml`
([docs/RELEASING.md](docs/RELEASING.md)).

## Licence

Apache-2.0 ([LICENSE](LICENSE), [NOTICE](NOTICE)). The fonts built into the programs:
[LICENSE-FONTS.txt](LICENSE-FONTS.txt). The crates linked in: [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md).

## Build

```sh
cargo build --release --locked -p axross-printer-cli -p axross-printer-gui \
    --no-default-features --features system-certs
# target/release/axross-printer, target/release/axross-printer-gui
```

- Rust 1.95 or later, a C compiler (the TLS library's crypto is C and assembly).
- Two programs: the command line and the window. Neither needs CUPS or another print system.
- Features: `updater` (default) and `webpki-roots` (default). Without `updater` the programs never ask GitHub and
  say the package manager updates them; `system-certs` uses the system's certificate store. Alternatively keep the
  defaults and install the empty file `/etc/axross-printer/no-update-check`. A Flatpak (a program below `/app` with
  `FLATPAK_ID`) and a Scoop install are recognised by themselves and never replaced.
- The window loads its run-time libraries by name: libxkbcommon, libwayland-client or
  libX11/libxcb/libXcursor/libXi, and OpenGL (libGL or libEGL).
- USB printers need access to `/dev/usb/lp*` or the USB device (on most systems the group `lp`).

## Files to install

| File | Goes to |
|---|---|
| (the built programs) | `/usr/bin/` |
| `crates/axross-printer-gui/packaging/io.github.c0decave.axross-printer.desktop` | `/usr/share/applications/` |
| `crates/axross-printer-gui/packaging/io.github.c0decave.axross-printer.metainfo.xml` | `/usr/share/metainfo/` |
| `crates/axross-printer-gui/packaging/icons/hicolor/` | `/usr/share/icons/hicolor/` |
| `packaging/linux/axross-printer.1`, `packaging/linux/axross-printer-gui.1` | `/usr/share/man/man1/` |

The desktop entry offers the window for PDF, JPEG, PNG and text files; they are shown for printing and nothing is
printed without a click.

## Check

`axross-printer --self-test` and `axross-printer-gui --self-test` print the program's name, its version and `ok`.
