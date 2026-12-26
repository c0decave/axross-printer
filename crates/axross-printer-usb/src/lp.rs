//! Linux `usblp`: `/dev/usb/lpN` plus identity from sysfs
//! (`/sys/class/usbmisc/lpN/device/ieee1284_id`, and the manufacturer,
//! product and serial files one level up). `root` is `/` (a temporary folder
//! in the tests).

use crate::{Backend, DeviceId, UsbPrinter};
use std::path::Path;

fn read(p: &Path) -> String {
    match std::fs::File::open(p) {
        Ok(f) => {
            use std::io::Read;
            let mut s = String::new();
            let _ = f.take(2048).read_to_string(&mut s);
            s.trim().to_string()
        }
        Err(_) => String::new(),
    }
}

pub fn list(root: &Path) -> Vec<UsbPrinter> {
    let class = root.join("sys/class/usbmisc");
    let Ok(rd) = std::fs::read_dir(&class) else { return Vec::new() };
    let mut names: Vec<String> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("lp") && n[2..].bytes().all(|b| b.is_ascii_digit()))
        .collect();
    names.sort();
    names
        .into_iter()
        .take(64)
        .map(|n| {
            let dev = class.join(&n).join("device");
            let id = DeviceId::parse(&read(&dev.join("ieee1284_id")));
            let up = dev.join("..");
            let mut id = id;
            if id.mfg.is_empty() {
                id.mfg = read(&up.join("manufacturer"));
            }
            if id.mdl.is_empty() {
                id.mdl = read(&up.join("product"));
            }
            let serial = read(&up.join("serial"));
            let node = format!("/dev/usb/{n}");
            // the usb device's directory name in sysfs is its bus-port path
            let port = std::fs::canonicalize(&up)
                .ok()
                .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                .filter(|n| n.as_bytes().first().is_some_and(u8::is_ascii_digit) && n.contains('-'))
                .unwrap_or_default();
            UsbPrinter::from_id_at(&id, &serial, Backend::DevicePath(node), &port)
        })
        .filter(|p| !p.model.is_empty() || !p.make.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axross_printer_core::Language;

    #[test]
    fn reads_a_fake_sysfs() {
        let root = std::env::temp_dir().join(format!("axp-usb-sysfs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dev = root.join("sys/class/usbmisc/lp0/device");
        std::fs::create_dir_all(&dev).unwrap();
        std::fs::write(dev.join("ieee1284_id"), "MFG:HP;MDL:LaserJet P1102;CMD:PCL,PJL;CLS:PRINTER;\n").unwrap();
        std::fs::write(root.join("sys/class/usbmisc/lp0/manufacturer"), "x").unwrap();
        // (device/.. is the usbmisc/lp0 folder here)
        std::fs::write(root.join("sys/class/usbmisc/lp0/serial"), "SER42\n").unwrap();
        std::fs::create_dir_all(root.join("sys/class/usbmisc/other")).unwrap();
        std::fs::create_dir_all(root.join("sys/class/usbmisc/lpx")).unwrap();
        let l = list(&root);
        assert_eq!(l.len(), 1);
        assert_eq!((l[0].make.as_str(), l[0].model.as_str(), l[0].serial.as_str()), ("HP", "LaserJet P1102", "SER42"));
        assert_eq!(l[0].languages, vec![Language::Pcl]);
        assert_eq!(l[0].backend, Backend::DevicePath("/dev/usb/lp0".into()));
        let _ = std::fs::remove_dir_all(&root);
        assert!(list(&root).is_empty());
    }
}
