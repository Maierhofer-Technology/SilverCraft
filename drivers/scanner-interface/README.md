# Scanner interface

This Rust crate connects the SilverCraft desktop app and MCP server to film scanner backends. It runs on macOS, Windows, and Linux. It exposes the inventory, a frame contract, and a synthetic acquisition source.

- `list_usb_devices()` reads cached USB metadata with [nusb](https://docs.rs/nusb/). The bus and address identify the current connection. Product strings are optional.
- `FrameSource::capture()` returns one complete `RawFrame`. The current implementation is `ReplaySource`. Capture settings and ownership of the physical scanner belong in each model backend.
- `RawFrame` owns the original interleaved RGB values in top-to-bottom row order. Its constructor checks dimensions and sample counts. `from_le_rgb16` also checks the exact byte count and decodes each 16-bit value explicitly. `with_infrared` attaches a separate 16-bit infrared plane with one sample per RGB pixel. The acquisition source establishes that both planes share the same pixel grid and orientation.
- `replay_frame()` produces a deterministic 384 × 256 negative-film test target. Its orange-mask ramps and eight density steps exercise orientation, channel order, and low bits. The target carries no measured film data or device calibration.

Run `cargo test --locked --all-targets` and `cargo clippy --locked --all-targets -- -D warnings`. Fetch dependencies once with `cargo fetch --locked` to repeat these checks with `--offline`.

Contributions can add independently observed frame fixtures, compatibility reports, and tests for channels and dimensions. Synthetic fixtures should include expected sample values and a short description of their origin.
