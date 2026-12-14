use std::process::Command;

#[test]
fn clean_install_needs_a_package_for_each_model_but_can_export_offline() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_silvercraft"))
            .current_dir(dir)
            .env("HOME", dir)
            .env("APPDATA", dir)
            .env("XDG_CONFIG_HOME", dir)
            .args(args)
            .output()
            .unwrap()
    };
    for (command, model) in [
        ("scan-rps10m", "reflecta RPS 10M"),
        ("scan-epson-v850", "Epson Perfection V850 Pro"),
        ("scan-epson-print", "Epson Perfection V850 Pro"),
    ] {
        let output = run(&["--device", "synthetic:7", command, "unclaimed.tiff"]);
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success());
        assert!(
            error.contains(model) && error.contains("Install"),
            "{error}"
        );
        assert!(!dir.join("unclaimed.tiff").exists());
    }
    let output = run(&["scan-epson-print", "unclaimed.tiff", "--ppi", "600"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("scan-epson-print <new.tif>"));
    assert!(!dir.join("unclaimed.tiff").exists());
    let output = run(&["export-replay", "synthetic.tiff"]);
    assert!(output.status.success());
    assert!(dir.join("synthetic.tiff").is_file());
    assert!(
        !dir.join("Maierhofer-Technology/SilverCraft/drivers")
            .exists()
    );
    assert!(
        !dir.join("Library/Application Support/Maierhofer-Technology/SilverCraft/drivers")
            .exists()
    );
}
