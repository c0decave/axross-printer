//! IEEE 1284 Device IDs: `MFG:HP;MDL:LaserJet;CMD:PCL,POSTSCRIPT;CLS:PRINTER;SN:..;`

use axross_printer_core::Language;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeviceId {
    pub raw: String,
    pub mfg: String,
    pub mdl: String,
    pub cmd: Vec<String>,
    pub cls: String,
    pub sn: String,
}

impl DeviceId {
    /// Lenient: keys in either long (`MANUFACTURER`, `MODEL`, `COMMAND SET`,
    /// `SERIALNUMBER`) or short form. At most 1 KiB is read.
    pub fn parse(s: &str) -> DeviceId {
        let s: String = s.chars().filter(|c| !c.is_control() || *c == '\n').take(1024).collect();
        let mut id = DeviceId { raw: s.trim().to_string(), ..Default::default() };
        for field in s.split(';') {
            let Some((k, v)) = field.split_once(':') else { continue };
            let v = v.trim();
            match k.trim().to_ascii_uppercase().as_str() {
                "MFG" | "MANUFACTURER" => id.mfg = v.to_string(),
                "MDL" | "MODEL" => id.mdl = v.to_string(),
                "CMD" | "COMMAND SET" | "COMMANDSET" => {
                    id.cmd = v.split(',').map(|c| c.trim().to_string()).filter(|c| !c.is_empty()).collect()
                }
                "CLS" | "CLASS" => id.cls = v.to_string(),
                "SN" | "SERN" | "SERIALNUMBER" | "SERIAL" => id.sn = v.to_string(),
                _ => {}
            }
        }
        id
    }

    /// From a GET_DEVICE_ID answer: two big-endian length bytes, then text.
    pub fn from_control_answer(b: &[u8]) -> Option<DeviceId> {
        if b.len() < 3 {
            return None;
        }
        let declared = u16::from_be_bytes([b[0], b[1]]) as usize;
        // some printers send the length little-endian or without counting the two bytes
        let end = if declared >= 2 && declared <= b.len() { declared } else { b.len() };
        let text = String::from_utf8_lossy(&b[2..end]).trim_end_matches('\0').to_string();
        text.contains(':').then(|| DeviceId::parse(&text))
    }

    pub fn languages(&self) -> Vec<Language> {
        let mut v = Vec::new();
        for c in &self.cmd {
            if let Some(l) = Language::from_probe_name(c)
                && !v.contains(&l)
            {
                v.push(l);
            }
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_and_long_forms() {
        let a = DeviceId::parse("MFG:Brother;CMD:PJL,PCL,PCLXL,HBP;MDL:HL-L2350DW series;CLS:PRINTER;");
        assert_eq!((a.mfg.as_str(), a.mdl.as_str(), a.cls.as_str()), ("Brother", "HL-L2350DW series", "PRINTER"));
        assert_eq!(a.languages(), vec![Language::Pcl, Language::Pclxl]);
        let b =
            DeviceId::parse("MANUFACTURER:Hewlett-Packard;MODEL:HP LaserJet 1020;COMMAND SET:ZJS,PJL;SERIALNUMBER:X1;");
        assert_eq!((b.mfg.as_str(), b.sn.as_str()), ("Hewlett-Packard", "X1"));
        assert!(b.languages().is_empty(), "ZJS is not a language we produce");
    }

    #[test]
    fn control_answer() {
        let text = b"MFG:A;MDL:B;CMD:PDF;";
        let mut b = ((text.len() + 2) as u16).to_be_bytes().to_vec();
        b.extend_from_slice(text);
        let id = DeviceId::from_control_answer(&b).unwrap();
        assert_eq!(id.languages(), vec![Language::Pdf]);
        assert!(DeviceId::from_control_answer(&[0, 2]).is_none());
        assert!(DeviceId::from_control_answer(b"\0\x05xx").is_none());
        // length too big / zero: falls back to everything
        let mut c = vec![0xff, 0xff];
        c.extend_from_slice(text);
        assert!(DeviceId::from_control_answer(&c).is_some());
    }

    #[test]
    fn hostile_ids_are_capped() {
        let id = DeviceId::parse(&format!("MFG:{};", "x".repeat(100000)));
        assert!(id.raw.len() <= 1024);
        let _ = DeviceId::parse("::;;;:::MFG");
    }
}
