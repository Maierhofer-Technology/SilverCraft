# Capture architecture

The desktop and CLI link the same Rust library. The MCP server is a stdio mode of the same executable. A client starts its own process with an existing export directory. The server lists scanner families, scans the current film gate to a new verified TIFF, moves the strip on an explicit directional request, and exports synthetic replay frames. It has no network listener.

| Component | Owned behavior |
| --- | --- |
| [scanner-interface](https://github.com/Maierhofer-Technology/scanner-interface) | Native USB enumeration via nusb, device descriptors, checked packed RGB16 sample buffers, frame-source contract, deterministic replay |
| [reflecta-rps10m](https://github.com/Maierhofer-Technology/reflecta-rps10m) | Passive discovery, guarded firmware and model identification, measured RGB16 capture, and directional strip transport |
| [epson-v850](https://github.com/Maierhofer-Technology/epson-v850) | Candidate identification and future transparency-unit acquisition |
| SilverCraft core | Candidate discovery, explicit capture provenance, TIFF encoding, sample comparison, and no-overwrite publication |
| Desktop / CLI / MCP | Interactive inspection and preview, shell automation, and tool discovery with structured results |

## Frame preservation

A frame is top-down, interleaved unsigned RGB16 in host memory. The replay has 384 × 256 pixels with an independent 16-bit signal in each channel. Preview inversion and 8-bit display conversion are transient. The TIFF writer records the source, dimensions and bit depth, reads the staged image back, compares the samples, and only then installs it at a new path. Classic TIFF suits the single-frame prototype. Revisit BigTIFF or strip streaming before batch work approaches its size limit.

A physical backend must establish the scanner's wire layout, transfer function, gain, exposure, transport direction, and any automatic calibration before the file can be described as raw. Record which settings are unknown. Carry additional channels and calibrated color information explicitly. Do not assign arbitrary DPI, a camera profile, or color space to a scanner. The first handoff is an uncorrected 16-bit TIFF. Linear DNG is a later interoperability experiment with a calibrated device and independent readers.

For bench comparisons, `silvercraft export-rgb16le 3600 2400 input.raw capture.tif` accepts an externally obtained 3600 × 2400 plane. Supply unsigned little-endian 16-bit R, G, B samples from top left in row order, tightly packed with no header, row padding, or trailer. The input must be a regular file of exactly `width × height × 6` bytes, up to 1 GiB. The TIFF description and JSON report identify the external source and its unknown scanner and processing history. The writer compares every decoded sample before creating the destination.

## Change a device crate

The main repository includes each crate as a Git subtree, with ordinary Cargo path dependencies. Contributors can build a single checkout, including CI on pull requests. The two device repositories use a sibling checkout named `scanner-interface` for standalone work. Each crate has its own Cargo.lock.

After merging a change into a canonical device repository, import its reviewed commit from a clean SilverCraft topic branch. Replace the example revision with the full accepted commit.

```sh
git remote add reflecta https://github.com/Maierhofer-Technology/reflecta-rps10m.git
git fetch reflecta main
git subtree merge --prefix=drivers/reflecta-rps10m <reviewed-commit>
cargo test --locked --manifest-path drivers/reflecta-rps10m/Cargo.toml
cargo test --locked
```

Record the canonical SHA in the integration pull request. The app repository's tree at that prefix should equal the canonical commit's tree after synchronization. Use the same procedure with the corresponding paths for the shared interface and Epson.


## On-demand driver packages

Proposed for a later release. The v0.1.0 app bundles the measured reflecta backend and Epson discovery. The capture workspace lists attached candidates and binds a selection to its current USB location. The driver checks the device identity again on each operation. Open TIFFs remain available while disconnected.

In the proposed scanner manager, select a detected unit or search by manufacturer and model. Show the matching driver, maintained version, platform support, download size, and capabilities. Distinguish **Installed**, **Available to install**, **Discovery only**, and **No compatible driver**. Only advertise capture, strip transport, fine positioning, manual focus, infrared, or feeder controls that the identified unit and loaded driver report.

A small signed catalog maps stable driver IDs to model match rules, supported firmware, protocol versions and signed packages for the current OS and CPU. Keep the Rust crates as independently testable backends. Ship a driver as a user-space helper process with a versioned local protocol. Pass image planes through a bounded file or binary channel and send device information, progress, and structured errors through the control channel. This lets the main app and installed backends update independently across Rust toolchains. [Rust ABI](https://doc.rust-lang.org/reference/items/external-blocks.html#abi)

Install only the selected package into the user's application-data directory. Verify the publisher signature, hash, and protocol compatibility before activating it. Keep the previous version until the replacement passes a startup check. Failed downloads, removal, and upgrades must leave archived TIFFs accessible. Offline inspection and installed drivers must work without the catalog service. Platform USB access is diagnosed separately, including the WinUSB binding on Windows and device-node permissions on Linux. [nusb platform support](https://docs.rs/nusb/0.2.9/nusb/#platform-support)
