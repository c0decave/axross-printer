use axross_printer_core::{CancelToken, Deadline, Error, Language, PrinterUri};
use axross_printer_raw::pjl::{self, PjlJob, Query};
use axross_printer_raw::{lpd, send_raw, socket9100};
use axross_printer_testkit::fake9100::{Fake9100, Mode};
use axross_printer_testkit::fakelpd::FakeLpd;
use std::time::{Duration, Instant};

#[test]
fn raw_job_arrives_complete() {
    let f = Fake9100::start();
    let uri = PrinterUri::parse(&f.uri()).unwrap();
    let data: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
    let mut last = 0;
    let n = send_raw(&uri, &data[..], Deadline::after(Duration::from_secs(20)), &CancelToken::new(), &mut |t| last = t)
        .unwrap();
    assert_eq!(n, data.len() as u64);
    assert_eq!(last, n);
    let jobs = f.wait_jobs(1);
    assert_eq!(jobs[0], data);
}

#[test]
fn pjl_wrapped_job() {
    let f = Fake9100::start();
    let uri = PrinterUri::parse(&f.uri()).unwrap();
    let j = PjlJob { name: "t.pdf".into(), language: Some(Language::Pclxl), copies: Some(2), ..Default::default() };
    let wrapped = j.wrap(b"PAYLOAD").unwrap();
    send_raw(&uri, &wrapped[..], Deadline::after(Duration::from_secs(5)), &CancelToken::new(), &mut |_| {}).unwrap();
    let got = f.wait_jobs(1).remove(0);
    let s = String::from_utf8_lossy(&got).to_string();
    assert!(s.contains("@PJL ENTER LANGUAGE=PCLXL\r\nPAYLOAD\x1b%-12345X@PJL EOJ"), "{s:?}");
}

#[test]
fn pjl_queries() {
    let f = Fake9100::start();
    let uri = PrinterUri::parse(&f.uri()).unwrap();
    let c = CancelToken::new();
    let id = socket9100::pjl_query(&uri, Query::Id, Duration::from_secs(3), &c).unwrap().unwrap();
    assert_eq!(id.lines[0], "\"Axross Test LaserJet 9000\"");
    let cfg = socket9100::pjl_query(&uri, Query::Config, Duration::from_secs(3), &c).unwrap().unwrap();
    assert_eq!(pjl::languages_of(&cfg), vec![Language::Pcl, Language::Pclxl, Language::PostScript]);
    let st = socket9100::pjl_query(&uri, Query::Status, Duration::from_secs(3), &c).unwrap().unwrap();
    assert_eq!(pjl::status_of(&st).message, "Ready");
}

#[test]
fn silent_printer_is_unknown_not_an_error() {
    let f = Fake9100::start();
    f.set_mode(Mode::Silent);
    let uri = PrinterUri::parse(&f.uri()).unwrap();
    let t = Instant::now();
    let r = socket9100::pjl_query(&uri, Query::Id, Duration::from_millis(800), &CancelToken::new()).unwrap();
    assert!(r.is_none());
    assert!(t.elapsed() < Duration::from_secs(3));
}

#[test]
fn stalled_printer_does_not_hang_the_sender() {
    let f = Fake9100::start();
    f.set_mode(Mode::Stall);
    let uri = PrinterUri::parse(&f.uri()).unwrap();
    // far more than the socket buffers hold
    let data = vec![0u8; 64 << 20];
    let t = Instant::now();
    let e = send_raw(&uri, &data[..], Deadline::after(Duration::from_secs(3)), &CancelToken::new(), &mut |_| {})
        .unwrap_err();
    assert!(matches!(e, Error::Timeout(_)), "{e:?}");
    assert!(t.elapsed() < Duration::from_secs(6), "{:?}", t.elapsed());
}

#[test]
fn reset_printer_is_an_error() {
    let f = Fake9100::start();
    f.set_mode(Mode::Reset);
    let uri = PrinterUri::parse(&f.uri()).unwrap();
    let data = vec![1u8; 4 << 20];
    let r = send_raw(&uri, &data[..], Deadline::after(Duration::from_secs(5)), &CancelToken::new(), &mut |_| {});
    assert!(r.is_err());
}

#[test]
fn cancel_stops_the_sender() {
    let f = Fake9100::start();
    f.set_mode(Mode::Stall);
    let uri = PrinterUri::parse(&f.uri()).unwrap();
    let c = CancelToken::new();
    let c2 = c.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        c2.cancel()
    });
    let data = vec![0u8; 64 << 20];
    let t = Instant::now();
    let e = send_raw(&uri, &data[..], Deadline::after(Duration::from_secs(60)), &c, &mut |_| {}).unwrap_err();
    assert_eq!(e, Error::Cancelled);
    assert!(t.elapsed() < Duration::from_secs(3));
}

#[test]
fn lpd_job() {
    let f = FakeLpd::start();
    let uri = PrinterUri::parse(&f.uri("raw")).unwrap();
    let data = b"hello printer\n".repeat(1000);
    lpd::send_lpd(&uri, &data, "job one", "me", Deadline::after(Duration::from_secs(5)), &CancelToken::new()).unwrap();
    let jobs = f.wait_jobs(1);
    assert_eq!(jobs[0].queue, "raw");
    assert_eq!(jobs[0].data, data);
    assert!(jobs[0].control.contains("Jjob one\n"));
    assert!(jobs[0].control.contains("\nl"), "binary passthrough, not f");
    assert!(!jobs[0].control.contains("\nf"));
    assert!(jobs[0].control_name.starts_with("cfA"));
    assert!(jobs[0].data_name.starts_with("dfA"));
    assert!(f.state.lock().unwrap().errors.is_empty());
}

#[test]
fn lpd_refusal_and_stall() {
    let f = FakeLpd::start();
    f.state.lock().unwrap().refuse = true;
    let uri = PrinterUri::parse(&f.uri("nope")).unwrap();
    let e =
        lpd::send_lpd(&uri, b"x", "j", "u", Deadline::after(Duration::from_secs(5)), &CancelToken::new()).unwrap_err();
    assert!(matches!(e, Error::Rejected { .. }), "{e:?}");
    f.state.lock().unwrap().refuse = false;
    f.state.lock().unwrap().stall = true;
    let t = Instant::now();
    let e =
        lpd::send_lpd(&uri, b"x", "j", "u", Deadline::after(Duration::from_secs(2)), &CancelToken::new()).unwrap_err();
    assert!(matches!(e, Error::Timeout(_)), "{e:?}");
    assert!(t.elapsed() < Duration::from_secs(5));
    assert!(PrinterUri::parse("lpd://127.0.0.1:1/").is_err(), "an LPD address needs a queue");
    assert!(
        lpd::send_lpd(
            &PrinterUri::parse("lpd://127.0.0.1:1/q").unwrap(),
            b"x",
            "j",
            "u",
            Deadline::after(Duration::from_secs(2)),
            &CancelToken::new()
        )
        .is_err()
    );
}

#[test]
fn lpd_never_prints_twice_after_the_data_file() {
    // the whole data file arrived, the last ack was lost: the old code saw
    // "closed" and sent the job again from a reserved port
    let f = FakeLpd::start();
    f.state.lock().unwrap().close_before_final_ack = true;
    let uri = PrinterUri::parse(&f.uri("raw")).unwrap();
    let e = lpd::send_lpd(&uri, b"job data", "j", "u", Deadline::after(Duration::from_secs(5)), &CancelToken::new())
        .unwrap_err();
    assert!(matches!(e, Error::Unreachable(_) | Error::Timeout(_)), "{e:?}");
    std::thread::sleep(Duration::from_millis(300));
    let st = f.state.lock().unwrap();
    assert_eq!(st.connections, 1, "no second try after the data file");
    assert_eq!(st.data_files, 1, "the job went over exactly once");
}

#[test]
fn lpd_retries_only_before_the_data_file() {
    let f = FakeLpd::start();
    f.state.lock().unwrap().close_at_start = true;
    let uri = PrinterUri::parse(&f.uri("raw")).unwrap();
    let _ = lpd::send_lpd(&uri, b"job data", "j", "u", Deadline::after(Duration::from_secs(8)), &CancelToken::new());
    std::thread::sleep(Duration::from_millis(300));
    let st = f.state.lock().unwrap();
    // a second try from a reserved port is made when this process may bind
    // one (root); never more than one retry, and never any data file
    assert!((1..=2).contains(&st.connections), "{}", st.connections);
    assert_eq!(st.data_files, 0);
}

#[test]
fn lpd_status_checks_the_queue_name() {
    let mut u = PrinterUri::parse("lpd://127.0.0.1:9/q").unwrap();
    u.path = "q\n\x05evil".into();
    let e = lpd::queue_status(&u, Deadline::after(Duration::from_secs(2)), &CancelToken::new()).unwrap_err();
    assert!(matches!(e, Error::Usage(_)), "{e:?}");
}
