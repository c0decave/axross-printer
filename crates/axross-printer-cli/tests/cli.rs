//! The binary against the fake printers.

use axross_printer_testkit::fake9100::Fake9100;
use axross_printer_testkit::fakeipp::{FakeIpp, sha_hex};
use axross_printer_testkit::{CERT1, sample_pdf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

struct T {
    dir: std::path::PathBuf,
}

impl T {
    fn new(tag: &str) -> T {
        let dir = std::env::temp_dir().join(format!("axp-cli-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("state")).unwrap();
        T { dir }
    }
    fn run(&self, args: &[&str]) -> Output {
        // (no probe of other protocols reaches whatever listens on this machine's real ports)
        self.run_ports(args, "ipps=1;ipp=1;raw=1;lpd=1;snmp=1")
    }
    fn run_ports(&self, args: &[&str], ports: &str) -> Output {
        Command::new(env!("CARGO_BIN_EXE_axross-printer"))
            .args(args)
            // the texts the tests compare are English (the system language of the machine does not matter)
            .env("AXROSS_LANG", "en")
            .env_remove("LC_ALL")
            .env("AXROSS_PRINTER_PROBE_PORTS", ports)
            .env("AXROSS_PRINTER_CONFIG_DIR", self.dir.join("cfg"))
            .env("XDG_STATE_HOME", self.dir.join("state"))
            // the log folder, on every OS (macOS and Windows ignore the XDG variable)
            .env("AXROSS_PRINTER_STATE_DIR", self.dir.join("state"))
            .env("HOME", &self.dir)
            .env("USERPROFILE", &self.dir)
            .env_remove("AXROSS_PRINTER_PASSWORD")
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }
    fn file(&self, name: &str, data: &[u8]) -> String {
        let p = self.dir.join(name);
        std::fs::write(&p, data).unwrap();
        p.to_string_lossy().into_owned()
    }
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}
fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}
fn code(o: &Output) -> i32 {
    o.status.code().unwrap_or(-1)
}

#[test]
fn ipp_printer_lifecycle() {
    let t = T::new("ipp");
    let f = FakeIpp::start(false);
    let uri = f.uri();
    // plain ipp needs the opt-in, with a warning
    let o = t.run(&["add", "office", &uri]);
    assert_eq!(code(&o), 2, "{}", err(&o));
    assert!(err(&o).contains("not encrypted"));
    let o = t.run(&["add", "office", &uri, "--allow-plain-ipp"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(err(&o).contains("WARNING") && err(&o).contains("plain ipp://"));
    assert!(out(&o).contains("Axross Test LaserJet 9000"));
    let o = t.run(&["printers"]);
    assert!(out(&o).contains("office") && out(&o).contains("(from the printer)"), "{}", out(&o));
    let o = t.run(&["info", "-P", "office"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let s = out(&o);
    assert!(s.contains("application/pdf") && s.contains("RS300-600") && s.contains("Magenta Toner"), "{s}");
    let o = t.run(&["status", "-P", "office"]);
    let s = out(&o);
    assert!(s.contains("state       : idle") && s.contains("LOW") && s.contains("]   7%"), "{s}");
    let o = t.run(&["status", "-P", "office", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&out(&o)).unwrap();
    assert_eq!(v["state"], "idle");
    assert_eq!(v["supplies"][2]["level"], 7);
    // print with options and wait
    let pdf = t.file("a.pdf", &sample_pdf(2));
    let o = t.run(&["print", &pdf, "-P", "office", "-n", "2", "--duplex", "long", "--media", "a4", "--wait"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(out(&o).contains("job 1") && out(&o).contains("completed"), "{}", out(&o));
    assert_eq!(f.jobs()[0].data, sample_pdf(2));
    let o = t.run(&["jobs", "-P", "office", "--all"]);
    assert!(out(&o).contains("a.pdf"), "{}", out(&o));
    let o = t.run(&["cancel", "-P", "office", "1"]);
    assert_eq!(code(&o), 0);
    let o = t.run(&["cancel", "-P", "office", "99"]);
    assert_eq!(code(&o), 4, "{}", err(&o));
    assert!(err(&o).contains("client-error-not-found"));
    assert_eq!(code(&t.run(&["identify", "-P", "office"])), 0);
    // --dry-run: plan + Validate-Job, nothing printed
    let n = f.jobs().len();
    let o = t.run(&["print", &pdf, "-P", "office", "--dry-run", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&out(&o)).unwrap();
    assert_eq!(v["validate"], "accepted");
    assert_eq!(f.jobs().len(), n);
    let o = t.run(&["history"]);
    assert!(out(&o).contains("a.pdf"));
    assert_eq!(code(&t.run(&["remove", "office"])), 0);
    assert_eq!(code(&t.run(&["remove", "office"])), 2);
}

#[test]
fn raw_printer_probe_and_print() {
    let t = T::new("raw");
    let f = Fake9100::start();
    let o = t.run(&["add", "raw1", &f.uri(), "--no-snmp"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    // the fake lists PCL PCLXL POSTSCRIPT: the fixed preference takes PCL XL, and says where it came from
    assert!(out(&o).contains("language: pclxl (reported by the printer through pjl"), "{}", out(&o));
    let o = t.run(&["printers", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&out(&o)).unwrap();
    assert_eq!(v[0]["language"], "pclxl");
    assert_eq!(v[0]["pjl"], true);
    let pdf = t.file("b.pdf", &sample_pdf(1));
    let o = t.run(&["print", &pdf, "-P", "raw1", "--dpi", "150", "--mono"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let job = f.wait_jobs(1).remove(0);
    assert!(job.starts_with(b"\x1b%-12345X@PJL JOB"));
    // without a language and with a printer that does not say: refused (the tool never guesses)
    let o = t.run(&["add", "x", "socket://127.0.0.1:9", "--no-check"]);
    assert_eq!(code(&o), 2);
    assert!(err(&o).contains("--language"));
    let o = t.run(&["add", "x", "socket://127.0.0.1:9"]);
    assert_eq!(code(&o), 6, "{}", err(&o));
}

#[test]
fn offline_conversion_to_a_file() {
    let t = T::new("offline");
    let pdf = t.file("c.pdf", &sample_pdf(2));
    for (lang, magic) in [
        ("pwg", &b"RaS2"[..]),
        ("urf", b"UNIRAST\0"),
        ("pclxl", b") HP-PCL XL"),
        ("ps", b"%!PS-Adobe-3.0"),
        ("pcl", b"\x1bE"),
        ("pclm", b"%PDF-1.7\n%PCLm 1.0\n"),
    ] {
        let outp = t.dir.join(format!("out.{lang}"));
        let o =
            t.run(&["print", &pdf, "--offline", lang, "--save", outp.to_str().unwrap(), "--dpi", "72", "--pages", "2"]);
        assert_eq!(code(&o), 0, "{lang}: {}", err(&o));
        let data = std::fs::read(&outp).unwrap();
        assert!(data.starts_with(magic), "{lang}: {:?}", &data[..16]);
        assert!(out(&o).contains("1 page"), "{}", out(&o));
    }
    // a PDF straight through
    let outp = t.dir.join("out.pdf");
    let o = t.run(&["print", &pdf, "--offline", "pdf", "--save", outp.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(std::fs::read(&outp).unwrap(), sample_pdf(2));
    // --offline without --save
    assert_eq!(code(&t.run(&["print", &pdf, "--offline", "pwg"])), 2);
    // a bad page range
    let o = t.run(&["print", &pdf, "--offline", "pwg", "--save", outp.to_str().unwrap(), "--pages", "9"]);
    assert_eq!(code(&o), 2, "{}", err(&o));
}

#[test]
fn strict_scan_refuses_printer_control_and_asks_for_dynamic_code() {
    let t = T::new("refuse");
    let evil = t.file("evil.ps", b"%!PS-Adobe-3.0\n(x) deletefile\n");
    let run = |args: &[&str]| {
        let mut v = args.to_vec();
        v.push("--strict-scan");
        t.run(&v)
    };
    let o = run(&["print", &evil, "--offline", "ps", "--save", t.dir.join("o").to_str().unwrap()]);
    assert_eq!(code(&o), 6);
    assert!(err(&o).contains("--allow-printer-control"));
    // dynamic PostScript: a warning with its own per-job switch
    let dynps = t.file("dyn.ps", b"%!PS\nsystemdict { pop pop } forall\nshowpage\n");
    let o = run(&["print", &dynps, "--offline", "ps", "--save", t.dir.join("o2").to_str().unwrap()]);
    assert_eq!(code(&o), 6);
    assert!(err(&o).contains("--allow-dynamic-ps") && err(&o).contains("arbitrary"), "{}", err(&o));
    let o =
        run(&["print", &dynps, "--offline", "ps", "--save", t.dir.join("o2").to_str().unwrap(), "--allow-dynamic-ps"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(err(&o).contains("warning"), "{}", err(&o));
    // a named device operation is not lifted by it
    let o =
        run(&["print", &evil, "--offline", "ps", "--save", t.dir.join("o3").to_str().unwrap(), "--allow-dynamic-ps"]);
    assert_eq!(code(&o), 6);
    let o = run(&[
        "print",
        &evil,
        "--offline",
        "ps",
        "--save",
        t.dir.join("o").to_str().unwrap(),
        "--allow-printer-control",
    ]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    // strict mode from the settings file; --no-scan-warnings and --strict-scan together are a usage error
    std::fs::create_dir_all(t.dir.join("cfg")).unwrap();
    std::fs::write(t.dir.join("cfg/settings.toml"), "strict_scan = true\n").unwrap();
    let o = t.run(&["print", &evil, "--offline", "ps", "--save", t.dir.join("o4").to_str().unwrap()]);
    assert_eq!(code(&o), 6, "{}", err(&o));
    let o =
        t.run(&["print", &evil, "--offline", "ps", "--save", t.dir.join("o4").to_str().unwrap(), "--no-scan-warnings"]);
    assert_eq!(code(&o), 0, "the flag wins over the file: {}", err(&o));
    let o = t.run(&["print", &evil, "--offline", "ps", "--strict-scan", "--no-scan-warnings"]);
    assert_eq!(code(&o), 2);
    let o = t.run(&["print", "/nonexistent.pdf", "--offline", "pwg", "--save", "/tmp/x"]);
    assert_eq!(code(&o), 1);
}

#[test]
fn a_damaged_settings_file_never_relaxes_strict_scanning() {
    let t = T::new("damaged-settings");
    let evil = t.file("evil.ps", b"%!PS-Adobe-3.0\n(x) deletefile\n");
    std::fs::create_dir_all(t.dir.join("cfg")).unwrap();
    let out_file = t.dir.join("o5");
    for damaged in ["strict_scan = true\n= broken\n", "strict-scan = true\n", "strict_scan = \"yes\"\n"] {
        std::fs::write(t.dir.join("cfg/settings.toml"), damaged).unwrap();
        let o = t.run(&["print", &evil, "--offline", "ps", "--save", out_file.to_str().unwrap()]);
        assert_eq!(code(&o), 6, "{damaged:?}: still strict: {}", err(&o));
        assert!(err(&o).contains("warning: settings.toml is damaged and was ignored"), "{damaged:?}: {}", err(&o));
    }
    // the damaged texts were kept
    let kept = std::fs::read_dir(t.dir.join("cfg"))
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("settings.toml.damaged-"))
        .count();
    assert_eq!(kept, 3);
    // a file that does not mention strict: the defaults, loudly
    std::fs::write(t.dir.join("cfg/settings.toml"), "scan_warnings = maybe\n").unwrap();
    let o = t.run(&["print", &evil, "--offline", "ps", "--save", out_file.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(err(&o).contains("the defaults are used"), "{}", err(&o));
}

#[test]
fn by_default_scan_findings_are_warnings_and_the_file_is_sent() {
    let t = T::new("warn");
    let evil = t.file("evil.ps", b"%!PS-Adobe-3.0\n(x) deletefile\n");
    let dynps = t.file("dyn.ps", b"%!PS\nsystemdict { pop pop } forall\nshowpage\n");
    let o = t.run(&["print", &evil, "--offline", "ps", "--save", t.dir.join("o").to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(err(&o).contains("warning:") && err(&o).contains("control the printer itself"), "{}", err(&o));
    assert!(out(&o).contains("1 scan warning, see above: nothing was sent"), "{}", out(&o));
    assert!(t.dir.join("o").exists());
    let o = t.run(&["print", &dynps, "--offline", "ps", "--save", t.dir.join("o2").to_str().unwrap(), "--json"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let j: serde_json::Value = serde_json::from_str(&out(&o)).unwrap();
    assert_eq!(j["scan_warnings"].as_array().unwrap().len(), 1, "{j}");
    // the two strict-mode options are accepted and change nothing
    let o = t.run(&[
        "print",
        &evil,
        "--offline",
        "ps",
        "--save",
        t.dir.join("o3").to_str().unwrap(),
        "--allow-printer-control",
        "--allow-dynamic-ps",
    ]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(err(&o).contains("warning:"), "still warned: {}", err(&o));
    // warnings off: nothing said
    let o =
        t.run(&["print", &evil, "--offline", "ps", "--save", t.dir.join("o4").to_str().unwrap(), "--no-scan-warnings"]);
    assert_eq!(code(&o), 0);
    assert!(!err(&o).contains("warning") && !out(&o).contains("scan warning"), "{} {}", err(&o), out(&o));
    // the settings file turns them off for every run
    std::fs::create_dir_all(t.dir.join("cfg")).unwrap();
    std::fs::write(t.dir.join("cfg/settings.toml"), "scan_warnings = false\n").unwrap();
    let o = t.run(&["print", &dynps, "--offline", "ps", "--save", t.dir.join("o5").to_str().unwrap()]);
    assert_eq!(code(&o), 0);
    assert!(!err(&o).contains("warning"), "{}", err(&o));
}

#[test]
fn tls_trust_on_the_command_line() {
    let t = T::new("tls");
    let f = FakeIpp::start(true);
    let uri = f.uri();
    let o = t.run(&["status", "-P", &uri]);
    assert_eq!(code(&o), 5, "{}", err(&o));
    let fp = axross_printer_core::error::fingerprint_display(&sha_hex(CERT1));
    assert!(err(&o).contains(&format!("--trust-fingerprint {fp}")), "{}", err(&o));
    assert_eq!(f.state.lock().unwrap().requests, 0);
    // a wrong fingerprint is not enough
    let o = t.run(&["status", "-P", &uri, "--trust-fingerprint", &format!("SHA256:{}", "00:".repeat(31) + "00")]);
    assert_eq!(code(&o), 5);
    let o = t.run(&["status", "-P", &uri, "--trust-fingerprint", &fp]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    // saved printer: pinned from then on
    let o = t.run(&["add", "sec", &uri, "--no-check"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let o = t.run(&["status", "-P", "sec"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let o = t.run(&["trust", "-P", "sec"]);
    assert!(out(&o).contains(&fp));
    // a changed certificate: hard error with both fingerprints
    let g = FakeIpp::start_with(true, axross_printer_testkit::CERT2, axross_printer_testkit::KEY2);
    let t2 = T::new("tls2");
    // seed the pin of g's address with cert 1's hash
    let guri = g.uri();
    let o = t2.run(&["status", "-P", &guri, "--trust-fingerprint", &fp]);
    assert_eq!(code(&o), 5, "the wrong fingerprint for a new printer is just 'unknown'");
    let o = t2.run(&[
        "status",
        "-P",
        &guri,
        "--trust-fingerprint",
        &axross_printer_core::error::fingerprint_display(&sha_hex(axross_printer_testkit::CERT2)),
    ]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let h = FakeIpp::start_with(true, CERT1, axross_printer_testkit::KEY1);
    // same host:port cannot be reused for a second server, so change the pin by hand
    let pin_file = t2.dir.join("cfg/known_printers.toml");
    let text = std::fs::read_to_string(&pin_file).unwrap();
    assert!(text.contains(&sha_hex(axross_printer_testkit::CERT2)));
    std::fs::write(&pin_file, text.replace(&sha_hex(axross_printer_testkit::CERT2), &sha_hex(CERT1))).unwrap();
    let o = t2.run(&["status", "-P", &guri]);
    assert_eq!(code(&o), 5);
    assert!(err(&o).contains("CHANGED"), "{}", err(&o));
    let new_fp = axross_printer_core::error::fingerprint_display(&sha_hex(axross_printer_testkit::CERT2));
    let o = t2.run(&["status", "-P", &guri, "--trust-fingerprint", &new_fp]);
    assert_eq!(code(&o), 5, "no replacement without --replace-pin");
    let o = t2.run(&["status", "-P", &guri, "--trust-fingerprint", &new_fp, "--replace-pin"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    drop(h);
}

#[test]
fn usage_and_unreachable_exit_codes() {
    let t = T::new("codes");
    assert_eq!(code(&t.run(&["nonsense"])), 2);
    assert_eq!(code(&t.run(&["print"])), 2);
    assert_eq!(code(&t.run(&["status"])), 2);
    assert_eq!(code(&t.run(&["status", "-P", "nobody"])), 2);
    assert_eq!(code(&t.run(&["print", "x", "-P", "socket://h", "--copies", "abc"])), 2);
    assert_eq!(code(&t.run(&["print", "x", "-P", "socket://h", "--duplex", "sideways"])), 2);
    assert_eq!(code(&t.run(&["--version"])), 0);
    assert_eq!(code(&t.run(&["print", "--help"])), 0);
    // nothing listens here
    let o = t.run(&["status", "-P", "socket://127.0.0.1:1", "--timeout", "2"]);
    assert_eq!(code(&o), 3, "{}", err(&o));
    // a black hole: bounded
    let start = Instant::now();
    // (in this sandbox a proxy completes the TCP connect to any address, so the exit code can be 0 or 3)
    let o = t.run(&["status", "-P", "socket://192.0.2.1", "--timeout", "2", "--community", "x"]);
    assert!(matches!(code(&o), 0 | 3), "{}", err(&o));
    let o = t.run(&["status", "-P", "ipp://192.0.2.1/ipp/print", "--allow-plain-ipp", "--timeout", "2"]);
    assert_eq!(code(&o), 3, "{}", err(&o));
    assert!(start.elapsed() < Duration::from_secs(12), "{:?}", start.elapsed());
    // credentials never on the command line
    assert_eq!(code(&t.run(&["status", "-P", "socket://h", "--user", "u"])), 2);
}

#[test]
fn password_from_a_file_goes_only_over_tls() {
    let t = T::new("auth");
    let f = FakeIpp::start(true);
    f.state.lock().unwrap().require_auth = Some("Basic dTpzZWNyZXQ=".into());
    let pw = t.file("pw", b"secret\n");
    let fp = axross_printer_core::error::fingerprint_display(&sha_hex(CERT1));
    let o = t.run(&["status", "-P", &f.uri(), "--trust-fingerprint", &fp]);
    assert_eq!(code(&o), 4, "{}", err(&o));
    let o = t.run(&["status", "-P", &f.uri(), "--trust-fingerprint", &fp, "--user", "u", "--password-file", &pw]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    // plain http never gets a password
    let p = FakeIpp::start(false);
    let o = t.run(&["status", "-P", &p.uri(), "--allow-plain-ipp", "--user", "u", "--password-file", &pw]);
    assert_eq!(code(&o), 2, "{}", err(&o));
    assert!(p.state.lock().unwrap().auth_headers.is_empty());
}

#[test]
fn as_is_sends_the_bytes_and_the_settings_and_flags_decide() {
    let t = T::new("asis");
    let f = Fake9100::start();
    let o = t.run(&["add", "raw1", &f.uri(), "--no-snmp"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let pdf_bytes = sample_pdf(2);
    let pdf = t.file("b.pdf", &pdf_bytes);
    // --as-is (and its alias): the file's bytes, no PJL although the profile says pjl
    for flag in ["--as-is", "--raw-file"] {
        let o = t.run(&["print", &pdf, "-P", "raw1", flag]);
        assert_eq!(code(&o), 0, "{}", err(&o));
        assert!(out(&o).contains("send the file as it is: application/pdf over raw 9100"), "{}", out(&o));
    }
    let jobs = f.wait_jobs(2);
    assert!(jobs.iter().all(|j| j == &pdf_bytes), "byte for byte");
    // options that need rendering: warned about, not refused
    let o = t.run(&["print", &pdf, "-P", "raw1", "--as-is", "-n", "2", "--scale", "fill", "--json"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let j: serde_json::Value = serde_json::from_str(&out(&o)).unwrap();
    assert_eq!(j["as_is"], true);
    let w = j["warnings"].to_string();
    assert!(w.contains("copies cannot be set") && w.contains("scaling ignored"), "{w}");
    let o = t.run(&["print", &pdf, "-P", "raw1", "--as-is", "-n", "2"]);
    assert!(err(&o).contains("warning: copies cannot be set"), "{}", err(&o));
    // --pjl-wrap: the envelope only, with the copies in it
    let o = t.run(&["print", &pdf, "-P", "raw1", "--as-is", "--pjl-wrap", "-n", "2"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    // the report counts the bytes that went out, the envelope included, and says it adds one
    let sent_line = out(&o);
    let wire = (f.wait_jobs(5)[4].len(), pdf_bytes.len());
    assert!(wire.0 > wire.1);
    assert!(
        sent_line.contains(&format!("sent {} bytes", wire.0))
            && sent_line.contains(&format!("{} of them the file", wire.1))
            && sent_line.contains("PJL envelope"),
        "{sent_line}"
    );
    let wrapped = f.wait_jobs(5).remove(4);
    assert!(
        wrapped.starts_with(b"\x1b%-12345X@PJL JOB NAME=\"b.pdf\""),
        "{:?}",
        String::from_utf8_lossy(&wrapped[..40])
    );
    assert!(
        String::from_utf8_lossy(&wrapped[..80]).contains("QTY=2")
            && !String::from_utf8_lossy(&wrapped[..120]).contains("ENTER LANGUAGE")
    );
    assert!(wrapped.windows(pdf_bytes.len()).any(|w| w == pdf_bytes.as_slice()));
    // usage errors
    assert_eq!(code(&t.run(&["print", &pdf, "-P", "raw1", "--pjl-wrap"])), 2);
    assert_eq!(code(&t.run(&["print", &pdf, "-P", "raw1", "--as-is", "--render"])), 2);
    // the setting: "as they are when possible" applies to a format the printer takes (PCL XL here), a PDF is still converted
    std::fs::write(t.dir.join("cfg/settings.toml"), "as_is = true\n").unwrap();
    let o = t.run(&["print", &pdf, "-P", "raw1", "--dry-run"]);
    assert!(out(&o).contains("render at"), "{}", out(&o));
    let ps = t.file("c.ps", b"%!PS-Adobe-3.0\nshowpage\n");
    let o = t.run(&["add", "psp", &f.uri(), "--language", "ps", "--no-snmp"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let o = t.run(&["print", &ps, "-P", "psp", "--dry-run"]);
    assert!(out(&o).contains("send the file as it is: application/postscript"), "{}", out(&o));
    // --render beats the setting; the printer's own --as-is beats it the other way round
    let o = t.run(&["print", &ps, "-P", "psp", "--dry-run", "--render"]);
    assert!(!out(&o).contains("as it is"), "{}", out(&o));
    let o = t.run(&["add", "psq", &f.uri(), "--language", "ps", "--no-snmp", "--render"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let o = t.run(&["print", &ps, "-P", "psq", "--dry-run"]);
    assert!(!out(&o).contains("as it is"), "{}", out(&o));
}

#[test]
fn several_files_print_in_order_with_per_file_results_and_one_exit_code() {
    let t = T::new("multi");
    let f = FakeIpp::start(false);
    let o = t.run(&["add", "office", &f.uri(), "--allow-plain-ipp"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let a = t.file("a.pdf", &sample_pdf(1));
    let b = t.file("b.pdf", &sample_pdf(2));
    let c = t.file("c.pdf", &sample_pdf(3));
    // all fine: 0, in the order given, one line per file
    let o = t.run(&["print", &a, &b, &c, "-P", "office"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let text = out(&o);
    let (ia, ib, ic) = (text.find("a.pdf:").unwrap(), text.find("b.pdf:").unwrap(), text.find("c.pdf:").unwrap());
    assert!(ia < ib && ib < ic, "{text}");
    assert!(err(&o).contains("3 of 3 files printed, 0 failed"), "{}", err(&o));
    let names: Vec<String> = f.jobs().iter().map(|j| j.name.clone()).collect();
    assert_eq!(names, ["a.pdf", "b.pdf", "c.pdf"]);
    // one missing in the middle: by default the others go, exit 1
    let missing = t.dir.join("missing.pdf").to_string_lossy().into_owned();
    let o = t.run(&["print", &a, &missing, &c, "-P", "office"]);
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(err(&o).contains("missing.pdf") && err(&o).contains("2 of 3 files printed, 1 failed"), "{}", err(&o));
    assert_eq!(f.jobs().len(), 5, "a and c were sent in spite of the failure");
    let o = t.run(&["print", &a, &missing, &c, "-P", "office", "--continue-on-error"]);
    assert_eq!(code(&o), 1);
    assert_eq!(f.jobs().len(), 7);
    // --stop-on-error: the file after the failure is not tried
    let o = t.run(&["print", &a, &missing, &c, "-P", "office", "--stop-on-error"]);
    assert_eq!(code(&o), 1);
    assert!(err(&o).contains("1 of 3 files printed, 1 failed, 1 not tried"), "{}", err(&o));
    assert_eq!(f.jobs().len(), 8, "only a");
    // usage
    assert_eq!(code(&t.run(&["print", &a, &b, "-P", "office", "--stop-on-error", "--continue-on-error"])), 2);
    // JSON: an object per file, failures included
    let o = t.run(&["print", &a, &missing, "-P", "office", "--json"]);
    assert_eq!(code(&o), 1);
    let all: String = out(&o);
    assert!(all.contains("\"error\"") && all.contains("missing.pdf"), "{all}");
    // ... in ONE array that parses as a whole (one file: one object)
    let v: serde_json::Value = serde_json::from_str(&all).expect("one JSON document");
    let items = v.as_array().expect("an array for several files");
    assert_eq!(items.len(), 2, "{all}");
    assert!(items[0]["bytes"].is_u64() && items[1]["exit_code"].is_i64(), "{all}");
    let o = t.run(&["print", &a, "-P", "office", "--json"]);
    assert!(serde_json::from_str::<serde_json::Value>(&out(&o)).unwrap().is_object());
    // one file keeps the specific exit code of what went wrong
    let o = t.run(&["print", &missing, "-P", "office"]);
    assert_eq!(code(&o), 1);
    let o = t.run(&["print", &a, "-P", "ipp://192.0.2.1/ipp/print", "--allow-plain-ipp", "--timeout", "2"]);
    assert_eq!(code(&o), 3, "{}", err(&o));
}

// ---- the check for better protocols after a successful connection

const SERIAL: &str = "SER12345";
const UUID: &str = "11111111-2222-3333-4444-555555555555";

fn raw_with_serial() -> Fake9100 {
    let r = Fake9100::start();
    r.state.lock().unwrap().pjl[0].1 = format!("\"Axross Test LaserJet 9000\" SN:{SERIAL}");
    r
}

fn ipps_same(pinned_in: Option<&T>) -> FakeIpp {
    let f = FakeIpp::start(true);
    f.set_identity(UUID, SERIAL);
    if let Some(t) = pinned_in {
        std::fs::create_dir_all(t.dir.join("cfg")).unwrap();
        std::fs::write(
            t.dir.join("cfg/known_printers.toml"),
            format!("[[pin]]\nhost = \"127.0.0.1:{}\"\nsha256 = \"{}\"\n", f.port, sha_hex(CERT1)),
        )
        .unwrap();
    }
    f
}

fn ports_of(ipps: &FakeIpp, raw: &Fake9100) -> String {
    format!("ipps={};ipp=1;raw={};lpd=1;snmp=1", ipps.port, raw.port)
}

fn add_raw(t: &T, raw: &Fake9100, ports: &str) {
    let o =
        t.run_ports(&["add", "laser", &raw.uri(), "--language", "pclxl", "--pjl", "--no-snmp", "--no-check"], ports);
    assert_eq!(code(&o), 0, "{}", err(&o));
}

#[test]
fn after_a_job_an_info_line_names_the_better_protocol_and_the_job_is_not_delayed() {
    let t = T::new("upg-info");
    let raw = raw_with_serial();
    let ipps = ipps_same(Some(&t));
    let ports = ports_of(&ipps, &raw);
    add_raw(&t, &raw, &ports);
    let pdf = t.file("a.pdf", &sample_pdf(1));
    let o = t.run_ports(&["print", &pdf, "-P", "laser"], &ports);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(raw.wait_jobs(1).len(), 1, "the job went to the printer it was saved with");
    let e = err(&o);
    assert!(e.contains("info: This printer also speaks IPPS (encrypted"), "{e}");
    assert!(e.contains("axross-printer upgrade -P laser --to ipps"), "{e}");
    // the info comes after the job's result
    assert!(out(&o).contains("a.pdf:"), "{}", out(&o));
    // the second run is answered from the store: no traffic to the IPPS port, same line
    let n = ipps.requests();
    let o = t.run_ports(&["print", &pdf, "-P", "laser", "--json"], &ports);
    assert_eq!(ipps.requests(), n);
    assert!(err(&o).contains("info: This printer also speaks IPPS"), "{}", err(&o));
    // stdout stays machine-readable
    serde_json::from_str::<serde_json::Value>(&out(&o)).expect("json only on stdout");
    // status says it too; the flag silences it
    let o = t.run_ports(&["status", "-P", "laser"], &ports);
    assert!(err(&o).contains("info: This printer also speaks IPPS"), "{}", err(&o));
    let o = t.run_ports(&["status", "-P", "laser", "--no-upgrade-check"], &ports);
    assert!(!err(&o).contains("info:"), "{}", err(&o));
    assert!(raw.jobs().len() >= 2 && ipps.jobs().is_empty(), "nothing was ever printed through the probe");
}

#[test]
fn the_upgrade_command_checks_switches_keeps_the_fallback_and_goes_back() {
    let t = T::new("upg-cmd");
    let raw = raw_with_serial();
    let ipps = ipps_same(Some(&t));
    let ports = ports_of(&ipps, &raw);
    add_raw(&t, &raw, &ports);
    let o = t.run_ports(&["upgrade", "-P", "laser", "--check"], &ports);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(out(&o).contains("This printer also speaks IPPS") && out(&o).contains(&ipps.uri()), "{}", out(&o));
    assert!(t.run_ports(&["printers"], &ports).stdout.starts_with(b"laser"));
    assert!(out(&t.run_ports(&["printers"], &ports)).contains("socket://"), "--check changes nothing");
    let o = t.run_ports(&["upgrade", "-P", "laser", "--to", "ipps"], &ports);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(out(&o).contains(&ipps.uri()) && out(&o).contains("--revert"), "{}", out(&o));
    let o = t.run_ports(&["printers", "--json"], &ports);
    let v: serde_json::Value = serde_json::from_str(&out(&o)).unwrap();
    assert_eq!(v[0]["uri"], ipps.uri());
    let cfg = std::fs::read_to_string(t.dir.join("cfg/printers.toml")).unwrap();
    assert!(cfg.contains("[printer.fallback]") && cfg.contains(&raw.uri()), "{cfg}");
    // the switched printer prints over IPPS
    let pdf = t.file("a.pdf", &sample_pdf(1));
    let o = t.run_ports(&["print", &pdf, "-P", "laser"], &ports);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(ipps.jobs().len(), 1);
    // back
    let o = t.run_ports(&["upgrade", "-P", "laser", "--revert"], &ports);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let v: serde_json::Value = serde_json::from_str(&out(&t.run_ports(&["printers", "--json"], &ports))).unwrap();
    assert_eq!(v[0]["uri"], raw.uri());
    // bad usage
    assert_eq!(code(&t.run_ports(&["upgrade", "-P", "laser", "--to", "carrier-pigeon"], &ports)), 2);
    assert_eq!(code(&t.run_ports(&["upgrade", "-P", "socket://127.0.0.1:9"], &ports)), 2);
}

#[test]
fn never_and_do_not_probe_send_no_traffic_and_say_nothing() {
    let t = T::new("upg-never");
    let raw = raw_with_serial();
    let ipps = ipps_same(Some(&t));
    let ports = ports_of(&ipps, &raw);
    add_raw(&t, &raw, &ports);
    let pdf = t.file("a.pdf", &sample_pdf(1));
    assert_eq!(code(&t.run_ports(&["upgrade", "-P", "laser", "--no-probe"], &ports)), 0);
    let o = t.run_ports(&["print", &pdf, "-P", "laser"], &ports);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(!err(&o).contains("info:"), "{}", err(&o));
    assert_eq!(ipps.requests(), 0, "a printer marked do not probe gets no probe traffic");
    // the explicit command refuses and says how to allow it
    let o = t.run_ports(&["upgrade", "-P", "laser", "--check"], &ports);
    assert_eq!(code(&o), 2);
    assert!(err(&o).contains("--probe"), "{}", err(&o));
    assert_eq!(code(&t.run_ports(&["upgrade", "-P", "laser", "--probe"], &ports)), 0);
    assert!(err(&t.run_ports(&["print", &pdf, "-P", "laser"], &ports)).contains("info: This printer also speaks IPPS"));
    // never
    assert_eq!(code(&t.run_ports(&["upgrade", "-P", "laser", "--never"], &ports)), 0);
    let n = ipps.requests();
    let o = t.run_ports(&["print", &pdf, "-P", "laser"], &ports);
    assert!(!err(&o).contains("info:"), "{}", err(&o));
    assert_eq!(ipps.requests(), n);
    // add --no-probe saves the printer that way
    let o = t.run_ports(
        &["add", "other", &raw.uri(), "--language", "pclxl", "--no-snmp", "--no-check", "--no-probe"],
        &ports,
    );
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(std::fs::read_to_string(t.dir.join("cfg/printers.toml")).unwrap().contains("no_probe = true"));
}

#[test]
fn the_setting_switches_by_itself_only_when_on_and_a_new_certificate_is_never_pinned_silently() {
    let t = T::new("upg-auto");
    let raw = raw_with_serial();
    let ipps = ipps_same(Some(&t));
    let ports = ports_of(&ipps, &raw);
    add_raw(&t, &raw, &ports);
    let pdf = t.file("a.pdf", &sample_pdf(1));
    // off (the default): only the info line
    let o = t.run_ports(&["print", &pdf, "-P", "laser"], &ports);
    assert!(err(&o).contains("info: This printer also speaks IPPS"), "{}", err(&o));
    assert!(out(&t.run_ports(&["printers"], &ports)).contains("socket://"));
    // on, certificate pinned: switched, said so, fallback kept
    std::fs::write(t.dir.join("cfg/settings.toml"), "auto_upgrade_ipps = true\n").unwrap();
    let o = t.run_ports(&["print", &pdf, "-P", "laser"], &ports);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(err(&o).contains("info: laser now uses ipps://"), "{}", err(&o));
    assert!(out(&t.run_ports(&["printers"], &ports)).contains("ipps://"));
    // on, certificate NOT pinned (a second printer, no terminal to ask): never switched, never pinned
    let t2 = T::new("upg-auto2");
    let raw2 = raw_with_serial();
    let ipps2 = ipps_same(None);
    let ports2 = ports_of(&ipps2, &raw2);
    add_raw(&t2, &raw2, &ports2);
    std::fs::write(t2.dir.join("cfg/settings.toml"), "auto_upgrade_ipps = true\n").unwrap();
    let pdf2 = t2.file("a.pdf", &sample_pdf(1));
    let o = t2.run_ports(&["print", &pdf2, "-P", "laser"], &ports2);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(out(&t2.run_ports(&["printers"], &ports2)).contains("socket://"));
    assert!(!t2.dir.join("cfg/known_printers.toml").exists());
}

#[test]
fn plain_ipp_is_only_mentioned_unless_the_user_allowed_it() {
    let t = T::new("upg-plain");
    let raw = raw_with_serial();
    let plain = FakeIpp::start(false);
    plain.set_identity(UUID, SERIAL);
    let ports = format!("ipps=1;ipp={};raw={};lpd=1;snmp=1", plain.port, raw.port);
    add_raw(&t, &raw, &ports);
    let pdf = t.file("a.pdf", &sample_pdf(1));
    let e = err(&t.run_ports(&["print", &pdf, "-P", "laser"], &ports));
    assert!(e.contains("is available, unencrypted") && !e.contains("This printer also speaks"), "{e}");
    let o = t.run_ports(&["upgrade", "-P", "laser", "--to", "ipp"], &ports);
    assert_eq!(code(&o), 2, "{}", err(&o));
    assert!(err(&o).contains("--allow-plain-ipp"), "{}", err(&o));
}

#[test]
fn a_stalling_printer_port_delays_neither_the_job_nor_the_exit_for_long() {
    let t = T::new("upg-stall");
    let raw = raw_with_serial();
    let ipps = ipps_same(Some(&t));
    ipps.set_mode(axross_printer_testkit::fakeipp::Mode::Stall);
    let ports = ports_of(&ipps, &raw);
    add_raw(&t, &raw, &ports);
    let pdf = t.file("a.pdf", &sample_pdf(1));
    let t0 = Instant::now();
    let o = t.run_ports(&["print", &pdf, "-P", "laser"], &ports);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(out(&o).contains("a.pdf:"), "{}", out(&o));
    assert_eq!(raw.wait_jobs(1).len(), 1);
    assert!(t0.elapsed() < Duration::from_secs(15), "{:?}", t0.elapsed());
    assert!(!err(&o).contains("also speaks"), "{}", err(&o));
}

#[test]
fn every_run_ends_in_the_log_before_exit_so_the_exit_handler_has_nothing_left_to_do() {
    // (macOS aborted at the end of every run: the diagnostics' exit handler asked for the
    // main thread's name after its data was gone. mark_exit before exit() ends the run in
    // the log, and the handler finds it done.)
    let t = T::new("exit-log");
    let o = t.run(&["nonsense"]);
    assert_eq!(code(&o), 2, "{}", err(&o));
    let o = t.run(&["printers"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let mut logs = String::new();
    fn walk(d: &std::path::Path, out: &mut String) {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "log") {
                out.push_str(&std::fs::read_to_string(&p).unwrap_or_default());
            }
        }
    }
    walk(&t.dir.join("state"), &mut logs);
    assert!(logs.contains("exited normally (code 2)") && logs.contains("exited normally (code 0)"), "{logs}");
    assert!(!logs.contains("without diag::mark_exit"), "{logs}");
}

// ------------------------------------------------------------------------------ languages

impl T {
    /// A run with the language chosen the way a user would: `args`, the variable, the system locale.
    fn run_lang(&self, args: &[&str], axross_lang: Option<&str>, locale: Option<&str>) -> Output {
        let mut c = Command::new(env!("CARGO_BIN_EXE_axross-printer"));
        c.args(args)
            .env("AXROSS_PRINTER_CONFIG_DIR", self.dir.join("cfg"))
            .env("AXROSS_PRINTER_STATE_DIR", self.dir.join("state"))
            .env("XDG_STATE_HOME", self.dir.join("state"))
            .env("HOME", &self.dir)
            .env_remove("AXROSS_LANG")
            .env_remove("LC_ALL")
            .env_remove("LC_MESSAGES")
            .env_remove("LANG")
            .stdin(Stdio::null());
        if let Some(l) = axross_lang {
            c.env("AXROSS_LANG", l);
        }
        if let Some(l) = locale {
            c.env("LANG", l);
        }
        c.output().unwrap()
    }
}

#[test]
fn help_and_messages_speak_the_chosen_language() {
    let t = T::new("lang");
    // --lang
    for (lang, head, intro) in [
        ("de", "AUFRUF", "direkt auf dem Drucker drucken"),
        ("en", "USAGE", "print directly to the printer"),
        ("pl", "SKŁADNIA", "drukuj bezpośrednio na drukarce"),
        ("es", "USO", "imprime directamente en la impresora"),
    ] {
        let o = t.run_lang(&["--help", "--lang", lang], None, None);
        assert_eq!(code(&o), 0, "{lang}");
        let h = out(&o);
        assert!(h.contains(head) && h.contains(intro), "{lang}: {h}");
        assert!(h.contains("--lang xx") && h.contains("AXROSS_LANG"), "{lang}: the help names the language options");
        // the same with the equals form
        let o = t.run_lang(&[&format!("--lang={lang}"), "--help"], None, None);
        assert!(out(&o).contains(head), "{lang}");
    }
    // AXROSS_LANG, and --lang wins over it
    assert!(out(&t.run_lang(&["--help"], Some("pl"), None)).contains("SKŁADNIA"));
    assert!(out(&t.run_lang(&["--help", "--lang", "es"], Some("pl"), None)).contains("USO"));
    // the system language, and German when it is none of the four
    assert!(out(&t.run_lang(&["--help"], None, Some("es_ES.UTF-8"))).contains("USO"));
    // (Windows and macOS ask the system next, whose language the test does not choose)
    if cfg!(target_os = "linux") {
        assert!(out(&t.run_lang(&["--help"], None, Some("fr_FR.UTF-8"))).contains("AUFRUF"));
        assert!(out(&t.run_lang(&["--help"], None, None)).contains("AUFRUF"));
    }
    // a language the tool does not have is an error of the command line
    let o = t.run_lang(&["--help", "--lang", "xx"], None, None);
    assert_eq!(code(&o), 2);
    assert!(err(&o).contains("xx"), "{}", err(&o));
    // errors and messages are in the language too, the exit codes are not
    let o = t.run_lang(&["frobnicate"], Some("de"), None);
    assert_eq!(code(&o), 2);
    assert!(err(&o).contains("unbekannter Befehl"), "{}", err(&o));
    let o = t.run_lang(&["status", "-P", "gibts-nicht", "--lang", "pl"], None, None);
    assert_eq!(code(&o), 2);
    assert!(err(&o).contains("brak zapisanej drukarki"), "{}", err(&o));
    let o = t.run_lang(&["printers"], Some("es"), None);
    assert!(out(&o).contains("no hay impresoras guardadas"), "{}", out(&o));
}

#[test]
fn the_saved_setting_chooses_the_language_unless_the_command_line_says_otherwise() {
    let t = T::new("lang-setting");
    std::fs::create_dir_all(t.dir.join("cfg")).unwrap();
    std::fs::write(t.dir.join("cfg").join("settings.toml"), "language = \"pl\"\n").unwrap();
    let o = t.run_lang(&["printers"], None, Some("de_DE.UTF-8"));
    assert!(out(&o).contains("brak zapisanych drukarek"), "{}", out(&o));
    let o = t.run_lang(&["printers", "--lang", "en"], None, Some("de_DE.UTF-8"));
    assert!(out(&o).contains("no saved printers"), "{}", out(&o));
    // AXROSS_LANG goes before the setting; a value that names none of the four does not
    let o = t.run_lang(&["printers"], Some("es"), Some("de_DE.UTF-8"));
    assert!(out(&o).contains("no hay impresoras guardadas"), "{}", out(&o));
    let o = t.run_lang(&["printers"], Some("fr"), Some("de_DE.UTF-8"));
    assert!(out(&o).contains("brak zapisanych drukarek"), "{}", out(&o));
}

#[test]
fn the_certificate_error_is_in_the_language_and_names_the_command_to_run() {
    // (the answer is checked in the unit of the command: `yes` always, plus the word of the language)
    let t = T::new("lang-trust");
    let f = FakeIpp::start(true);
    let o = t.run_lang(&["add", "office", &f.uri(), "--no-check", "--lang", "de"], None, None);
    assert_eq!(code(&o), 0, "{}", err(&o));
    // not a terminal: the question is not asked, the error is shown (in German) with the fingerprint to compare
    let o = t.run_lang(&["status", "-P", "office", "--lang", "de"], None, None);
    assert_eq!(code(&o), 5, "{}", err(&o));
    let e = err(&o);
    assert!(e.contains("noch nicht vertraut") && e.contains("--trust-fingerprint SHA256:"), "{e}");
    assert!(e.contains("Fingerabdruck") || e.contains("Aussteller"), "{e}");
}

/// The updater's side of the binary: `--self-test` answers as the updater expects it of a new program,
/// `update` takes only `--check`, and `update --check` never hangs and never reaches GitHub from a test
/// (a dead proxy stands between; while the release key is the placeholder it asks nothing at all).
#[test]
fn update_command_and_self_test() {
    let t = T::new("update");
    let o = t.run(&["--self-test"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(out(&o).trim(), format!("axross-printer {} ok", env!("CARGO_PKG_VERSION")));
    let o = t.run(&["update", "--nope"]);
    assert_eq!(code(&o), 2, "{}", err(&o));
    let o = t.run(&["update", "--check", "extra"]);
    assert_eq!(code(&o), 2, "{}", err(&o));
    let started = Instant::now();
    let o = Command::new(env!("CARGO_BIN_EXE_axross-printer"))
        .args(["update", "--check"])
        .env("AXROSS_LANG", "en")
        .env("AXROSS_PRINTER_CONFIG_DIR", t.dir.join("cfg"))
        .env("AXROSS_PRINTER_STATE_DIR", t.dir.join("state"))
        .env("XDG_CACHE_HOME", t.dir.join("cache"))
        .env("HOME", &t.dir)
        .env("USERPROFILE", &t.dir)
        .env("https_proxy", "http://127.0.0.1:1")
        .env("HTTPS_PROXY", "http://127.0.0.1:1")
        .env("all_proxy", "http://127.0.0.1:1")
        .env("ALL_PROXY", "http://127.0.0.1:1")
        .env_remove("NO_PROXY")
        .env_remove("no_proxy")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(started.elapsed() < Duration::from_secs(30), "the check hung");
    assert_eq!(code(&o), 1, "{} / {}", out(&o), err(&o));
    assert!(out(&o).starts_with(&format!("axross-printer {}", env!("CARGO_PKG_VERSION"))), "{}", out(&o));
    // it said why: no key yet, or no way to GitHub (never a panic, never a hang)
    let said = format!("{} {}", out(&o), err(&o));
    assert!(said.contains("release-signing key") || said.contains("update failed"), "{said}");
    // in German
    let o = Command::new(env!("CARGO_BIN_EXE_axross-printer"))
        .args(["update", "--check", "--lang", "de"])
        .env("AXROSS_PRINTER_CONFIG_DIR", t.dir.join("cfg"))
        .env("AXROSS_PRINTER_STATE_DIR", t.dir.join("state"))
        .env("https_proxy", "http://127.0.0.1:1")
        .env("HTTPS_PROXY", "http://127.0.0.1:1")
        .env("HOME", &t.dir)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let said = format!("{} {}", out(&o), err(&o));
    assert!(said.contains("Signaturschlüssel") || said.contains("Update ist fehlgeschlagen"), "{said}");
    // the help lists it
    let o = t.run(&["--help"]);
    assert!(out(&o).contains("update [--check]"), "{}", out(&o));
}

/// The man pages name every option of `--help` (and the window's of its own help), so that a new option is
/// not forgotten there.
#[test]
fn the_man_pages_name_every_option() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let man = |f: &str| {
        std::fs::read_to_string(root.join("packaging/linux").join(f)).unwrap().replace('\\', "").replace("-\\", "-")
    };
    let t = T::new("man");
    let help = out(&t.run(&["--help"]));
    let page = man("axross-printer.1");
    let mut words = std::collections::BTreeSet::new();
    for w in help.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-')) {
        if w.starts_with("--") && w.len() > 2 && w != "--lang" {
            words.insert(w.to_string());
        }
    }
    assert!(words.len() > 30, "{words:?}");
    for w in &words {
        assert!(page.contains(w.as_str()), "{w} is not in packaging/linux/axross-printer.1");
    }
    let gui = man("axross-printer-gui.1");
    for w in [
        "--foreground",
        "--debug",
        "--lang",
        "--install-desktop-entry",
        "--remove-desktop-entry",
        "--version",
        "--self-test",
        "--after-update",
    ] {
        assert!(gui.contains(w), "{w} is not in packaging/linux/axross-printer-gui.1");
    }
    assert!(page.starts_with(".\\\" SPDX") || page.contains("TH AXROSS-PRINTER 1"));
}

/// What follows `--` is not an option: `--lang` there chooses no language and needs no value.
#[test]
fn after_two_dashes_lang_is_no_option() {
    let t = T::new("lang-dashes");
    let o = t.run_lang(&["printers", "--", "--lang"], Some("en"), None);
    assert!(!err(&o).contains("--lang needs a value"), "{}", err(&o));
    let o = t.run_lang(&["--help", "--", "--lang", "es"], Some("en"), None);
    assert!(out(&o).contains("USAGE"), "{}", out(&o));
}
