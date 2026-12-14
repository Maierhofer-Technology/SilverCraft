use serde_json::Value;
use silvercraft::{
    open_rgb16_tiff,
    repair::{Brush, Recipe, sidecar_path},
};
use std::{
    fs::{self, File},
    path::Path,
    process::{Command, Output},
};
use tiff::{
    encoder::{TiffEncoder, colortype},
    tags::Tag,
};

fn run(folder: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_silvercraft"))
        .current_dir(folder)
        .args(args)
        .output()
        .unwrap()
}

fn report(output: Output) -> Value {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn cli_pairs_and_repairs_synthetic_film_without_modifying_inputs() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let path = dir.join("synthetic.tiff");
    let mut writer = TiffEncoder::new(File::create(&path).unwrap()).unwrap();
    let mut primary = writer.new_image::<colortype::RGB16>(9, 9).unwrap();
    primary
        .encoder()
        .write_tag(Tag::ImageDescription, "Synthetic dust and scratch test")
        .unwrap();
    let clean = [42, 12345, 65432].repeat(81);
    let mut rgb = clean.clone();
    rgb[120..123].fill(0);
    primary.write_data(&rgb).unwrap();
    let mut ir = [255; 81];
    ir[40] = 0;
    writer.write_image::<colortype::Gray8>(9, 9, &ir).unwrap();
    drop(writer);
    let original = fs::read(&path).unwrap();
    let pair = report(run(
        dir,
        &[
            "pair-infrared",
            "synthetic.tiff",
            "synthetic.tiff",
            "paired.tiff",
        ],
    ));
    assert_eq!(pair["source"], "synthetic-paired-rgbi16");
    assert_eq!(pair["verified_ir_samples"], 81);

    let paired = dir.join("paired.tiff");
    let archive = fs::read(&paired).unwrap();
    let auto = report(run(
        dir,
        &[
            "export-repaired",
            "paired.tiff",
            "auto.tiff",
            "--auto-ir",
            "50",
        ],
    ));
    assert_eq!(auto["source"], "synthetic-repaired-rgb16");
    assert_eq!(auto["verified_rgb_samples"], 243);
    assert!(auto.get("verified_ir_samples").is_none());
    assert_eq!(
        open_rgb16_tiff(&dir.join("auto.tiff")).unwrap().samples(),
        clean
    );
    assert!(!sidecar_path(&paired).exists());

    let frame = open_rgb16_tiff(&path).unwrap();
    let mut edits = Recipe::default();
    edits.stroke(Brush::Heal, 1, vec![[4, 4]]).unwrap();
    edits.save(&path, &frame).unwrap();
    report(run(
        dir,
        &["export-repaired", "synthetic.tiff", "manual.tiff"],
    ));
    assert_eq!(
        open_rgb16_tiff(&dir.join("manual.tiff")).unwrap().samples(),
        clean
    );
    assert_eq!(fs::read(path).unwrap(), original);
    assert_eq!(fs::read(paired).unwrap(), archive);
}

#[test]
fn cli_rejects_missing_edits_unregistered_ir_and_invalid_sensitivity() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    silvercraft::export_replay(&dir.join("rgb.tiff")).unwrap();
    for options in [
        &[][..],
        &["--auto-ir", "50"],
        &["--auto-ir", "0"],
        &["--auto-ir", "101"],
        &["--auto-ir"],
        &["--unknown"],
    ] {
        let mut args = vec!["export-repaired", "rgb.tiff", "output.tiff"];
        args.extend_from_slice(options);
        let failed = run(dir, &args);
        assert!(!failed.status.success());
        assert!(failed.stdout.is_empty());
        assert!(!failed.stderr.is_empty());
        assert!(!dir.join("output.tiff").exists());
    }
}
