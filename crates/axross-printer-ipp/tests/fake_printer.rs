//! The IPP client against the fake printer (loopback): operations, TLS pins,
//! failure modes and the time bound against a printer that stalls.

use axross_printer_core::error::TrustError;
use axross_printer_core::{Deadline, Error, JobOptions, PrinterUri};
use axross_printer_ipp::{IppClient, TrustMode, job_attributes};
use axross_printer_testkit::fakeipp::{FakeIpp, Mode, sha_hex};
use axross_printer_testkit::{CERT1, CERT2, KEY2, sample_pdf};
use std::time::{Duration, Instant};

fn client(f: &FakeIpp, trust: TrustMode) -> IppClient {
    let mut c = IppClient::new(PrinterUri::parse(&f.uri()).unwrap(), trust, true).unwrap();
    c.timeout = Duration::from_secs(5);
    c
}

#[test]
fn capabilities_and_status() {
    let f = FakeIpp::start(false);
    let (caps, st) = client(&f, TrustMode::Pinned(None)).capabilities().unwrap();
    assert_eq!(caps.make_model, "Axross Test LaserJet 9000");
    assert!(caps.supports(axross_printer_core::Language::Pdf));
    assert!(caps.supports(axross_printer_core::Language::Urf));
    assert_eq!(caps.pwg_resolutions, vec![(300, 300), (600, 600)]);
    assert_eq!(caps.copies_max, Some(99));
    assert_eq!(st.supplies.len(), 4);
    assert_eq!(st.supplies[2].level, Some(7));
    assert!(st.supplies[2].low);
    assert_eq!(st.state, axross_printer_core::PrinterState::Idle);
}

#[test]
fn print_list_cancel() {
    let f = FakeIpp::start(false);
    let c = client(&f, TrustMode::Pinned(None));
    let pdf = sample_pdf(2);
    let opts = JobOptions { copies: 2, ..Default::default() };
    let attrs = job_attributes(&opts, None, true);
    c.validate_job(attrs.clone(), "application/pdf", "t").unwrap();
    let id = c
        .print_job(
            attrs,
            "application/pdf",
            "test.pdf",
            &reader_of(pdf.clone()),
            Some(pdf.len() as u64),
            Deadline::after(Duration::from_secs(5)),
        )
        .unwrap();
    assert_eq!(id, 1);
    let jobs = f.jobs();
    assert_eq!(jobs[0].data, pdf);
    assert_eq!(jobs[0].name, "test.pdf");
    assert!(jobs[0].attrs.iter().any(|a| a.name == "copies"));
    let done = c.get_jobs(true, false).unwrap();
    assert_eq!(done[0].id, 1);
    assert_eq!(c.get_job(1).unwrap().state, axross_printer_core::JobState::Completed);
    c.cancel_job(1).unwrap();
    assert_eq!(c.get_job(1).unwrap().state, axross_printer_core::JobState::Canceled);
    let e = c.cancel_job(99).unwrap_err();
    assert!(matches!(e, Error::Rejected { ref status, .. } if status == "client-error-not-found"), "{e:?}");
    assert_eq!(e.exit_code(), 4);
    c.identify().unwrap();
}

#[test]
fn streamed_chunked_document() {
    let f = FakeIpp::start(false);
    let c = client(&f, TrustMode::Pinned(None));
    let pdf = sample_pdf(1);
    c.print_job(
        vec![],
        "application/pdf",
        "chunked",
        &reader_of(pdf.clone()),
        None,
        Deadline::after(Duration::from_secs(5)),
    )
    .unwrap();
    assert_eq!(f.jobs()[0].data, pdf);
}

fn reader_of(data: Vec<u8>) -> impl Fn() -> Box<dyn std::io::Read + Send> + Send + Sync {
    move || Box::new(std::io::Cursor::new(data.clone()))
}

#[test]
fn print_job_retried_with_ipp_1_1_resends_the_document() {
    // no Validate-Job first: the Print-Job itself gets "version not supported"
    let f = FakeIpp::start(false);
    f.state.lock().unwrap().only_v11 = true;
    let c = client(&f, TrustMode::Pinned(None));
    let pdf = sample_pdf(3);
    let id = c
        .print_job(
            vec![],
            "application/pdf",
            "retry.pdf",
            &reader_of(pdf.clone()),
            Some(pdf.len() as u64),
            Deadline::after(Duration::from_secs(5)),
        )
        .unwrap();
    assert_eq!(id, 1);
    let v = f.state.lock().unwrap().versions.clone();
    assert_eq!(v, vec![(2, 0), (1, 1)]);
    let jobs = f.jobs();
    assert_eq!(jobs.len(), 1, "one job, not two");
    assert_eq!(jobs[0].data, pdf, "the document came with the retry");
    // chunked (unknown length) as well
    let g = FakeIpp::start(false);
    g.state.lock().unwrap().only_v11 = true;
    client(&g, TrustMode::Pinned(None))
        .print_job(
            vec![],
            "application/pdf",
            "retry2.pdf",
            &reader_of(pdf.clone()),
            None,
            Deadline::after(Duration::from_secs(5)),
        )
        .unwrap();
    assert_eq!(g.jobs()[0].data, pdf);
}

#[test]
fn ipv6_host_header_has_brackets() {
    use axross_printer_ipp::host_header;
    let h = |s: &str| host_header(&PrinterUri::parse(s).unwrap());
    assert_eq!(h("ipp://[2001:db8::1]/ipp/print"), "[2001:db8::1]");
    assert_eq!(h("ipps://[fd00::5]:8631/x"), "[fd00::5]:8631");
    assert_eq!(h("ipp://10.0.0.5/ipp/print"), "10.0.0.5");
    assert_eq!(h("ipp://10.0.0.5:8631/ipp/print"), "10.0.0.5:8631");
    assert_eq!(h("ipp://printer.local/ipp/print"), "printer.local");
    // a zone id is escaped as in RFC 6874
    assert_eq!(h("ipp://[fe80::1%25eth0]/ipp/print"), "[fe80::1%25eth0]");
    assert_eq!(h("ipp://[fe80::1%eth0]/ipp/print"), "[fe80::1%25eth0]");
    // on the wire, against an IPv6 listener (skipped where the host has no ::1)
    let Ok(l) = std::net::TcpListener::bind("[::1]:0") else { return };
    let port = l.local_addr().unwrap().port();
    let t = std::thread::spawn(move || {
        use std::io::{Read, Write};
        let (mut s, _) = l.accept().unwrap();
        let mut buf = vec![0u8; 4096];
        let mut n = 0;
        while !buf[..n].windows(4).any(|w| w == b"\r\n\r\n") {
            let k = s.read(&mut buf[n..]).unwrap();
            if k == 0 {
                break;
            }
            n += k;
        }
        let _ = s.write_all(b"HTTP/1.1 500 no\r\nContent-Length: 0\r\n\r\n");
        String::from_utf8_lossy(&buf[..n]).to_string()
    });
    let c = IppClient::new(
        PrinterUri::parse(&format!("ipp://[::1]:{port}/ipp/print")).unwrap(),
        TrustMode::Pinned(None),
        true,
    )
    .unwrap();
    let _ = c.status();
    let head = t.join().unwrap();
    assert!(head.contains(&format!("\r\nHost: [::1]:{port}\r\n")), "{head}");
}

#[test]
fn long_job_names_are_cut_at_255_bytes_on_a_character_boundary() {
    let f = FakeIpp::start(false);
    let c = client(&f, TrustMode::Pinned(None));
    let pdf = sample_pdf(1);
    for name in ["日本語".repeat(100), "😀".repeat(100), "n".repeat(1000)] {
        c.print_job(
            vec![],
            "application/pdf",
            &name,
            &reader_of(pdf.clone()),
            None,
            Deadline::after(Duration::from_secs(5)),
        )
        .unwrap();
    }
    for j in f.jobs() {
        assert!(j.name.len() <= 255, "{} bytes", j.name.len());
        assert!(j.name.ends_with('…'));
    }
}

#[test]
fn unsupported_format_is_a_rejection() {
    let f = FakeIpp::start(false);
    let c = client(&f, TrustMode::Pinned(None));
    let e = c.validate_job(vec![], "application/x-nothing", "x").unwrap_err();
    assert!(matches!(e, Error::Rejected { ref status, .. } if status == "client-error-document-format-not-supported"));
}

#[test]
fn falls_back_to_ipp_1_1() {
    let f = FakeIpp::start(false);
    f.state.lock().unwrap().only_v11 = true;
    let c = client(&f, TrustMode::Pinned(None));
    c.status().unwrap();
    let v = f.state.lock().unwrap().versions.clone();
    assert_eq!(v, vec![(2, 0), (1, 1)]);
    c.status().unwrap();
    assert_eq!(f.state.lock().unwrap().versions.last(), Some(&(1, 1)));
}

#[test]
fn plain_ipp_is_refused_without_the_opt_in() {
    let f = FakeIpp::start(false);
    let e = IppClient::new(PrinterUri::parse(&f.uri()).unwrap(), TrustMode::Pinned(None), false).err().unwrap();
    assert!(matches!(e, Error::Usage(_)));
}

#[test]
fn tls_first_use_unknown_then_accept_then_pinned_then_changed() {
    let f = FakeIpp::start(true);
    let fp = sha_hex(CERT1);
    // first contact: unknown, with what the dialog shows
    let e = client(&f, TrustMode::Pinned(None)).status().unwrap_err();
    match e {
        Error::Trust(TrustError::Unknown(i)) => {
            assert_eq!(i.sha256, fp);
            assert!(i.subject.contains("axross-printer-test-1"), "{i:?}");
            assert!(i.self_signed);
        }
        o => panic!("{o:?}"),
    }
    // nothing was sent to the printer without trust
    assert_eq!(f.state.lock().unwrap().requests, 0);
    // a different fingerprint accepted by the user: still refused
    let e = client(&f, TrustMode::Accept("00".repeat(32))).status().unwrap_err();
    assert!(matches!(e, Error::Trust(TrustError::Unknown(_))));
    // the right one works
    client(&f, TrustMode::Accept(fp.clone())).status().unwrap();
    // pinned works
    client(&f, TrustMode::Pinned(Some(fp.clone()))).status().unwrap();
    // a printer with another certificate under the same address: hard error
    let g = FakeIpp::start_with(true, CERT2, KEY2);
    let e = client(&g, TrustMode::Pinned(Some(fp.clone()))).status().unwrap_err();
    match e {
        Error::Trust(TrustError::Changed { old_sha256, new }) => {
            assert_eq!(old_sha256, fp);
            assert_eq!(new.sha256, sha_hex(CERT2));
        }
        o => panic!("{o:?}"),
    }
    assert_eq!(g.state.lock().unwrap().requests, 0);
    assert_eq!(e_code(&client(&g, TrustMode::Pinned(Some(fp))).status().unwrap_err()), 5);
    // insecure accepts anything
    client(&g, TrustMode::Insecure).status().unwrap();
}

#[test]
fn pinned_certificate_replayed_without_its_key_is_a_handshake_failure_not_unknown() {
    axross_printer_core::use_english_for_tests();
    // the server presents CERT1 (the pinned one) but signs with KEY2
    let f = FakeIpp::start_replaying(CERT1, KEY2);
    let fp = sha_hex(CERT1);
    for mode in [TrustMode::Pinned(Some(fp.clone())), TrustMode::Accept(fp.clone())] {
        let e = client(&f, mode).status().unwrap_err();
        match &e {
            Error::Unreachable(m) => {
                assert!(m.contains("certificate matches") && !m.contains("TLS 1.0"), "{m}");
                assert!(m.contains("handshake failed"), "{m}");
            }
            o => panic!("expected a handshake failure, got {o:?}"),
        }
        // never an offer to trust the same pin again
        assert!(!matches!(e, Error::Trust(_)));
    }
    assert_eq!(f.state.lock().unwrap().requests, 0);
}

#[test]
fn a_different_key_under_the_same_name_is_a_changed_certificate() {
    // another certificate (and key) at the address of the pinned printer
    let g = FakeIpp::start_with(true, CERT2, KEY2);
    let e = client(&g, TrustMode::Pinned(Some(sha_hex(CERT1)))).status().unwrap_err();
    assert!(matches!(e, Error::Trust(TrustError::Changed { .. })), "{e:?}");
}

fn e_code(e: &Error) -> i32 {
    e.exit_code()
}

#[test]
fn password_never_over_plain_http() {
    let f = FakeIpp::start(false);
    let mut c = client(&f, TrustMode::Pinned(None));
    c.auth = Some(("u".into(), "secret".into()));
    let e = c.status().unwrap_err();
    assert!(matches!(e, Error::Usage(_)));
    assert!(f.state.lock().unwrap().auth_headers.is_empty());
    assert_eq!(f.state.lock().unwrap().requests, 0);
}

#[test]
fn basic_auth_over_tls() {
    let f = FakeIpp::start(true);
    f.state.lock().unwrap().require_auth = Some("Basic dTpzZWNyZXQ=".into());
    let fp = sha_hex(CERT1);
    let e = client(&f, TrustMode::Accept(fp.clone())).status().unwrap_err();
    assert!(matches!(e, Error::Rejected { ref status, .. } if status == "http-401"), "{e:?}");
    let mut c = client(&f, TrustMode::Accept(fp));
    c.auth = Some(("u".into(), "secret".into()));
    c.status().unwrap();
}

fn assert_fast_error(f: &FakeIpp, mode: Mode, secs: u64) -> Error {
    f.set_mode(mode);
    let mut c = client(f, TrustMode::Pinned(None));
    c.timeout = Duration::from_secs(secs);
    let t = Instant::now();
    let e = c.status().unwrap_err();
    assert!(t.elapsed() < Duration::from_secs(secs + 2), "took {:?}", t.elapsed());
    e
}

#[test]
fn a_stalling_printer_times_out_in_time() {
    let f = FakeIpp::start(false);
    let e = assert_fast_error(&f, Mode::Stall, 2);
    assert!(matches!(e, Error::Timeout(_)), "{e:?}");
    assert_eq!(e.exit_code(), 3);
}

#[test]
fn a_stalling_tls_printer_times_out_in_time() {
    let f = FakeIpp::start(true);
    f.set_mode(Mode::Stall);
    let mut c = client(&f, TrustMode::Insecure);
    c.timeout = Duration::from_secs(2);
    let t = Instant::now();
    assert!(c.status().is_err());
    assert!(t.elapsed() < Duration::from_secs(4));
}

#[test]
fn broken_printers_give_errors_not_hangs() {
    let f = FakeIpp::start(false);
    for m in [Mode::Garbage, Mode::CloseEarly, Mode::BadIpp] {
        let e = assert_fast_error(&f, m.clone(), 3);
        assert!(matches!(e, Error::Protocol(_) | Error::Unreachable(_)), "{m:?}: {e:?}");
    }
}

#[test]
fn tiny_chunks_work() {
    let f = FakeIpp::start(false);
    f.set_mode(Mode::TinyChunks);
    let c = client(&f, TrustMode::Pinned(None));
    assert!(c.status().is_ok());
}

#[test]
fn cancel_stops_a_request() {
    let f = FakeIpp::start(false);
    f.set_mode(Mode::Stall);
    let mut c = client(&f, TrustMode::Pinned(None));
    c.timeout = Duration::from_secs(30);
    let token = c.cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        token.cancel();
    });
    let t = Instant::now();
    let e = c.status().unwrap_err();
    assert_eq!(e, Error::Cancelled);
    assert!(t.elapsed() < Duration::from_secs(3));
}

#[test]
fn black_hole_address_returns_within_the_budget() {
    // 192.0.2.0/24 is TEST-NET-1: nothing answers
    let mut c =
        IppClient::new(PrinterUri::parse("ipp://192.0.2.1/ipp/print").unwrap(), TrustMode::Pinned(None), true).unwrap();
    c.timeout = Duration::from_secs(2);
    let t = Instant::now();
    assert!(c.status().is_err());
    assert!(t.elapsed() < Duration::from_secs(4), "took {:?}", t.elapsed());
}

#[test]
fn a_password_is_never_sent_without_a_checked_certificate() {
    axross_printer_core::use_english_for_tests();
    let f = FakeIpp::start(true);
    let mut c = client(&f, TrustMode::Insecure);
    c.auth = Some(("user".into(), "secret".into()));
    let e = c.status().unwrap_err();
    assert!(matches!(&e, Error::Usage(m) if m.contains("insecure-tls")), "{e:?}");
    assert_eq!(f.state.lock().unwrap().requests, 0);
}

fn big_pdf() -> Vec<u8> {
    let mut v = sample_pdf(1);
    v.extend(std::iter::repeat_n(b'x', 3 << 20));
    v
}

fn send_big(f: &FakeIpp, c: &IppClient, pdf: &[u8]) -> axross_printer_core::Result<u32> {
    let pdf = pdf.to_vec();
    let n = pdf.len() as u64;
    c.print_job(
        vec![],
        "application/pdf",
        "big.pdf",
        &move || Box::new(std::io::Cursor::new(pdf.clone())) as Box<dyn std::io::Read + Send>,
        Some(n),
        Deadline::after(Duration::from_secs(20)),
    )
    .inspect(|_| {
        let _ = f;
    })
}

#[test]
fn a_big_document_waits_for_100_continue_and_a_401_comes_before_the_upload() {
    // a printer that wants a password: the answer comes before any body byte
    let f = FakeIpp::start(false);
    f.state.lock().unwrap().require_auth = Some("Basic eDp5".into());
    let pdf = big_pdf();
    let e = send_big(&f, &client(&f, TrustMode::Pinned(None)), &pdf).unwrap_err();
    assert!(matches!(&e, Error::Rejected { status, .. } if status == "http-401"), "{e:?}");
    let s = f.state.lock().unwrap();
    assert_eq!(s.expects, 1);
    assert_eq!(s.body_bytes, 0, "nothing of the document was sent");
    drop(s);
    // a normal printer says 100 and gets the document
    let g = FakeIpp::start(false);
    let t = Instant::now();
    assert_eq!(send_big(&g, &client(&g, TrustMode::Pinned(None)), &pdf).unwrap(), 1);
    assert!(t.elapsed() < Duration::from_secs(10));
    assert_eq!(g.jobs()[0].data.len(), pdf.len());
    assert_eq!(g.state.lock().unwrap().expects, 1);
    // a small document does not ask
    let h = FakeIpp::start(false);
    send_big(&h, &client(&h, TrustMode::Pinned(None)), &sample_pdf(1)).unwrap();
    assert_eq!(h.state.lock().unwrap().expects, 0);
}

#[test]
fn a_printer_that_ignores_expect_gets_the_body_after_a_short_wait_and_417_is_retried_without_it() {
    let pdf = big_pdf();
    let f = FakeIpp::start(false);
    f.state.lock().unwrap().ignore_expect = true;
    let t = Instant::now();
    assert_eq!(send_big(&f, &client(&f, TrustMode::Pinned(None)), &pdf).unwrap(), 1);
    assert!(t.elapsed() >= Duration::from_millis(1400), "it waited for the printer's word: {:?}", t.elapsed());
    assert_eq!(f.jobs()[0].data.len(), pdf.len());
    let g = FakeIpp::start(false);
    g.state.lock().unwrap().reject_expect = true;
    assert_eq!(send_big(&g, &client(&g, TrustMode::Pinned(None)), &pdf).unwrap(), 1);
    assert_eq!(g.jobs()[0].data.len(), pdf.len());
}

#[test]
fn an_answer_for_another_request_is_refused() {
    let f = FakeIpp::start(false);
    let c = client(&f, TrustMode::Pinned(None));
    f.state.lock().unwrap().wrong_request_id_next = true;
    let e = c.status().unwrap_err();
    assert!(matches!(&e, Error::Protocol(m) if m.contains("request")), "{e:?}");
    // the next one is fine
    c.status().unwrap();
}

#[test]
fn ignored_or_substituted_attributes_are_reported_not_swallowed() {
    use axross_printer_ipp::codec::{Attribute, Value};
    let f = FakeIpp::start(false);
    f.state.lock().unwrap().substitute_next = Some(vec![
        Attribute::new("copies", Value::Integer(5)),
        Attribute::new("sides", Value::Keyword("two-sided-long-edge".into())),
    ]);
    let c = client(&f, TrustMode::Pinned(None));
    send_big(&f, &c, &sample_pdf(1)).unwrap();
    assert_eq!(c.take_notes(), vec!["copies=5".to_string(), "sides=two-sided-long-edge".to_string()]);
    assert!(c.take_notes().is_empty(), "taken once");
    // a plain success has none
    send_big(&f, &c, &sample_pdf(1)).unwrap();
    assert!(c.take_notes().is_empty());
}

#[test]
fn a_redirect_is_never_followed_and_says_where_it_points() {
    axross_printer_core::use_english_for_tests();
    use std::io::{Read, Write};
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let t = std::thread::spawn(move || {
        let (mut s, _) = l.accept().unwrap();
        let mut b = [0u8; 4096];
        let _ = s.read(&mut b);
        s.write_all(b"HTTP/1.1 307 Temporary Redirect\r\nLocation: ipps://other.example/ipp/print\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .unwrap();
    });
    let c = IppClient::new(
        PrinterUri::parse(&format!("ipp://127.0.0.1:{port}/ipp/print")).unwrap(),
        TrustMode::Pinned(None),
        true,
    )
    .unwrap();
    let e = c.status().unwrap_err();
    assert!(matches!(&e, Error::Unsupported(m) if m.contains("other.example") && m.contains("not followed")), "{e:?}");
    t.join().unwrap();
}
