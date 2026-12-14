# Capture architecture

The desktop and CLI link the same Rust library. The MCP server is a stdio mode of the same executable. A client starts its own process with an existing export directory. The server lists scanner families, scans the current film gate to a new verified TIFF, moves the strip on an explicit directional request, and exports synthetic replay frames. It has no network listener.

| Component | Owned behavior |
| --- | --- |
| [scanner-interface](https://github.com/Maierhofer-Technology/scanner-interface) | Native USB enumeration via nusb, device descriptors, checked packed RGB16 sample buffers, frame-source contract, deterministic replay |
| [reflecta-rps10m](https://github.com/Maierhofer-Technology/reflecta-rps10m) | Passive discovery, guarded firmware and model identification, measured RGB16 capture, and directional strip transport |
| [epson-v850](https://github.com/Maierhofer-Technology/epson-v850) | Model and firmware identification, capture planning, and measured RGB16 dry-holder acquisition |
| SilverCraft core | Candidate discovery, explicit capture provenance, TIFF encoding, sample comparison, and no-overwrite publication |
| Desktop / CLI / MCP | Interactive inspection and preview, shell automation, and tool discovery with structured results |

## Frame preservation

A frame is top-down, interleaved unsigned RGB16 in host memory. The replay has 384 × 256 pixels with an independent 16-bit signal in each channel. Preview inversion and 8-bit display conversion are transient. The TIFF writer records the source, dimensions and bit depth, reads the staged image back, compares the samples, and only then installs it at a new path. Classic TIFF suits the single-frame prototype. Revisit BigTIFF or strip streaming before batch work approaches its size limit.

A physical backend must establish the scanner's wire layout, transfer function, gain, exposure, transport direction, and any automatic calibration before the file can be described as raw. Record which settings are unknown. Carry additional channels and calibrated color information explicitly. Do not assign arbitrary DPI, a camera profile, or color space to a scanner. The first handoff is an uncorrected 16-bit TIFF. Linear DNG is a later interoperability experiment with a calibrated device and independent readers.

For bench comparisons, `silvercraft export-rgb16le 3600 2400 input.raw capture.tif` accepts an externally obtained 3600 × 2400 plane. Supply unsigned little-endian 16-bit R, G, B samples from top left in row order, tightly packed with no header, row padding, or trailer. The input must be a regular file of exactly `width × height × 6` bytes, up to 1 GiB. The TIFF description and JSON report identify the external source and its unknown scanner and processing history. The writer compares every decoded sample before creating the destination.

Use `silvercraft export-rgbi16le <width> <height> <rgb.raw> <ir.raw> <new.tif>` for a registered RGB and infrared pair. The RGB file has the same layout as above. The infrared file contains one unsigned little-endian 16-bit sample per pixel in the same orientation and crop, with no row padding. The TIFF stores RGB16 first and an explicitly labeled Gray16 infrared image second. The writer verifies both planes sample for sample. The app displays the RGB image and keeps the original TIFF, including IR, when copying it. The two planes can total up to 1 GiB of decoded payload. Native reflecta IR has a different TIFF marker. The app preserves unshifted samples and checks the alignment of each full strip frame before automatic repair.

Native captures report their physical size from the acquired pixel count and optical pixels per inch. Both TIFF axes record that optical resolution with inches as the unit. A custom scan area selects samples inside the acquired region. The TIFF description records the crop rectangle in pixels relative to the acquired raster. SilverCraft applies the same pixel bounds to both planes when infrared is present and preserves the optical resolution of a crop. [Native Epson bench results](bench/2026-12-08-native-epson.md)

## Repair without changing an archive

The [repair engine](../src/repair.rs) stores source-pixel brush paths, exclusions, clear operations and infrared sensitivity. Each render starts from the immutable RGB16 frame. The proposed infrared mask looks for local drops in transmission on opposite sides of each pixel at several distances. Manual inclusion and exclusion strokes take precedence. Interpolation uses nearby unmasked RGB samples on the axis with the most similar endpoints. If the mask leaves no suitable neighbors, rendering stops. The [Storytold review](storytold-crates.md) records alternatives for more complex textures.

The JSON sidecar includes the dimensions and RGB and infrared samples in its SHA-256 fingerprint. A second digest tracks the exact saved revision. Saving and renaming share a process-local lock, validate existing edits and stage files in the destination directory. The desktop checks the displayed revision before writing a repaired copy. Keep the two files together when moving an archive outside SilverCraft. The lock does not coordinate separate application processes.

The [TIFF handoff](../src/repair_io.rs) requires an explicit choice of a second page or a separate grayscale file. Only a tagged archive enables automatic repair. Gray8 values expand to Gray16 by multiplication by 257. Gray16 samples pass through unchanged. Matching dimensions and orientation cannot establish optical registration. The output of **Save copy…** is a derived RGB16 TIFF, with synthetic provenance retained when applicable. Inspection, density, archival copying and DNG export continue to use source samples.

Repair views use tiles drawn from the source grid. At actual size and above, each displayed texel corresponds to one source pixel. Smaller previews preserve any masked pixel within a reduced cell. Original and Result share the same film-base limits and column correction, so an edit cannot change the brightness of unmasked areas. Infrared uses a separate grayscale display. Changing views preserves pan and zoom. A malformed sidecar disables editing until the user reloads the frame. New file naming and publication both check for existing sidecars.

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


## Driver packages

The scanner picker binds a tab to the USB address of one candidate. The desktop, CLI and MCP server require a separately installed package for each scanner model. The two device crates are host dependencies with default features disabled. Their acquisition implementations and worker entry points require the `device` feature, enabled in the standalone builds. The host can list USB candidates, decode replies, validate geometry and render saved calibration data with an empty store.

Each worker verifies the USB profile and identity on each operation. The host sends one versioned JSON command on stdin and checks the reply type, dimensions, resolution and byte count before accepting an RGB16LE plane. Reads are bounded by the requested profile. The deadline includes worker exit. A failed operation never switches packages or replays motion. Older Epson 0.1.x packages can plan scans but cannot identify or acquire a frame. Distinct USB locations can hold concurrent operations. During a scanner change, both locations are reserved until the connection finishes.

Current workers describe measured combinations through an offline `--capture-controls` query. The host checks that profile before deriving a recipe and the worker validates every setting again. Requested controls are serialized in the TIFF description independently of measured focus. The Epson paper and holder paths have distinct bounds, light source and initial settings. A software crop always follows the optical field check.

A completed scan schedules TIFF decoding, full-sample histogram calculation and fit-preview preparation on a background thread. Multiple tabs serialize this memory-intensive preparation and can continue independent device work. The UI uploads the resulting texture. Inspect and repair share full-resolution visible tiles at actual size. A preview failure retains the saved file, completion message and previously open frame.

SilverCraft owns strip automation. A supervised job checks the 1,250 ppi gate before committing each full-frame color negative. Clear orange base at the start permits at most two leader steps. Registration uses transmission changes across vertical bands and a bounded series of fine moves with optical feedback. The worker checks the expected index in the movement claim. The matching acquisition is saved once, without an extra exposure. Uncertain positions stop the job. A transport index can cover part of an exposure or more than one exposure. Broader leader recognition, half-frame and panorama boundary tracking, and panorama stitching depend on measured overlap and repeatable position. Reflecta documents an additional IR pass for MagicTouch. The [native strip profile](bench/2026-12-14-infrared.md) reads tagged II rows in the same acquisition as RGB at 1,250 ppi. Only a separate, verified worker capability enables the optional request. The app never falls back to RGB for an IR request. [Reflecta MagicTouch](https://reflecta.de/en/blog/post/magictouch-.html)

The [reflecta driver repository](https://github.com/Maierhofer-Technology/reflecta-rps10m/releases) publishes six native worker binaries for each stable `vX.Y.Z` release. The tag and worker filename carry the driver version. SilverCraft reads this feed for driver installs and updates. App installers use the [SilverCraft release feed](https://github.com/Maierhofer-Technology/SilverCraft/releases). The manager selects the newest stable worker for the current platform and supported protocol. It verifies the asset size and SHA-256 digest from GitHub over HTTPS, checks the running worker's version and protocol, and then atomically switches the active version in the user's data directory. Installed workers from SilverCraft 0.1.1 keep working, and existing scanner tabs retain the worker they opened. [Release asset metadata](https://docs.github.com/en/rest/releases/assets)

The app and scanner updates do not need an account. **Refresh catalog** reads the versioned scanner list from `main`. SilverCraft validates its schema and revision before caching it. The app searches by model, alias, and USB ID using the newest valid cached list or the list it ships with. Update `catalog/scanner-drivers-v1.json` and increment `revision` when adding or changing listings. [Scanner catalog](../catalog/scanner-drivers-v1.json)

A catalog entry identifies a model for search. The app assigns worker support through its known package identifiers and checks worker releases separately. Package source, platform, protocol and checksum verification come from the compiled package manager and first-party release metadata. Catalog listings cannot grant device capabilities. USB discovery continues to report potential matches from attached devices, and the worker verifies device identity before supported capture. Local TIFFs and installed drivers remain available offline. Platform USB access is diagnosed separately, including the WinUSB binding on Windows and device-node permissions on Linux. [nusb platform support](https://docs.rs/nusb/0.2.9/nusb/#platform-support)

## Local driver builds

For a trusted development build, compile the executable in its own workspace using `cargo build --release --locked --manifest-path drivers/<model-id>/Cargo.toml --bin silvercraft-<model-id>`. The model IDs are `epson-v850` and `reflecta-rps10m`. Resolve the executable in that workspace's release directory or the shared target directory. Check its version and SHA-256 digest against your build record.

From the application checkout run `cargo run --release --locked --example install-local-driver -- <model-id> <version> <sha256> <worker-path>`. Only supply trusted binaries you built or verified. The utility checks the model filename and digest, stages the worker and checks its protocol and version before atomically updating that model's active package. Previously installed versions retain their own paths. The utility is absent from application bundles. Starting SilverCraft does not install any scanner package.
