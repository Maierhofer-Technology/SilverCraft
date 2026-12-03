use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

use serde_json::Value;
use tiff::{
    ColorType,
    decoder::{Decoder, DecodingResult},
    tags::Tag,
};

fn export(width: &str, height: &str, input: &Path, output: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_silvercraft"))
        .args(["export-rgb16le", width, height])
        .arg(input)
        .arg(output)
        .output()
        .unwrap()
}

#[test]
fn cli_preserves_external_plane_samples_and_provenance() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("bench.raw");
    let output = dir.path().join("bench.tif");
    // Cross multiple input read boundaries, with different channel and row values.
    let samples: Vec<u16> = (0..257 * 67 * 3u32)
        .map(|index| (index.wrapping_mul(0x5a31) ^ (index >> 5)) as u16)
        .collect();
    fs::write(
        &input,
        samples
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect::<Vec<_>>(),
    )
    .unwrap();

    let result = export("257", "67", &input, &output);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["source"], "external-rgb16le");
    assert_eq!(report["verified_rgb_samples"], samples.len());
    let mut image = Decoder::new(fs::File::open(&output).unwrap()).unwrap();
    assert_eq!(image.dimensions().unwrap(), (257, 67));
    assert_eq!(image.colortype().unwrap(), ColorType::RGB(16));
    let description = image.get_tag_ascii_string(Tag::ImageDescription).unwrap();
    assert_eq!(description, report["provenance"].as_str().unwrap());
    assert!(description.contains("Scanner and prior processing are unknown"));
    assert!(
        matches!(image.read_image().unwrap(), DecodingResult::U16(values) if values == samples)
    );
    drop(image);
    let before = fs::read(&output).unwrap();
    assert!(!export("257", "67", &input, &output).status.success());
    assert_eq!(fs::read(&output).unwrap(), before);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[test]
fn cli_rejects_malformed_sizes_without_creating_output() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("bench.raw");
    let output = dir.path().join("bench.tif");
    for (width, height, input_length) in [
        ("0", "1", 0),
        ("-1", "1", 6),
        ("1", "invalid", 6),
        ("1", "1", 5),
        ("1", "1", 7),
        ("4294967295", "4294967295", 6),
        ("20000", "10000", 6),
    ] {
        fs::write(&input, vec![0; input_length]).unwrap();
        let result = export(width, height, &input, &output);
        assert!(
            !result.status.success(),
            "{width} x {height}, {input_length} bytes"
        );
        assert!(!output.exists());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}

#[test]
fn scan_rejects_existing_output_before_opening_usb() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("existing.tif");
    std::fs::write(&target, b"preserve").unwrap();
    let error = silvercraft::scan_rps10m(&target).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(std::fs::read(target).unwrap(), b"preserve");
}

#[test]
fn viewer_reads_all_archival_samples() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("view.tif");
    silvercraft::export_replay(&target).unwrap();
    assert_eq!(
        silvercraft::open_rgb16_tiff(&target).unwrap(),
        scanner_interface::replay_frame()
    );
}
