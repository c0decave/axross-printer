# USB printers

- **Linux, `usblp` bound** (most printers): the tool writes to `/dev/usb/lpN` and reads the identity from sysfs (`ieee1284_id`). The user needs write access to the node: the `lp` group, or a udev rule with `TAG+="uaccess"` for `SUBSYSTEM=="usbmisc", KERNEL=="lp*"`.
- **Linux, no `usblp`**, and **macOS**: `nusb` claims the printer-class interface (class 7, subclass 1, protocol 1 or 2; on Linux it detaches the kernel driver). It needs access to the USB device node (udev rule with `uaccess` for the vendor/product, or root). macOS: no other process may hold the interface. **Unverified on hardware.**
- **Windows**: the `usbprint` device interface (`GUID_DEVINTERFACE_USBPRINT`) is opened like a file; a write goes straight to the printer. `IOCTL_USBPRINT_GET_1284_ID` gives the Device ID. WinUSB is not used (it is not bound to printers). **Unverified on hardware; not compiled in the Linux sandbox** (the Windows CI job builds it).
- **IPP-USB** (printers that offer HTTP over USB) is not used in 0.1.0: use the printer's network address, or the `ipp-usb` daemon's `localhost` endpoint as a normal IPP printer.
- A USB printer has a profile like a raw printer: the language comes from the Device ID's `CMD:` field or from you (`add NAME --usb --language pclxl`). The tool never guesses.
- USB printers report no status over the bus here: `status` says "connected".
