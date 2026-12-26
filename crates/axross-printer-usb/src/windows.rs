//! Windows: the `usbprint` device interface. Every USB printer that
//! `usbprint.sys` owns appears as an interface of
//! `GUID_DEVINTERFACE_USBPRINT`; its device path opens like a file, and a
//! write to it goes straight to the printer without the spooler.
//! `IOCTL_USBPRINT_GET_1284_ID` returns the IEEE 1284 Device ID.
//!
//! UNVERIFIED on hardware and not compiled in the Linux sandbox (it is part
//! of the Windows CI build): the constants are marked [verify].

use crate::{Backend, DeviceId, UsbPrinter};
use std::os::windows::io::AsRawHandle;
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, SP_DEVICE_INTERFACE_DATA, SP_DEVICE_INTERFACE_DETAIL_DATA_W,
    SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW, SetupDiGetDeviceInterfaceDetailW,
};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::core::GUID;

/// GUID_DEVINTERFACE_USBPRINT {28d78fad-5a12-11d1-ae5b-0000f803a8c2} [verify]
const GUID_USBPRINT: GUID =
    GUID { data1: 0x28d7_8fad, data2: 0x5a12, data3: 0x11d1, data4: [0xae, 0x5b, 0x00, 0x00, 0xf8, 0x03, 0xa8, 0xc2] };
/// CTL_CODE(FILE_DEVICE_UNKNOWN 0x22, 13, METHOD_BUFFERED, FILE_ANY_ACCESS) [verify]
const IOCTL_USBPRINT_GET_1284_ID: u32 = 0x0022_0034;

fn device_paths() -> Vec<String> {
    let mut out = Vec::new();
    // SAFETY: SetupAPI calls with a valid GUID, null enumerator and our own buffers;
    // every handle is destroyed before returning.
    unsafe {
        let set = SetupDiGetClassDevsW(
            &GUID_USBPRINT,
            std::ptr::null(),
            std::ptr::null_mut(),
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        );
        if set as isize == -1 {
            return out;
        }
        for index in 0..64u32 {
            let mut data: SP_DEVICE_INTERFACE_DATA = std::mem::zeroed();
            data.cbSize = std::mem::size_of::<SP_DEVICE_INTERFACE_DATA>() as u32;
            if SetupDiEnumDeviceInterfaces(set, std::ptr::null(), &GUID_USBPRINT, index, &mut data) == 0 {
                break;
            }
            let mut needed = 0u32;
            SetupDiGetDeviceInterfaceDetailW(set, &data, std::ptr::null_mut(), 0, &mut needed, std::ptr::null_mut());
            if needed == 0 || needed > 4096 {
                continue;
            }
            // a u32-aligned buffer for SP_DEVICE_INTERFACE_DETAIL_DATA_W
            let mut buf = vec![0u32; (needed as usize).div_ceil(4) + 1];
            let detail = buf.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W;
            (*detail).cbSize = if cfg!(target_pointer_width = "64") { 8 } else { 6 }; // the documented sizes of the fixed part
            if SetupDiGetDeviceInterfaceDetailW(set, &data, detail, needed, std::ptr::null_mut(), std::ptr::null_mut())
                == 0
            {
                continue;
            }
            let p = std::ptr::addr_of!((*detail).DevicePath) as *const u16;
            let max = (needed as usize - 4) / 2;
            let mut len = 0;
            while len < max && *p.add(len) != 0 {
                len += 1;
            }
            out.push(String::from_utf16_lossy(std::slice::from_raw_parts(p, len)));
        }
        SetupDiDestroyDeviceInfoList(set);
    }
    out
}

fn device_id(path: &str) -> Option<DeviceId> {
    let f = std::fs::OpenOptions::new().read(true).write(true).open(path).ok()?;
    let mut buf = vec![0u8; 1024];
    let mut ret = 0u32;
    // SAFETY: the handle is valid for the call, the buffer is ours and its length is passed.
    let ok = unsafe {
        DeviceIoControl(
            f.as_raw_handle() as _,
            IOCTL_USBPRINT_GET_1284_ID,
            std::ptr::null(),
            0,
            buf.as_mut_ptr() as *mut _,
            buf.len() as u32,
            &mut ret,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 || ret < 3 {
        return None;
    }
    DeviceId::from_control_answer(&buf[..ret as usize])
}

pub fn list() -> Vec<UsbPrinter> {
    device_paths()
        .into_iter()
        .filter_map(|p| {
            let id = device_id(&p).unwrap_or_else(|| DeviceId { mdl: "USB printer".into(), ..Default::default() });
            Some(UsbPrinter::from_id(&id, "", Backend::DevicePath(p)))
        })
        .collect()
}
