//! axross-printer: print directly to network and USB printers.
#![forbid(unsafe_code)]

mod args;
mod cmd;
mod out;

use axross_printer_core::Error;

pub const HELP: &str = "\
axross-printer: print directly to the printer (IPP, raw 9100, LPD, USB), no print system needed

USAGE
  axross-printer discover [--timeout S] [--subnet CIDR] [--usb] [--json]
  axross-printer add NAME ADDRESS [--language L] [--queue Q] [--dpi N] [--paper P] [--mono] [--duplex]
                    [--pjl|--no-pjl] [--allow-plain-ipp] [--no-snmp] [--no-check]
  axross-printer add NAME --usb [N]       save a USB printer (N: its number in `discover --usb`)
        (add ... --as-is | --render: this printer gets files as they are whenever it takes the format | never)
  axross-printer remove NAME
  axross-printer printers [--json]
  axross-printer info    -P PRINTER [--json]
  axross-printer status  -P PRINTER [--json]
  axross-printer print FILE... -P PRINTER [options]
  axross-printer jobs    -P PRINTER [--all] [--json]
  axross-printer cancel  -P PRINTER JOBID
  axross-printer identify -P PRINTER
  axross-printer trust   -P PRINTER [--remove]
  axross-printer history [--clear]
  axross-printer gui [--foreground]

UPGRADE  After a successful connection the tool looks, within a few seconds and at most once a day, whether the SAME
  printer (proven by UUID, serial number or MAC, never by the address alone) also speaks a better protocol, and says so
  in an `info:` line on stderr. It never switches by itself unless settings.toml has auto_upgrade_ipps = true.
  upgrade -P NAME          check now and switch to the suggestion (the old address is kept as a fallback)
  upgrade ... --check      only say what was found      --to ipps|ipp|raw   choose the protocol
  upgrade ... --revert     back to the earlier address  --never   no more suggestions, no more probing
  upgrade ... --no-probe   send no traffic at all to look for other protocols (--probe allows it again)
  --no-upgrade-check       skip the check in this run   (add ... --no-probe saves the printer that way)
  Plain ipp:// is only mentioned (\"available, unencrypted\") unless the printer was saved with --allow-plain-ipp.

PRINTER is a saved name or an address: ipps://host/ipp/print  socket://host[:9100]  lpd://host/queue  usb://Make/Model

PRINT OPTIONS
  -n, --copies N     --duplex long|short|off     --media a4|letter|iso_a4_210x297mm
  --color | --gray | --mono     --quality draft|normal|high     --pages 1-3,7
  --orientation portrait|landscape     --scale fit|fill|none     --dpi N
  --format auto|pdf|pwg|urf|pclm|pclxl|pcl|ps|jpeg|text     --title TEXT     --hide-name
  --as-is, --raw-file   send the file's bytes exactly as they are: nothing rendered, converted or wrapped. The format
                    is announced as sniffed (IPP: application/pdf, .../postscript, image/jpeg, ... or application/octet-stream;
                    a format the printer does not list is warned about and sent anyway). Options that need
                    rendering (scaling, dpi, orientation, page ranges on raw printers) are ignored with a warning;
                    IPP job attributes (copies, sides, media, colour, page ranges the printer applies) still go along.
  --pjl-wrap        with --as-is to raw 9100, LPD or USB: add only the PJL envelope (UEL, JOB, EOJ) and carry
                    copies, duplex and paper in it. Without it the bytes only, even if the printer's profile says pjl
  --render          never send as it is in this run (overrides the setting and the printer's own choice)
  --continue-on-error   with several files (the default): a file that fails does not stop the others
  --stop-on-error       with several files: stop after the first one that fails (the rest are not tried)
  --dry-run         show the plan and convert, send nothing
  --save FILE       write the converted data to FILE instead of sending it
  --offline LANG    plan and convert without a printer (with --save), e.g. --offline pwg
  --wait            wait until an IPP job is finished
  --no-scan-warnings   do not scan ready-made files at all, no warnings (settings.toml: scan_warnings = false)
  --strict-scan        refuse files with printer-control commands and PostScript that runs code that cannot be
                       checked (settings.toml: strict_scan = true); then --allow-dynamic-ps lets one such file
                       through and --allow-printer-control lifts the check for one job. In the default mode
                       (warn only, file sent) these two options are accepted and do nothing.

CONNECTION OPTIONS
  --timeout S                  per-request time budget (default 15)
  --trust-fingerprint SHA256:..  trust this certificate (ipps), pin it on success
  --replace-pin                with --trust-fingerprint: replace a CHANGED pin (explicit, never automatic)
  --insecure-tls               accept any certificate for this one command (never stored)
  --allow-plain-ipp            allow ipp:// (unencrypted) for an address given on the command line
  --user NAME  --password-file FILE | --password-stdin     (or AXROSS_PRINTER_PASSWORD)
  --community NAME             SNMP community (default public)
  --json                       machine-readable output
  --debug                      log to the terminal too

EXIT CODES  0 ok   1 local error   2 usage   3 printer unreachable   4 printer refused   5 certificate trust   6 conversion failed
            (print with several files: 0 all went, 1 at least one failed, with a result line per file and a summary)
";

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let debug = argv.iter().any(|a| a == "--debug");
    let mut cfg = axross_printer_diag::Config::new("axross-printer", env!("CARGO_PKG_VERSION"));
    cfg.debug = debug;
    cfg.stall_after = None;
    // one variable that moves the log folder on every OS (the tests set it)
    cfg.dir = std::env::var_os("AXROSS_PRINTER_STATE_DIR").filter(|v| !v.is_empty()).map(std::path::PathBuf::from);
    cfg.targets = vec![
        "axross_printer_cli",
        "axross_printer_engine",
        "axross_printer_ipp",
        "axross_printer_raw",
        "axross_printer_usb",
        "axross_printer_discover",
    ];
    axross_printer_diag::init(cfg);
    // (mark_exit ends the run in the log before exit(): without it the exit
    // handler of the diagnostics runs after the main thread's data is gone on
    // macOS, and asking that thread's name there is a panic that aborts)
    match cmd::run(&argv) {
        Ok(code) => {
            axross_printer_diag::mark_exit(code);
            std::process::exit(code)
        }
        Err(e) => {
            out::error(&e);
            if matches!(e, Error::Usage(_)) {
                eprintln!("(axross-printer --help lists the commands)");
            }
            let code = e.exit_code();
            axross_printer_diag::mark_exit(code);
            std::process::exit(code);
        }
    }
}
