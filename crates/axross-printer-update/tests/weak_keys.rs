//! The weak Ed25519 keys (0.2.1, axross-shared release-spec SPEC.md R6):
//! the updater's verifier (`update::verify_signature`) skips a weak key and
//! refuses when none is left; the updater does not check at all with no
//! usable key pinned (`update::usable_key`) and its window offers none, and
//! the signer (`scripts/sign_release.py`) refuses pins holding a weak or a
//! release-spec test key. With such a
//! key anyone can forge a signature without a private key (`R` a
//! small-order point, `S` = 0), and ring accepts it: only all-zero was
//! skipped before.
//!
//! The vectors are release-spec's (tests/data/release-spec/vectors.json,
//! copied byte for byte from axross-shared cc245c4): every signature
//! vector and every Ed25519 vector, among them the forged signature of each
//! weak key - refused alone ("no usable key") and beside a real key (that
//! one does not verify the forgery). No pinned key is weak.

use axross_printer_update::{self as update, TRUSTED_KEYS, UPDATE_PUBLIC_KEY, usable_key, verify_signature, weak_key};
use serde_json::Value;

const VECTORS: &str = include_str!("../../../tests/data/release-spec/vectors.json");

/// SHA-256 of axross-shared cc245c4's release-spec/vectors/vectors.json.
const VECTORS_SHA256: &str = "bbec6afb258ef32e77fb5dfdebcbcdc82d764937e61c572147793d650705327d";

fn hex(s: &str) -> [u8; 32] {
    let v: Vec<u8> = (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect();
    v.try_into().unwrap()
}

/// The reviewed list: the 8 small-order points (canonical encodings) and
/// the 6 non-canonical encodings of small-order points.
const FOURTEEN: [&str; 14] = [
    // small order, canonical
    "0100000000000000000000000000000000000000000000000000000000000000",
    "ecffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f",
    "0000000000000000000000000000000000000000000000000000000000000000",
    "0000000000000000000000000000000000000000000000000000000000000080",
    "26e8958fc2b227b045c3f489f2ef98f0d5dfac05d3c63339b13802886d53fc05",
    "26e8958fc2b227b045c3f489f2ef98f0d5dfac05d3c63339b13802886d53fc85",
    "c7176a703d4dd84fba3c0b760d10670f2a2053fa2c39ccc64ec7fd7792ac037a",
    "c7176a703d4dd84fba3c0b760d10670f2a2053fa2c39ccc64ec7fd7792ac03fa",
    // non-canonical
    "0100000000000000000000000000000000000000000000000000000000000080",
    "ecffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
    "edffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f",
    "edffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
    "eeffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f",
    "eeffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
];

fn vectors() -> Value {
    serde_json::from_str(VECTORS).unwrap()
}

fn key_named(v: &Value, name: &str) -> [u8; 32] {
    let b = base64_decode(v["keys"][name].as_str().unwrap()).unwrap();
    b.try_into().unwrap()
}

#[test]
fn the_vectors_are_release_specs_byte_for_byte() {
    let digest = ring::digest::digest(&ring::digest::SHA256, VECTORS.as_bytes());
    assert_eq!(
        update::hex(digest.as_ref()),
        VECTORS_SHA256,
        "tests/data/release-spec/vectors.json is not axross-shared cc245c4's: copy it again"
    );
}

#[test]
fn the_fourteen_and_every_vector_weak_key_are_weak_and_real_keys_are_not() {
    for h in FOURTEEN {
        assert!(weak_key(&hex(h)), "{h} not weak");
    }
    let v = vectors();
    for (name, _) in v["keys"].as_object().unwrap() {
        let k = key_named(&v, name);
        let weak = name == "zero" || name.starts_with("weak-");
        assert_eq!(weak_key(&k), weak, "{name}");
    }
    // every y >= p, either sign
    for low in 0xedu8..=0xff {
        let mut k = [0xffu8; 32];
        k[0] = low;
        k[31] = 0x7f;
        assert!(weak_key(&k));
        k[31] = 0xff;
        assert!(weak_key(&k));
    }
    // y = p - 20, below p and not of small order: usable
    let mut k = [0xffu8; 32];
    k[0] = 0xd9;
    k[31] = 0x7f;
    assert!(!weak_key(&k));
}

/// The pins: no pinned key is weak or a release-spec test key. Until the
/// maintainer pins the real key (RELEASING.md) the placeholder is pinned: it
/// is weak on purpose, so the updater is off and the signer refuses.
#[test]
fn no_pinned_key_is_a_test_key_and_the_placeholder_is_the_only_weak_one() {
    let v = vectors();
    let test_keys: Vec<[u8; 32]> = ["test", "other"].iter().map(|n| key_named(&v, n)).collect();
    assert!(!TRUSTED_KEYS.is_empty());
    for k in TRUSTED_KEYS {
        assert!(!test_keys.contains(k), "a release-spec test key is pinned");
        assert!(!weak_key(k) || *k == [0u8; 32], "a weak key is pinned");
    }
    assert_eq!(usable_key(TRUSTED_KEYS), UPDATE_PUBLIC_KEY != [0u8; 32]);
}

/// A key that is not weak (y = p - 20): usable as a pin in these tests.
fn strong() -> [u8; 32] {
    let mut k = [0xffu8; 32];
    k[0] = 0xd9;
    k[31] = 0x7f;
    k
}

fn scratch(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("axp-weak-keys-{name}-{}", std::process::id()))
}

fn keys_of(v: &Value, case: &Value) -> Vec<[u8; 32]> {
    case["keys"].as_array().unwrap().iter().map(|n| key_named(v, n.as_str().unwrap())).collect()
}

/// Every signature vector of release-spec through the updater's verifier:
/// the signature classes (sig-length, no-usable-key, sig-invalid) as the
/// spec says, among them each weak key's forgery - alone "no usable key",
/// beside a real key "sig-invalid" - and every other case's signature
/// verifies (its class is a later check: the size bound before it,
/// MAX_SUMS_BYTES at the download, and the content after it).
#[test]
fn every_signature_vector_is_classed_as_the_spec_says() {
    let v = vectors();
    let (mut sig_cases, mut weak_cases, mut verified) = (0, 0, 0);
    for c in v["sums_cases"].as_array().unwrap() {
        let id = c["id"].as_str().unwrap();
        let keys = keys_of(&v, c);
        let sums = base64_decode(c["sums"].as_str().unwrap()).unwrap();
        let sig = base64_decode(c["sig"].as_str().unwrap()).unwrap();
        let r = verify_signature(&sums, &sig, &keys);
        let expect = c["expect"].as_str().unwrap();
        if id.starts_with("sig-weak-") || id.starts_with("sig-zero-") {
            weak_cases += 1;
        }
        match expect {
            "sig-length" => {
                sig_cases += 1;
                let e = r.expect_err(id);
                assert!(e.contains("not an Ed25519 signature"), "{id}: {e}");
            }
            "no-usable-key" => {
                sig_cases += 1;
                let e = r.expect_err(id);
                assert!(e.contains("no usable release key"), "{id}: {e}");
            }
            "sig-invalid" => {
                sig_cases += 1;
                let e = r.expect_err(id);
                assert!(e.contains("is not signed"), "{id}: {e}");
            }
            "too-large" => {
                assert!(sums.len() as u64 > update::MAX_SUMS_BYTES, "{id}");
            }
            _ => {
                verified += 1;
                assert!(r.is_ok(), "{id} ({expect}): {r:?}");
            }
        }
    }
    // (cc245c4: 3 sig-length, 14 no-usable-key, 19 sig-invalid; 27 of the
    // weak and zero keys; 89 whose signature verifies, 15 of them "ok")
    assert!(sig_cases >= 36, "only {sig_cases} signature vectors");
    assert!(weak_cases >= 27, "only {weak_cases} weak-key vectors");
    assert!(verified >= 89, "only {verified} vectors verified");
}

/// release-spec's Ed25519 cases (RFC 8032, S + L, non-canonical R, ...):
/// the updater's verifier takes exactly the valid ones.
#[test]
fn the_ed25519_vectors_verify_as_the_spec_says() {
    let v = vectors();
    let cases = v["ed25519_cases"].as_array().unwrap();
    assert!(cases.len() >= 10, "only {} Ed25519 vectors", cases.len());
    let bytes = |s: &Value| -> Vec<u8> {
        let s = s.as_str().unwrap();
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    };
    for c in cases {
        let id = c["id"].as_str().unwrap();
        let public: [u8; 32] = bytes(&c["public"]).try_into().unwrap();
        let r = verify_signature(&bytes(&c["msg"]), &bytes(&c["sig"]), &[public]);
        assert_eq!(r.is_ok(), c["valid"].as_bool().unwrap(), "{id}: {r:?}");
    }
}

/// Each of the 14: a forgery with `R` a small-order point and `S` = 0 is
/// refused, alone and beside a real key - and ring itself accepts such a
/// forgery for at least one of them (so the test refuses something real).
/// A real signature beside a weak key still verifies.
#[test]
fn a_forged_signature_for_each_of_the_fourteen_is_refused() {
    let data =
        b"0000000000000000000000000000000000000000000000000000000000000000  axross-printer-9.9.9-linux-x86_64.tar.gz\n";
    let real: [u8; 32] = key_named(&vectors(), "test");
    let mut ring_fooled = 0;
    for h in FOURTEEN {
        let key = hex(h);
        for r in FOURTEEN {
            let mut sig = [0u8; 64];
            sig[..32].copy_from_slice(&hex(r));
            if ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, &key[..]).verify(data, &sig).is_ok() {
                ring_fooled += 1;
            }
            let e = verify_signature(data, &sig, &[key]).expect_err(h);
            assert!(e.contains("no usable release key"), "{h}: {e}");
            assert!(verify_signature(data, &sig, &[key, real]).is_err(), "{h}");
            assert!(verify_signature(data, &sig, &[key, strong()]).is_err(), "{h}");
        }
    }
    assert!(ring_fooled > 0, "ring refused every forgery: the test forges nothing real");
    // a real signature, a weak key beside the real one: verifies
    let v = vectors();
    let case = v["sums_cases"].as_array().unwrap().iter().find(|c| c["id"] == "sig-zero-key-skipped").unwrap();
    let sums = base64_decode(case["sums"].as_str().unwrap()).unwrap();
    let sig = base64_decode(case["sig"].as_str().unwrap()).unwrap();
    for h in FOURTEEN {
        assert!(verify_signature(&sums, &sig, &[hex(h), real]).is_ok(), "{h}");
    }
}

/// The signer (SPEC.md R6): `scripts/sign_release.py` refuses pins holding
/// any of the 14 weak keys or a release-spec TEST key - beside the real key
/// too - and takes the real key alone.
#[test]
fn the_signer_refuses_pins_with_a_weak_or_a_test_key() {
    let python = ["/usr/bin/python3", "/usr/local/bin/python3"].into_iter().find(|p| std::path::Path::new(p).exists());
    let Some(python) = python else {
        eprintln!("SKIPPED: no python3");
        return;
    };
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/sign_release.py");
    let rust_array = |k: &[u8; 32]| {
        let bytes: Vec<String> = k.iter().map(|b| format!("0x{b:02x}")).collect();
        format!("[{}]", bytes.join(", "))
    };
    let pins = |keys: &[[u8; 32]]| {
        let mut text = String::from("pub const TRUSTED_KEYS: &[[u8; 32]] = &[\n");
        for k in keys {
            text += &format!("    {},\n", rust_array(k));
        }
        text + "];\n"
    };
    let v = vectors();
    let mut cases: Vec<(String, Vec<[u8; 32]>, &str)> = Vec::new();
    for h in FOURTEEN {
        cases.push((format!("{h} alone"), vec![hex(h)], "non-canonical key"));
        cases.push((format!("{h} beside the real key"), vec![strong(), hex(h)], "non-canonical key"));
    }
    for name in ["test", "other"] {
        let k = key_named(&v, name);
        cases.push((format!("test key {name}"), vec![strong(), k], "TEST key"));
    }
    cases.push(("the real key".into(), vec![strong()], ""));
    let dir = scratch("signer");
    std::fs::create_dir_all(&dir).unwrap();
    let files: Vec<std::path::PathBuf> = cases
        .iter()
        .enumerate()
        .map(|(i, (_, keys, _))| {
            let f = dir.join(format!("pins-{i}.rs"));
            std::fs::write(&f, pins(keys)).unwrap();
            f
        })
        .collect();
    // (one line per pins file: "refused <why>" or "keys <hex> ...")
    let code = "import importlib.util, sys, types\n\
                from pathlib import Path\n\
                spec = importlib.util.spec_from_file_location('sign_release', sys.argv[1])\n\
                m = importlib.util.module_from_spec(spec)\n\
                sys.modules['sign_release'] = m\n\
                spec.loader.exec_module(m)\n\
                for f in sys.argv[2:]:\n\
                \x20   cfg = types.SimpleNamespace(pins=Path(f), pins_format='rust', pins_names=('TRUSTED_KEYS',), field_keys=())\n\
                \x20   try:\n\
                \x20       print('keys', *(k.hex() for k in m.pinned_keys(cfg)))\n\
                \x20   except m.Refused as e:\n\
                \x20       print('refused', e)\n";
    let out = std::process::Command::new(python).args(["-I", "-c", code, script]).args(&files).output().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = String::from_utf8(out.stdout).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), cases.len(), "{text}");
    for ((what, _, why), line) in cases.iter().zip(&lines) {
        if why.is_empty() {
            assert_eq!(*line, format!("keys {}", update::hex(&strong())), "{what}");
        } else {
            assert!(line.starts_with("refused "), "{what}: {line}");
            assert!(line.contains(why) && line.contains("refused"), "{what}: {line}");
        }
    }
}

fn base64_decode(text: &str) -> Option<Vec<u8>> {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let text = text.trim_end_matches('=');
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in text.bytes() {
        let v = A.iter().position(|&a| a == c)? as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}
