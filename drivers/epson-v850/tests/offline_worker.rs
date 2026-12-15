//! Exercise the real protocol 1 executable with offline arguments only.
#![cfg(feature = "device")]

use epson_v850::controls::{self, Settings, Source};
use serde_json::{Value, json};
use std::process::{Command, Stdio};

fn worker(args: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_silvercraft-epson-v850"))
        .args(args)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn report(args: &[&str]) -> Value {
    serde_json::from_str(&worker(args)).unwrap()
}

#[test]
fn protocol_and_every_published_capture_preset_match_the_host() {
    assert_eq!(worker(&["--version"]), env!("CARGO_PKG_VERSION"));
    assert_eq!(worker(&["--protocol"]), "1");
    assert_eq!(
        report(&["--capabilities"]),
        json!({
            "driver": "epson-v850", "offline_planning": true,
            "capture_verified": false, "infrared_verified": false,
            "holder_rgb16_ppi": [300, 150, 600, 1200, 2400, 3200, 4800, 6400],
            "reflective_rgb16_ppi": [300]
        })
    );

    let controls = report(&["--capture-controls"]);
    assert_eq!(controls, json!(controls::capabilities()));
    assert_eq!(controls["selectable"], json!(["source", "resolution_ppi"]));
    assert_eq!(
        controls["defaults"],
        json!({
            "resolution_ppi": 300, "source": "dry_holder",
            "channels": "interleaved_rgb", "bits_per_channel": 16
        })
    );

    // Independent fixtures keep a coordinated change to the host and worker
    // from silently changing the geometry or block size of a published field.
    let presets = [
        (300, "standard", 543, 1264, 832, 1016, 13),
        (150, "standard", 272, 632, 416, 508, 26),
        (600, "standard", 1086, 2528, 1664, 2032, 6),
        (1200, "standard", 2172, 5056, 3328, 4064, 3),
        (2400, "standard", 4344, 10112, 6656, 8128, 1),
        (3200, "center_35mm", 7936, 17376, 4608, 3072, 2),
        (4800, "center_35mm", 11904, 26064, 6912, 4608, 1),
        (6400, "center_35mm", 15872, 34752, 9216, 6144, 1),
        (300, "reflective_print", 0, 0, 1344, 1952, 8),
    ];
    let holder = controls["profiles"].as_array().unwrap();
    let print = controls["reflective_profiles"].as_array().unwrap();
    assert_eq!((holder.len(), print.len()), (8, 1));
    for (profile, (resolution_ppi, field, x, y, width, height, rows)) in
        holder.iter().chain(print).zip(presets)
    {
        let source = if field == "reflective_print" {
            Source::Reflective
        } else {
            Source::DryHolder
        };
        let request = Settings {
            source,
            resolution_ppi,
            ..Settings::default()
        };
        assert_eq!(*profile, json!(request.profile().unwrap()));
        assert_eq!(
            *profile,
            json!({
                "resolution_ppi": resolution_ppi, "field": field, "rows_per_block": rows,
                "geometry": {"x": x, "y": y, "width": width, "height": height}
            })
        );
    }
}

#[test]
fn holder_overview_is_optional_and_independent_of_existing_crop_settings() {
    let report = report(&["--holder-overview-controls"]);
    assert_eq!(report, json!(controls::holder_overview_profiles()));
    assert_eq!(
        report,
        json!([{
            "resolution_ppi": 150, "field": "overview", "rows_per_block": 12,
            "geometry": {"x": 0, "y": 0, "width": 880, "height": 1455}
        }, {
            "resolution_ppi": 300, "field": "overview", "rows_per_block": 6,
            "geometry": {"x": 0, "y": 0, "width": 1760, "height": 2910}
        }])
    );
    let operation = epson_v850::worker::Command::CaptureHolderOverview {
        resolution_ppi: 150,
    };
    assert_eq!(
        json!(operation),
        json!({"command":"capture_holder_overview","resolution_ppi":150})
    );
    for p in controls::holder_overview_profiles() {
        assert_eq!(p.field, epson_v850::HolderField::Overview);
        assert!(!controls::capabilities().profiles.contains(&p));
        assert_ne!(
            p.geometry,
            epson_v850::holder_geometry(p.resolution_ppi).unwrap()
        );
    }
}

#[test]
fn planning_an_infrared_crop_does_not_authorize_capture() {
    assert_eq!(
        report(&[
            "--plan",
            "fluid-mount",
            "negative",
            "29100",
            "38500",
            "60000",
            "66000",
            "2400",
            "rgb-ir16",
        ]),
        json!({
            "x": 2749, "y": 3637, "width": 5670, "height": 6238,
            "unpacked_bytes": 282_955_680, "capture_verified": false
        })
    );
}
