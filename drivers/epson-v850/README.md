# Epson Perfection V850 Pro

This Rust backend discovers candidates for the Epson Perfection V800, V850 Pro, and GT-X980 family. These models share the `04b8:0151` USB pair. The app needs an independently verified identity exchange before it can distinguish a particular scanner. Film capture and transparency-unit control are pending. [SANE hardware catalog](https://www.sane-project.org/sane-mfgs.html)

Place the shared crate in a sibling directory named `scanner-interface`. Run the following in this checkout:

```sh
cargo test --locked --all-targets
cargo clippy --locked --all-targets -- -D warnings
cargo run --locked --example discover
```

Discovery reads the operating system's inventory and reports family candidates. No Epson candidate was present in the December 3, 2026 Intel macOS bench check. The next bench test requires the V850 connected by USB. Record descriptors and compare independently observed model and source queries with the physical model label and installed transparency unit. [Epson V800/V850 operating guide](https://files.support.epson.com/docid/cpd4/cpd41530/helpcontents.html)

Contributions can include device-detection reports, source-selection observations, and synthetic row-layout fixtures. Remove serial numbers and personal image data before sharing evidence.
