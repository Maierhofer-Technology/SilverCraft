# SilverCraft

SilverCraft is a private Rust and egui workbench for preserving film from older slide and negative scanners. The first target is the reflecta RPS 10M, followed by the Epson Perfection V850 Pro. SilverCraft is a working name.

**Try it today:** open the workbench, inspect the attached scanner families, invert the synthetic negative in the preview, and export the original 16-bit RGB frame as TIFF. The sample values are verified after encoding. On the bench, the app recognizes the attached reflecta USB bridge. Acquiring film through that bridge is the first open milestone.

![SilverCraft workbench showing the detected USB bridge and a synthetic negative](docs/media/scan-workspace.png)

## Run locally

Install Rust with Cargo, rustfmt, and Clippy. CI pins its compiler in the setup action. Linux development packages are listed in the CI guide. The initial prototype uses all three driver crates from this checkout. On Linux the window runs under X11 or XWayland.

```sh
cargo run --locked
cargo run --locked -- list-devices
cargo run --locked -- export-replay sample.tif
```

For a separately acquired, tightly packed 16-bit RGB plane, the bench CLI also accepts `silvercraft export-rgb16le <width> <height> <input.raw> <new.tif>`. The resulting TIFF records its external origin. See the [frame contract](docs/architecture.md).

The replay TIFF contains an uncorrected synthetic frame. The desktop preview can display an inversion without altering the exported samples. A LightCraft 0.13.0 smoke test imported the TIFF, changed exposure, and exported a 384 × 256 image. On a physical Kodak Gold 200 strip, SilverCraft also preserved every one of the 25,772,589 channel values from a SilverFast reference scan. LightCraft opened and developed the result. [Physical bench record](docs/bench/2026-12-03.md)

## Native MCP

Use the same binary as an MCP stdio server. Pick an existing directory for exports and set absolute paths in your client's configuration. A packaged macOS executable lives at `SilverCraft.app/Contents/MacOS/silvercraft`.

```json
{
  "mcpServers": {
    "silvercraft": {
      "command": "/absolute/path/to/silvercraft",
      "args": ["mcp", "--output-dir", "/absolute/path/to/captures"]
    }
  }
}
```

`list_devices` lists matching USB families and capture availability. `export_replay` accepts a single filename such as `{"filename":"frame-001.tif"}` and returns the dimensions and verified sample count. Each export needs a new filename.

## Join the project

Have a film scanner, a negative converter, or an ARM machine? A reproducible device observation or a second-reader TIFF test will help establish what works. Choose an issue with the **help wanted** label or propose a focused hardware test. Private collaborators can participate now. Public contributions open with the first public preview. [Contributor guide](CONTRIBUTING.md) · [First milestone](https://github.com/Maierhofer-Technology/SilverCraft/milestone/1) · [Support the project on Ko-fi](https://ko-fi.com/maierhofertechnology)

[Roadmap](ROADMAP.md) · [Architecture and driver repositories](docs/architecture.md) · [Builds and reviews](docs/ci.md) · [Name and clean-room research](docs/research.md) · [Apache License 2.0](LICENSE)
