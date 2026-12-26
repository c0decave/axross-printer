//! The tool's desktop identity (one id for the .desktop file, the icon, the
//! Wayland app_id and the X11 WM_CLASS), all of it compiled in.

use axross_printer_desktop::Entry;

pub static DESKTOP: Entry = Entry {
    id: "io.github.c0decave.axross-printer",
    desktop: include_str!("../packaging/io.github.c0decave.axross-printer.desktop"),
    pngs: &[
        (16, include_bytes!("../packaging/icons/hicolor/16x16/apps/io.github.c0decave.axross-printer.png")),
        (24, include_bytes!("../packaging/icons/hicolor/24x24/apps/io.github.c0decave.axross-printer.png")),
        (32, include_bytes!("../packaging/icons/hicolor/32x32/apps/io.github.c0decave.axross-printer.png")),
        (48, include_bytes!("../packaging/icons/hicolor/48x48/apps/io.github.c0decave.axross-printer.png")),
        (64, include_bytes!("../packaging/icons/hicolor/64x64/apps/io.github.c0decave.axross-printer.png")),
        (128, include_bytes!("../packaging/icons/hicolor/128x128/apps/io.github.c0decave.axross-printer.png")),
        (256, include_bytes!("../packaging/icons/hicolor/256x256/apps/io.github.c0decave.axross-printer.png")),
        (512, include_bytes!("../packaging/icons/hicolor/512x512/apps/io.github.c0decave.axross-printer.png")),
    ],
    svg: include_bytes!("../packaging/icons/hicolor/scalable/apps/io.github.c0decave.axross-printer.svg"),
    legacy_ids: &[],
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_packaged_files_agree_with_the_id() {
        axross_printer_desktop::check_packaged(&DESKTOP).unwrap();
        let n = axross_printer_desktop::check_icon_lock(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("packaging/icons").as_path(),
        )
        .unwrap();
        assert!(n > 10, "{n} files in icons.lock");
    }

    #[test]
    fn the_window_icon_decodes() {
        let png = DESKTOP.window_icon_png();
        assert!(eframe::icon_data::from_png_bytes(png).is_ok());
    }
}
