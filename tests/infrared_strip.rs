//! Exercise the real strip pipeline against a local, synthetic protocol 1 worker.
//! The test never calls USB discovery or opens the user's package store.
#![cfg(unix)]

use reflecta_rps10m::controls;
use serde_json::json;
use sha2::{Digest, Sha256};
use silvercraft::{
    ScanOptions, ScannerCandidate, ScannerSelection,
    driver_packages::{Driver, Package, Store},
    recipes::read_tiff_request,
    series::{Control, FilmCheck, Plan, Stop, scan_strip},
};
use std::{fmt::Write as _, fs, path::Path};

// Each case installs and immediately launches a new executable. A concurrent
// fork in the same test process can briefly hold another case's writable file
// descriptor before exec, causing ETXTBSY on Linux. Serialize only these
// fixtures. Keep every worker request and the no-replay assertions unchanged.
static WORKER_FIXTURE: std::sync::Mutex<()> = std::sync::Mutex::new(());

const WIDTH: usize = 1775;
const HEIGHT: usize = 1196;
const PIXELS: usize = WIDTH * HEIGHT;

// Only serve static replies from this test's temporary store. Log even an
// unexpected request before failing so retries and motion cannot go unnoticed.
const WORKER: &str = r#"#!/bin/sh
set -eu
cd "${0%/*}/../.."
case "${1-}" in
    --protocol) echo 1; exit ;;
    --version) echo 0.2.0+synthetic; exit ;;
    --capture-controls) exec /bin/cat controls.json ;;
    --infrared-controls) exec /bin/cat infrared.json ;;
    '') ;;
    *) exit 2 ;;
esac
IFS= read -r request
printf '%s\n' "$request" >> requests.jsonl
index=0
if test -f advanced; then index=1; fi
case "$request" in
    *'"command":"identify"'*) echo '{"result":"identity","firmware":"1.70"}' ;;
    *'"command":"status"'*) printf '{"result":"status","raw":[0,0,%s,0,30,0,13,1]}\n' "$index" ;;
    *'"command":"capture_infrared_strip"'*) exec /bin/cat "synthetic-$index.bin" ;;
    *'"command":"advance_from","expected_index":0}'*)
        test "$index" = 0
        test -f verified-first
        test -s "synthetic/Synthetic - 001.tiff"
        test ! -e "synthetic/Synthetic - 002.tiff"
        : > advanced
        echo '{"result":"motion","before":[0,0,0,0,30,0,13,1],"after":[0,0,1,0,30,0,13,1],"confirmed":true}' ;;
    *) exit 3 ;;
esac
"#;

fn synthetic_scanner(root: &Path, location: &str) -> ScannerSelection {
    connect_with_profile(
        root,
        location,
        &serde_json::to_vec(&controls::infrared_capabilities()).unwrap(),
    )
}

fn connect_with_profile(root: &Path, location: &str, profile: &[u8]) -> ScannerSelection {
    let driver = Driver::ReflectaRps10m;
    let source = root.join("silvercraft-reflecta-rps10m");
    fs::write(&source, WORKER).unwrap();
    fs::write(
        root.join("controls.json"),
        serde_json::to_vec(&controls::capabilities()).unwrap(),
    )
    .unwrap();
    fs::write(root.join("infrared.json"), profile).unwrap();
    let mut sha256 = String::new();
    for byte in Sha256::digest(WORKER.as_bytes()) {
        write!(sha256, "{byte:02x}").unwrap();
    }
    let worker = Store::for_driver(root, driver)
        .install_local(
            &source,
            Package {
                version: "0.2.0+synthetic".into(),
                size: WORKER.len() as u64,
                sha256,
            },
        )
        .unwrap();
    let candidate = ScannerCandidate {
        family: "Synthetic strip",
        usb_id: driver.usb_id().into(),
        product_name: None,
        location: location.into(),
        capture_available: true,
        capture_requires_identification: true,
    };
    ScannerSelection::connect_packaged(&candidate, worker).unwrap()
}

fn reply(root: &Path, rgb: &[u16], infrared: Option<&[u16]>, index: u8, after_index: u8) {
    let reading = json!({"minimum":1,"maximum":30,"current":1,"relative_index":index});
    let after = json!({"minimum":1,"maximum":30,"current":0,"relative_index":after_index});
    let mut header = json!({
        "result":"capture", "width":WIDTH, "height":HEIGHT, "dpi":1250,
        "focus":{"requested":1,"before_scan":reading,"after_scan":{"Ok":after}}
    });
    if infrared.is_some() {
        header["infrared_samples"] = json!(PIXELS);
    }
    let mut bytes = serde_json::to_vec(&header).unwrap();
    bytes.push(b'\n');
    bytes.reserve(PIXELS * 8);
    for value in rgb.iter().chain(infrared.unwrap_or_default()) {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    fs::write(root.join(format!("synthetic-{index}.bin")), bytes).unwrap();
    fs::write(root.join("requests.jsonl"), "").unwrap();
}

fn commands(root: &Path) -> Vec<String> {
    let requests = fs::read_to_string(root.join("requests.jsonl")).unwrap();
    requests
        .lines()
        .map(|line| {
            let request: serde_json::Value = serde_json::from_str(line).unwrap();
            request["operation"]["command"].as_str().unwrap().to_owned()
        })
        .filter(|name| name != "status")
        .collect()
}

fn plan(folder: &Path) -> Plan<'_> {
    Plan {
        folder,
        prefix: "Synthetic",
        first_number: 1,
        focus: Some(1),
        options: ScanOptions {
            infrared: true,
            ..Default::default()
        },
    }
}

fn synthetic_frame() -> (Vec<u16>, Vec<u16>) {
    // Two clear eight-pixel borders around a textured, already aligned frame.
    let mut rgb = [26_000u16, 11_000, 6_000].repeat(PIXELS);
    for (y, row) in rgb
        .as_chunks_mut::<{ WIDTH * 3 }>()
        .0
        .iter_mut()
        .enumerate()
    {
        for pixel in row[24..(WIDTH - 8) * 3].as_chunks_mut::<3>().0 {
            pixel.copy_from_slice(&[8000 + (y % 100) as u16 * 100, 3000, 2100]);
        }
    }
    let ir: Vec<_> = (0..PIXELS).map(|i| (i as u16).wrapping_mul(257)).collect();
    (rgb, ir)
}

fn assert_archive(path: &Path, rgb: &[u16], ir: &[u16]) {
    let request = read_tiff_request(path).unwrap();
    assert!(request.native_infrared());
    assert_eq!(request.strip_focus, Some(1));
    let frame = silvercraft::open_rgb16_tiff(path).unwrap();
    assert_eq!((frame.width(), frame.height()), (1775, 1196));
    assert!(frame.samples() == rgb);
    assert!(frame.infrared_samples() == Some(ir));
    assert!(frame.infrared_requires_alignment());
    assert!(silvercraft::is_synthetic_tiff(path));
}

#[test]
fn requested_infrared_must_be_complete_before_save_or_advance() {
    let _fixture = WORKER_FIXTURE.lock().unwrap_or_else(|e| e.into_inner());
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let folder = root.join("synthetic");
    fs::create_dir(&folder).unwrap();
    let scanner = synthetic_scanner(root, "synthetic:7");
    assert!(scanner.supports_infrared());
    let (rgb, ir) = synthetic_frame();
    // Missing IR, truncated IR, and a changed index during capture.
    for (plane, after) in [(None, 0), (Some(&ir[..PIXELS - 1]), 0), (Some(&ir[..]), 1)] {
        reply(root, &rgb, plane, 0, after);
        let control = Control::new(Some(2));
        let outcome = scan_strip(&scanner, plan(&folder), &control, || {}).unwrap();
        assert!(matches!(outcome.stop, Some(Stop::Failed(_))));
        assert_eq!(control.completed(), 0);
        assert!(outcome.last_saved.is_none());
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
        assert_eq!(commands(root), ["capture_infrared_strip"]);
    }

    reply(root, &rgb, Some(&ir), 0, 0);
    let control = Control::new(Some(1));
    let outcome = scan_strip(&scanner, plan(&folder), &control, || {}).unwrap();
    assert!(outcome.stop.is_none(), "{outcome:?}");
    assert_eq!(control.completed(), 1);
    assert_eq!(commands(root), ["capture_infrared_strip"]);
    let (path, number) = outcome.last_saved.unwrap();
    assert_eq!(number, 1);
    assert_archive(&path, &rgb, &ir);
}

#[test]
fn two_infrared_frames_require_a_verified_first_archive_before_the_only_advance() {
    let _fixture = WORKER_FIXTURE.lock().unwrap_or_else(|e| e.into_inner());
    let (rgb, ir) = synthetic_frame();
    let mut second_rgb = rgb.clone();
    second_rgb[PIXELS] ^= 1;
    let mut second_ir = ir.clone();
    second_ir.reverse();
    for complete in [true, false] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let folder = root.join("synthetic");
        fs::create_dir(&folder).unwrap();
        let scanner = synthetic_scanner(root, "synthetic:8");
        reply(root, &rgb, Some(&ir), 0, 0);
        reply(
            root,
            &second_rgb,
            complete.then_some(second_ir.as_slice()),
            1,
            1,
        );
        let first = folder.join("Synthetic - 001.tiff");
        let second = folder.join("Synthetic - 002.tiff");
        let verified = root.join("verified-first");
        let control = Control::new(Some(2));
        let outcome = scan_strip(&scanner, plan(&folder), &control, || {
            if control.completed() == 1 && !verified.exists() {
                assert_eq!(commands(root), ["capture_infrared_strip"]);
                assert_archive(&first, &rgb, &ir);
                // The worker refuses to acknowledge any advance before this check.
                fs::write(&verified, b"verified").unwrap();
            }
        })
        .unwrap();
        assert_eq!(
            commands(root),
            [
                "capture_infrared_strip",
                "advance_from",
                "capture_infrared_strip"
            ]
        );
        assert_archive(&first, &rgb, &ir);
        if complete {
            assert!(outcome.stop.is_none(), "{outcome:?}");
            assert_eq!(control.completed(), 2);
            assert_archive(&second, &second_rgb, &second_ir);
            assert_eq!(outcome.last_saved, Some((second, 2)));
        } else {
            assert!(matches!(outcome.stop, Some(Stop::Failed(_))));
            assert_eq!(control.completed(), 1);
            assert_eq!(outcome.last_saved, Some((first, 1)));
            assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
            assert!(!second.exists());
        }
    }
}

#[test]
fn clear_film_after_an_ir_frame_preserves_the_archive_and_stops_transport() {
    let _fixture = WORKER_FIXTURE.lock().unwrap_or_else(|e| e.into_inner());
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let folder = root.join("synthetic");
    fs::create_dir(&folder).unwrap();
    let scanner = synthetic_scanner(root, "synthetic:11");
    let (rgb, ir) = synthetic_frame();
    reply(root, &rgb, Some(&ir), 0, 0);
    let clear = [26_000u16, 11_000, 6_000].repeat(PIXELS);
    reply(root, &clear, Some(&ir), 1, 1);
    let first = folder.join("Synthetic - 001.tiff");
    let verified = root.join("verified-first");
    let control = Control::new(None);
    let outcome = scan_strip(&scanner, plan(&folder), &control, || {
        if control.completed() == 1 && !verified.exists() {
            assert_archive(&first, &rgb, &ir);
            fs::write(&verified, b"verified").unwrap();
        }
    })
    .unwrap();
    assert!(
        matches!(
            outcome.stop,
            Some(Stop::CheckFilm(FilmCheck::ClearFilm { index: 1 }))
        ),
        "{outcome:?}"
    );
    assert_eq!(
        serde_json::to_value(&outcome.stop).unwrap(),
        json!({"check_film":{"reason":"clear_film","index":1}})
    );
    assert_eq!(
        commands(root),
        [
            "capture_infrared_strip",
            "advance_from",
            "capture_infrared_strip"
        ]
    );
    assert_eq!(control.completed(), 1);
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
    assert_archive(&first, &rgb, &ir);
    assert_eq!(outcome.last_saved, Some((first, 1)));
}

#[test]
fn unknown_ir_controls_preserve_rgb_but_never_downgrade_an_ir_request() {
    let _fixture = WORKER_FIXTURE.lock().unwrap_or_else(|e| e.into_inner());
    for profile in [b"".as_slice(), br#"{"future":true}"#] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let scanner = connect_with_profile(root, "synthetic:9", profile);
        assert!(scanner.supports_series());
        assert!(!scanner.supports_infrared());
        let rgb = scanner.recipe(ScanOptions::default(), None).unwrap();
        assert!(!rgb.native_infrared());
        let control = Control::new(Some(2));
        let error = scan_strip(&scanner, plan(root), &control, || {}).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::Unsupported);
        assert_eq!(commands(root), ["identify"]);
        assert_eq!(control.completed(), 0);
    }
}

#[test]
fn stop_during_registration_prevents_the_first_capture() {
    let _fixture = WORKER_FIXTURE.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let scanner = synthetic_scanner(root, "synthetic:10");
    let control = Control::new(Some(2));
    let outcome = scan_strip(&scanner, plan(root), &control, || control.request_stop()).unwrap();
    assert!(matches!(outcome.stop, Some(Stop::Cancelled)));
    assert_eq!(commands(root), ["identify"]);
    assert_eq!(control.completed(), 0);
    assert!(outcome.last_saved.is_none());
}
