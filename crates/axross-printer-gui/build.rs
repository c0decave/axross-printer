//! The Windows program gets its icon (Explorer, the Start menu, the task bar before the window is
//! up): the packaging folder's .ico as a `.res` handed to MSVC's linker. Nothing on other systems, or
//! with the GNU toolchain on Windows (whose linker takes no `.res`: the window still sets its icon
//! when it opens).

// (a byte-identical copy of axross-shared, kit.lock: not reformatted)
#[rustfmt::skip]
#[path = "packaging/windows/winres.rs"]
mod res;

fn main() {
    const ICO: &str = "packaging/icons/io.github.c0decave.axross-printer.ico";
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=packaging/windows/winres.rs");
    println!("cargo:rerun-if-changed={ICO}");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if os != "windows" || env != "msvc" {
        return;
    }
    let ico = std::fs::read(ICO).unwrap_or_else(|e| panic!("{ICO}: {e}"));
    let res = res::ico_to_res(&ico).unwrap_or_else(|e| panic!("{ICO}: {e}"));
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("axross-printer-gui.res");
    std::fs::write(&out, res).unwrap_or_else(|e| panic!("{}: {e}", out.display()));
    println!("cargo:rustc-link-arg-bins={}", out.display());
}
