//! Printer-class interfaces (class 7, subclass 1, protocol 1 or 2) through
//! `nusb`: Linux without `usblp`, and macOS. UNVERIFIED on hardware.

use crate::{Backend, DeviceId, UsbPrinter};
use axross_printer_core::{Error, Result};
use nusb::MaybeFuture;
use nusb::transfer::{Bulk, ControlIn, ControlType, Out, Recipient};
use std::io::Write;
use std::time::Duration;

const PRINTER_CLASS: u8 = 7;
const PRINTER_SUBCLASS: u8 = 1;

pub fn list() -> Vec<UsbPrinter> {
    let Ok(devs) = nusb::list_devices().wait() else { return Vec::new() };
    let mut out = Vec::new();
    for d in devs.take(512) {
        let Some(i) = d.interfaces().find(|i| {
            i.class() == PRINTER_CLASS && i.subclass() == PRINTER_SUBCLASS && (i.protocol() == 1 || i.protocol() == 2)
        }) else {
            continue;
        };
        // the identity: from the Device ID when the device can be opened,
        // else from the string descriptors
        let (id, from_device) = match device_id(&d, i.interface_number()) {
            Some(id) => (id, true),
            None => {
                let id = DeviceId {
                    mfg: d.manufacturer_string().unwrap_or("").to_string(),
                    mdl: d.product_string().unwrap_or("").to_string(),
                    ..Default::default()
                };
                (id, false)
            }
        };
        let _ = from_device;
        if id.mfg.is_empty() && id.mdl.is_empty() {
            continue;
        }
        // `1-2.3`: the bus and the ports the device hangs off, as in sysfs
        let chain: Vec<String> = d.port_chain().iter().map(|p| p.to_string()).collect();
        let port = if chain.is_empty() { String::new() } else { format!("{}-{}", d.bus_id(), chain.join(".")) };
        out.push(UsbPrinter::from_id_at(
            &id,
            d.serial_number().unwrap_or(""),
            Backend::Nusb {
                vid: d.vendor_id(),
                pid: d.product_id(),
                bus: d.bus_id().to_string(),
                addr: d.device_address(),
                interface: i.interface_number(),
            },
            &port,
        ));
    }
    out
}

/// GET_DEVICE_ID (class request 0): needs the device open, which a printer
/// held by another program refuses; that is "unknown", not an error.
fn device_id(d: &nusb::DeviceInfo, interface: u8) -> Option<DeviceId> {
    let dev = d.open().wait().ok()?;
    let intf = dev.claim_interface(interface).wait().ok()?;
    let ans = intf
        .control_in(
            ControlIn {
                control_type: ControlType::Class,
                recipient: Recipient::Interface,
                request: 0,
                value: 0,
                index: (interface as u16) << 8 | intf.get_alt_setting() as u16,
                length: 1024,
            },
            Duration::from_secs(2),
        )
        .wait()
        .ok()?;
    DeviceId::from_control_answer(&ans)
}

pub fn open_writer(vid: u16, pid: u16, bus: &str, addr: u8, interface: u8) -> Result<Box<dyn Write>> {
    let info = nusb::list_devices()
        .wait()
        .map_err(|e| Error::Unreachable(format!("USB: {e}")))?
        .find(|d| d.vendor_id() == vid && d.product_id() == pid && d.bus_id() == bus && d.device_address() == addr)
        .ok_or_else(|| Error::Unreachable("the USB printer is gone".into()))?;
    let dev = info
        .open()
        .wait()
        .map_err(|e| Error::Unreachable(format!("cannot open the USB printer: {e} (permissions? see docs/USB.md)")))?;
    let intf = dev
        .detach_and_claim_interface(interface)
        .wait()
        .map_err(|e| Error::Unreachable(format!("cannot claim the printer interface: {e}")))?;
    let ep = intf
        .descriptor()
        .and_then(|d| {
            d.endpoints()
                .find(|e| {
                    e.transfer_type() == nusb::descriptors::TransferType::Bulk
                        && e.direction() == nusb::transfer::Direction::Out
                })
                .map(|e| e.address())
        })
        .ok_or_else(|| Error::Unreachable("the printer interface has no bulk OUT endpoint".into()))?;
    let ep = intf.endpoint::<Bulk, Out>(ep).map_err(|e| Error::Unreachable(format!("bulk endpoint: {e}")))?;
    let w = ep.writer(64 * 1024).with_write_timeout(Duration::from_secs(30));
    Ok(Box::new(FinishOnFlush { w: Some(w), _intf: intf, _dev: dev }))
}

/// Ends the transfer with a short packet when flushed (a printer must see
/// the end of the job), and keeps the device open as long as it is written.
struct FinishOnFlush {
    w: Option<nusb::io::EndpointWrite<Bulk>>,
    _intf: nusb::Interface,
    _dev: nusb::Device,
}

impl Write for FinishOnFlush {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.w.as_mut().expect("writer").write(b)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.w.as_mut().expect("writer").flush_end().map_err(|e| std::io::Error::other(e.to_string()))
    }
}
