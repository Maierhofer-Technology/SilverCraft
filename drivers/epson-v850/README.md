# Epson Perfection V850 Pro

[![CI](https://github.com/Maierhofer-Technology/epson-v850/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/Maierhofer-Technology/epson-v850/actions/workflows/ci.yml)

This Rust backend discovers candidates for the Epson Perfection V800, V850 Pro, and GT-X980 family and validates offline scan plans for the V850 Pro. The family shares USB ID `04b8:0151`. Native acquisition requires the measured GT-X980 identity, firmware, USB descriptors, and a listed RGB16 dry-holder or reflective print profile. [SANE hardware catalog](https://www.sane-project.org/sane-mfgs.html)

## Install with SilverCraft

Open **Settings → Drivers** in SilverCraft, install or update the Epson package and reconnect the scanner. Version 0.3.0 adds two optional dry-holder overviews. Use a SilverCraft version that supports holder overviews to select these profiles. The standard RGB16 capture profiles introduced in 0.2.1 remain available. The 0.1.x packages provide offline planning only. [Driver releases](https://github.com/Maierhofer-Technology/epson-v850/releases) contain protocol 1 workers for Intel and ARM on macOS, Windows, and Linux, plus `SHA256SUMS`. Hardware testing covered one GT-X980 with firmware 1.11 on Intel macOS.

Select **Film holder** to capture the standard area or a high-resolution center crop. Select **Paper photo** for a 300 ppi print on the glass. Check the [field sizes and resolution choices](#verified-capture-controls) before starting. Native infrared capture remains unverified.

## Check the driver without a scanner

[CI](.github/workflows/ci.yml) runs on pull requests and pushes to `main` on Ubuntu x86-64 with read-only repository access. The [shared checks](.github/actions/verify/action.yml) install Rust 1.99.1, verify formatting and run Clippy with warnings denied and the locked tests with and without `device`. The [offline worker tests](tests/offline_worker.rs) run the executable and parse its JSON. They check all eight dry-holder crop presets, the print preset and both separate holder overview profiles, including geometry and transfer block sizes. A synthetic infrared plan must still report capture as unverified. These checks require no USB device.

The default `device` feature builds the worker and its native USB implementation. Set `default-features = false` in the host dependency to use device matching, offline planning, holder geometry and the wire types. For a matching local setup, place [the pinned scanner-interface source](https://github.com/Maierhofer-Technology/SilverCraft/tree/2bdc67bddb183ddad46715761dfd1b0b97037013/drivers/scanner-interface) in a sibling directory named `scanner-interface` and select Rust 1.99.1.

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
cargo clippy --locked --no-default-features --all-targets -- -D warnings
cargo test --locked --no-default-features --all-targets
cargo run --locked --example plan
cargo run --locked --bin silvercraft-epson-v850 -- --plan fluid-mount negative 29100 38500 60000 66000 2400 rgb-ir16
```

### Native packages

[Native scanner workers](.github/workflows/worker.yml) runs only by manual dispatch. Leave **Publish release** off to test packaging on macOS, Windows and Linux for x86-64 and ARM64. Each runner repeats the shared checks, tests the release executable and uploads its package. The macOS workers receive an ad hoc signature and a strict signature check.

After reviewing a stable tag, a maintainer can select it and enable `publish_release`. Before starting the six builds, the workflow requires a tag matching `v<package version>` at the dispatched commit on `main` in the canonical repository. Only the release job has write access. It checks the tag again and verifies the uploaded workers and `SHA256SUMS` before publishing. Pull requests cannot publish packages.

## Worker protocol 1

The commands `--version`, `--protocol`, `--capabilities`, `--capture-controls`, `--holder-overview-controls` and `--plan` do not contact a scanner. The `holder_rgb16_ppi` and `reflective_rgb16_ppi` arrays list the available resolutions for each source. The original `capture_verified` flag remains false because an arbitrary offline scan plan does not establish a capture profile. Infrared acquisition remains unverified.

When started without arguments the worker reads one newline-terminated JSON request of at most 4,096 bytes from standard input. The following examples use a placeholder location. A host obtains the current location from the USB inventory and starts a fresh worker for each request.

```json
{"protocol":1,"location":"test:1","operation":{"command":"identify"}}
```

```json
{"protocol":1,"location":"test:1","operation":{"command":"capture","resolution_ppi":300}}
```

Standard output starts with one newline-terminated JSON reply. An identity reply carries `result` set to `identity` and a `firmware` string. Errors carry `result` set to `error` and a `message`. Neither carries an image. A successful capture returns `result` set to `capture` with `width`, `height` and `resolution_ppi`. Exactly `width × height × 6` bytes follow the newline, packed top to bottom and left to right with unsigned little-endian 16-bit red, green and blue samples in that order. The host checks the process status, requested resolution, measured geometry and payload length before accepting a frame. A short transfer must be discarded.

### Verified capture controls

Since 0.2.1, `--capture-controls` reports package defaults, selectable fields and measured profiles, including device pixel coordinates and rows per transfer block. The source and resolution determine the physical crop. All fields use interleaved RGB with 16 bits per channel. Unsupported combinations and unknown settings are rejected before USB access.

| Field | Physical size | Available resolutions |
| --- | --- | --- |
| `standard` | Approximately 70.44 × 86.02 mm | 150, 300 (default), 600, 1,200 and 2,400 ppi |
| `center_35mm` | 36.576 × 24.384 mm | 3,200, 4,800 and 6,400 ppi |
| `reflective_print` | Approximately 113.79 × 165.27 mm | 300 ppi |

**The center crop excludes the outer part of the standard field.** It does not locate a frame or change position with the film. On the 300 ppi preview it starts at (201, 365) and measures 432 × 288 pixels. A host can show this area with `CENTER_35MM_ON_300PPI`.

The host resolves the capture rectangle with `settings.profile()?.geometry` and the field label with `settings.profile()?.field.label()`. The `resolutions_ppi` and `profiles` arrays always refer to the dry holder. The glass field has separate `reflective_resolutions_ppi` and `reflective_profiles` arrays. Compare worker reports with `controls::capabilities()` for 0.3.0, 0.2.1 and 0.2.0-dev.4. The earlier holder-only development builds use `controls::holder_capabilities()` for dev.3 or `controls::legacy_capabilities()` for dev.2.

```json
{"protocol":1,"location":"test:1","operation":{"command":"capture_configured","settings":{"resolution_ppi":300,"source":"dry_holder","channels":"interleaved_rgb","bits_per_channel":16}}}
```

The original `capture` request always uses the dry holder. To scan a print, remove the film holder, fit the white document mat and place the paper face down in portrait orientation at the marked corner of the glass. The field begins at (0, 0) and covers only part of the bed. [Epson print placement](https://files.support.epson.com/docid/cpd4/cpd41530.pdf#page=15) · [Installing the document mat](https://files.support.epson.com/docid/cpd4/cpd41530.pdf#page=39)

```json
{"protocol":1,"location":"test:1","operation":{"command":"capture_configured","settings":{"resolution_ppi":300,"source":"reflective","channels":"interleaved_rgb","bits_per_channel":16}}}
```

Both sources require identical readback of all 64 parameter bytes before the scan starts. The [Epson ESC/I command specification, section 4.32](https://stephan.win31.de/perf1200.pdf#page=53) describes the field layout for an earlier model. The driver preserves measured GT-X980 tone selectors internally and sends the focus command only for the dry holder. Their physical units and other combinations have not been established for this scanner.

### Optional dry-holder overview

Version 0.3.0 adds a fixed RGB16 overview for locating film in a dry holder. Remove the white document mat and place the holder according to the [Epson instructions](https://files.support.epson.com/docid/cpd4/cpd41530/helpcontents.html). Both profiles start at device coordinates (0, 0) and cover approximately 149.01 × 246.38 mm. The raster measures 880 × 1,455 pixels at 150 ppi or 1,760 × 2,910 at 300 ppi. The reported transparency area extends five and ten pixels farther to the right, respectively. Check the image for clipped edges before choosing a crop. The driver does not identify individual slots.

Query `--holder-overview-controls` offline and compare the JSON array with `controls::holder_overview_profiles()`. Older packages lack this optional command. Enable only matching profiles and check the returned dimensions against the selected `overview` field. The dry-holder `capture` and `capture_configured` requests still return the standard 416 × 508 crop at 150 ppi or 832 × 1,016 at 300 ppi. Neither the existing capability reports nor the settings format change.

```json
{"protocol":1,"location":"test:1","operation":{"command":"capture_holder_overview","resolution_ppi":150}}
```

## Scan planning

`ScanPlan` takes an arbitrary rectangular crop in micrometers on a bed view with its origin at the upper left. It checks the bed bounds and the crop size for the requested source and rounds the output pixel bounds outward. The film holders describe how the media is mounted. A crop can include the frame, border, or several neighboring frames within the recorded source limits. The plan reports its sample byte count without allocating image data.

| Source | Available scan-plan geometry |
| --- | --- |
| Reflective | Scan bed up to 8.5 × 11.7 in |
| Dry film holder | 35 mm strips, mounted 35 mm slides, 120 medium format, or 4 × 5 in sheet film within a maximum 5.9 × 9.74 in optical aperture |
| Film area guide | Oversize film up to 8 × 10 in |
| Epson fluid mount | Maximum 5.9 × 9.74 in optical aperture for film up to 5 × 9 in |

The dimensions limit the planned crop size. The source-specific optical origin and resolution-dependent camera geometry still require a physical observation. The advertised output resolution range is 25 through 12,800 ppi. [Epson specifications](https://epson.com/For-Work/Scanners/Photo-and-Graphics/Epson-Perfection-V850-Pro-Photo-Scanner/p/B11B224201) · [General specifications](https://files.support.epson.com/docid/cpd4/cpd41530.pdf#page=99) · [Fluid-mount instructions](https://files.support.epson.com/docid/cpd4/cpd41530/source/scanners/source/placing_originals/tasks/using_fluid_mount_pv800_v850.html)

Plans preserve positive or negative polarity and request RGB16 or, for holder and fluid modes, RGB16 with a separate IR16 plane. Bench verification needs to establish the sensor's native infrared support, sample encoding, and pixel registration. The planner reports raw infrared as unverified for reflective scanning and the film area guide. Epson documents that its DIGITAL ICE feature is unavailable in film-area-guide mode. [Epson film-area-guide instructions](https://files.support.epson.com/docid/cpd4/cpd41530/source/scanners/source/placing_originals/tasks/placing_film_area_guide_pv800_v850.html)

## Device evidence

On December 8, 2026, the macOS I/O Registry on an Intel Mac listed `Epson Perfection V850`, USB vendor and product `04b8:0151`, and USB device revision `0x0100`. A read-only extended identity query returned command level B8, model `GT-X980`, and firmware `1.11`. The experimental native path checks this identity and the observed USB configuration before attempting a measured holder profile. The 300 ppi profile uses device pixel origin `(543, 1264)` and yields an 832 × 1016 RGB16 raster. The 150 ppi profile uses `(272, 632)` and yields a 416 × 508 RGB16 raster. Infrared registration and acquisition remain separate bench work. [Epson V800/V850 operating guide](https://files.support.epson.com/docid/cpd4/cpd41530/helpcontents.html)

On December 14, 2026, an initial scan attempt on Intel macOS stopped at a mismatched scan header. The cause remains unknown. After a successful identity and status check, separate 150 and 300 ppi acquisitions returned the expected headers and all 633,984 and 2,535,936 RGB samples, respectively. Neither required a power cycle.

The driver checks for the exact measured ready state. If only the documented warm-up bit differs, it polls status for up to 15 seconds before giving up. It sends the scan start command once and rejects busy, failed, or unfamiliar headers. The warm-up and failure paths were tested with synthetic responses. The framing and status bits follow [Epson ESC/I sections 3.3–3.4 and 4.30–4.34](https://stephan.win31.de/perf1200.pdf#page=13).

## Dry-holder overview observation

On December 15, 2026, an isolated native build tested the GT-X980 with firmware 1.11 and a loaded slide holder. The first 150 ppi start returned status 0x92. The cause remains unknown. After a wait, a separate request returned 121 acknowledged blocks of 63,360 bytes and a final 15,840 bytes in 51.223 seconds from scan start. The 150 ppi transfer used twelve rows per intermediate block. All 3,841,200 RGB16 samples matched the decoded TIFF.

At 300 ppi, one start returned 484 acknowledged blocks of 63,360 bytes and a final block of the same size in 72.174 seconds. Each block contained six rows. All 15,364,800 RGB16 samples matched the decoded TIFF. These observations establish the raster and transfer layout on one scanner. Exact slot positions, coverage of other holders and optical resolving power remain unverified.

Before initialization, the worker verifies the measured base grid, resolution range, line limit and transparency dimensions from FS I. It checks the initialized processing defaults, selects dry-holder focus, verifies the full parameter readback and waits 750 ms before checking holder readiness. It permits one scan start with a 300-second transfer timeout and rejects unexpected headers or incomplete raster blocks.

## Higher-resolution holder observations

On December 14, 2026, the same identified GT-X980 on Intel macOS returned 1,664 × 2,032 pixels at 600 ppi, 3,328 × 4,064 at 1,200 ppi, and 6,656 × 8,128 at 2,400 ppi. The first 600 ppi start returned status 0x92. A later acquisition succeeded. The cause of the initial rejection remains unknown. The tests used the same field of view as the 300 ppi run and verified every decoded RGB16 value against the acquired samples. These measurements do not establish the camera's optical resolving power or other sources.

The [ESC/I FS W fields](https://stephan.win31.de/perf1200.pdf#page=53) describe both resolutions, the device pixel rectangle and rows per block. The driver requires an identical parameter readback and the expected FS G block counts and lengths before accepting image data. The 600 and 1,200 ppi profiles use six and three rows per intermediate block, respectively. The 2,400 ppi profile uses one row per block, including the final unacknowledged block. The driver decodes each block directly into the output frame.

### Center crop on the same scanner

On December 14, 2026, an isolated native bench build captured the same fixed portion of a loaded dry holder at three resolutions. The [extended identity fields](https://stephan.win31.de/perf1200.pdf#page=49) reported a 4,800 ppi base grid, a 25 to 12,800 ppi output range, a 40,800-pixel line limit and a transparency area of 28,320 × 46,560 base pixels. The driver checks those bounds before configuring the center crop. [Epson's specifications](https://files.support.epson.com/docid/cpd4/cpd41530.pdf#page=99) give a 6,400 ppi optical sampling rate for film holders.

| Requested ppi | Device origin | Returned raster | Rows per block | Verified RGB16 values | Capture and readback |
| --- | --- | --- | --- | --- | --- |
| 3,200 | 7,936 × 17,376 | 4,608 × 3,072 | 2 | 42,467,328 | 50.19 s |
| 4,800 | 11,904 × 26,064 | 6,912 × 4,608 | 1 | 95,551,488 | 58.80 s |
| 6,400 | 15,872 × 34,752 | 9,216 × 6,144 | 1 | 169,869,312 | 72.09 s |

Each scan used the existing holder focus and processing settings and one optical start. The host saved the acquired RGB16 values without resampling and verified every value after TIFF decoding. The raster transfer timeout is 300 seconds for the standard field and 600 seconds for the center crop.

An independent LibTIFF reader confirmed the dimensions, resolution, top-left orientation and RGB16 layout. No adjacent pair of whole RGB rows or columns was identical. After averaging 4 × 4, 6 × 6 and 8 × 8 cells to 800 ppi and registering the center by translation, each higher-resolution channel correlated with the corresponding 3,200 ppi channel at 0.99993 or better. This verifies consistency of the three fields on one target. Optical resolving power and processing inside the scanner remain unmeasured.

## Reflective print observation

On December 14, 2026, an isolated native build on the same GT-X980 captured a print under the document mat at 300 ppi. One earlier start returned status 0x92 for an unknown reason. A separate acquisition returned 1,344 × 1,952 pixels in 8.34 seconds from scan start. All 7,870,464 RGB16 values matched the decoded TIFF. A separate 384 × 384 test patch aligned at its requested (120, 120) offset. The patch is excluded from the selectable profiles. These checks do not establish optical resolving power, absolute scale, or coverage of all print edges.

The driver checks the flatbed bounds reported by FS I and reads the initialization defaults with FS S. It requires option zero, normal scan mode and the observed processing and reserved bytes. After FS W and parameter readback it requires the complete ready state with the transparency unit disabled. Eight rows per block yield 243 acknowledged blocks of 64,512 bytes and one final block of the same size. The raster timeout is 300 seconds. The driver never repeats a rejected start.

Contributions can include device-detection reports, source-selection observations, and synthetic row-layout fixtures. Remove serial numbers and personal image data before sharing evidence.
