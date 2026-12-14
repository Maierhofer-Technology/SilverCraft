# Scanner interface

This Rust crate connects the SilverCraft desktop app and MCP server to film scanner backends. It runs on macOS, Windows, and Linux. It exposes the inventory, a frame contract, and a synthetic acquisition source.

- `list_usb_devices()` reads cached USB metadata with [nusb](https://docs.rs/nusb/). The bus and address identify the current connection. Product strings are optional.
- `FrameSource::capture()` returns one complete `RawFrame`. The current implementation is `ReplaySource`. Capture settings and ownership of the physical scanner belong in each model backend.
- `RawFrame` owns the original interleaved RGB values in top-to-bottom row order. Its constructor checks dimensions and sample counts. `from_le_rgb16` also checks the exact byte count and decodes each 16-bit value explicitly. An optional infrared plane holds one 16-bit sample per pixel in the same row order.
- Use `with_infrared(samples)` for native scanner data. Equal dimensions alone cannot establish optical alignment. Check `infrared_requires_alignment()` before using infrared to locate defects in RGB. Use `with_registered_infrared(samples)` only when the caller has confirmed registration.
- Both methods replace any previous infrared plane and its registration status. They check the sample count and preserve the original values. `infrared_samples()` returns the supplied samples or `None`. Frames without infrared and frames with explicitly registered infrared both return `false` from `infrared_requires_alignment()`.
- `replay_frame()` produces a deterministic 384 × 256 negative-film test target. Its orange-mask ramps and eight density steps exercise orientation, channel order, and low bits. The target carries no measured film data or device calibration.

Run `cargo test --locked --all-targets` and `cargo clippy --locked --all-targets -- -D warnings`. Fetch dependencies once with `cargo fetch --locked` to repeat these checks with `--offline`.

Contributions can add independently observed frame fixtures, compatibility reports, and tests for channels and dimensions. Synthetic fixtures should include expected sample values and a short description of their origin.
