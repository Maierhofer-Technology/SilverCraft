# SilverCraft

SilverCraft is a private Rust and egui workbench for preserving film from older slide and negative scanners. The first target is the reflecta RPS 10M, followed by the Epson Perfection V850 Pro. SilverCraft is a working name.

SilverCraft 0.1.0 scans the current film gate on the bench-tested reflecta RPS 10M at 1250 ppi. In **Capture**, choose **Scan frame…** to save an uncorrected 16-bit RGB TIFF. The **Position & focus** workspace offers whole-frame transport, fine positioning, and manual focus. Check the gate between steps, especially near a strip end. **Open TIFFs…** opens multiple captures. Select a frame by name and choose **Inspect → Positive proof** to preview a negative as a positive. **Export** saves the archival TIFF with its original samples.

![The offline Capture workspace with the floating ribbon, Ko-fi and New issue actions, and a synthetic film frame](docs/media/scan-workspace.png)

## Run locally

Install Rust with Cargo, rustfmt, and Clippy. CI pins its compiler in the setup action. Linux development packages are listed in the CI guide. The initial prototype uses all three driver crates from this checkout. On Linux the window runs under X11 or XWayland.

```sh
cargo run --locked
cargo run --locked -- list-devices
cargo run --locked -- export-replay sample.tif
cargo run --locked -- scan-rps10m frame-01.tif
cargo run --locked -- view frame-01.tif
```

`silvercraft film-status-rps10m` reads the eight-byte hardware status without moving film. `silvercraft move-rps10m next` requests one movement toward the next frame. Exposed frame numbering and transport distance depend on loading and strip position. Capture and movement are explicit, separate operations.

Start a hardware session from **Capture**. Refresh the device list, select the intended scanner, then choose **Connect**. Available controls follow the verified driver profile. A disconnected workstation can still open and inspect TIFFs. The CLI accepts `--device <location>` before a scanner command. MCP tools accept the optional `location` returned by `list_devices`. Use `inspect_scanner` to verify a single source.

For manual focus, open **Position & focus** or run `silvercraft scan-rps10m frame-01.tif --focus 15`. The loaded bench unit accepts positions 1 through 30. A manual scan sets the chosen position before acquisition and records the focus readback. Fine positioning uses `silvercraft nudge-rps10m next 1` or `previous`. Each motor step is nominally 0.106 mm. Check the visible border in a scan to measure its optical effect. Select a step count for one request to correct a larger offset.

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

`list_devices` lists matching USB families. `scan_current_frame` writes the current gate to a new TIFF. `move_film` takes a `direction` of `next` or `previous` and returns the status readings before and after the movement. `export_replay` accepts a single filename such as `{"filename":"frame-001.tif"}` and returns the dimensions and verified sample count. Each export needs a new filename.

## Join the project

Have a film scanner, a negative converter, or an ARM machine? A reproducible device observation or a second-reader TIFF test will help establish what works. Choose an issue with the **help wanted** label or propose a focused hardware test. Private collaborators can participate now. Public contributions open with the first public preview. [Contributor guide](CONTRIBUTING.md) · [First milestone](https://github.com/Maierhofer-Technology/SilverCraft/milestone/1) · [Support the project on Ko-fi](https://ko-fi.com/maierhofertechnology)

[Design guide](DESIGN.md) · [Next session](TODO.md) · [Roadmap](ROADMAP.md) · [Architecture and driver repositories](docs/architecture.md) · [Builds and reviews](docs/ci.md) · [Name and clean-room research](docs/research.md) · [Apache License 2.0](LICENSE)
