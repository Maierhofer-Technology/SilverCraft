# reflecta RPS 10M

This Rust backend detects USB family candidates for the reflecta RPS 10M and Pacific Image PrimeFilm XAs. It supports discovery and standard USB descriptor inspection. Standalone examples query the INQUIRY header and vendor prefix on the measured revision. The library provides RGB16 strip and mounted slide capture and guarded directional film transport for the measured `PIE` / `MF Scanner` firmware `1.70` and family code `0x0048`.

## Install with SilverCraft

In SilverCraft 0.1.2 or later, open **Scanner drivers…** and select **reflecta RPS 10M** to install or update the worker. [Driver releases](https://github.com/Maierhofer-Technology/reflecta-rps10m/releases) contain workers for Intel and ARM on macOS, Windows, and Linux, plus a `SHA256SUMS` file. The driver version is independent of the app version. See the [0.3.0 release notes](docs/releases/v0.3.0.md) for the new controls and their limits. Older clients can continue to use their existing protocol 1 commands.

## Build from source

The default `device` feature enables the native worker and USB examples. SilverCraft disables default features on its dependency to use only the request and response types, frame decoding, and offline validation. The app sends scanner commands to the installed worker. Test the host API with `cargo test --locked --no-default-features`.

Place the [pinned shared crate](https://github.com/Maierhofer-Technology/SilverCraft/tree/2bdc67bddb183ddad46715761dfd1b0b97037013/drivers/scanner-interface) in a sibling directory named `scanner-interface`. From this checkout run:

```sh
cargo test --locked --all-targets
cargo clippy --locked --all-targets -- -D warnings
cargo run --locked --example discover
cargo run --locked --example descriptors
```

Discovery only reads the system inventory. The descriptor example opens matching devices to obtain their standard USB configuration descriptors. It neither claims an interface nor issues a vendor command. Access to an open device depends on the platform and its driver binding. [nusb platform notes](https://docs.rs/nusb/)

The **Native scanner workers** workflow uses the shared interface from the pinned SilverCraft snapshot. To publish, create a `v<version>` tag matching the driver version in `Cargo.toml`, select that tag in the workflow dispatch, and enable `publish_release`. Include the matching release notes in `docs/releases/v<version>.md`. The workflow tests all six targets and verifies the uploaded asset digests before publishing the draft. If uploading fails, rerun the failed job of the same workflow run so it can resume its draft.

## Device evidence

An RPS 10M owner reported the USB pair `05e3:0144` and scanner-specific model number `0x0048`. The latter belongs to a separate identification exchange. It is not the standard USB device revision. [Owner's hardware report](https://www.mail-archive.com/sane-devel@alioth-lists.debian.net/msg02858.html)

On December 3, 2026, the Rust probe on Intel macOS observed one attached candidate with the following descriptors. The standard USB descriptors do not contain a manufacturer or product string on this unit.

| Field | Observation |
| --- | --- |
| USB vendor / product | `05e3:0144` |
| USB version / device revision | `0x0200` / `0x0302` |
| Device class / subclass / protocol | `ff/ff/ff` |
| Configuration / interface / alternate setting | `1 / 0 / 0` |
| Interface class / subclass / protocol | `ff/ff/ff` |
| Bulk endpoints | `0x81` IN and `0x02` OUT, each 512-byte maximum packet |
| Interrupt endpoint | `0x83` IN, 1-byte maximum packet |

The observed standard INQUIRY header was `06 00 02 01 b4`. It advertises 185 bytes and reports peripheral type 6, version byte 2, and response format 1. A separate physical reference run obtained 184 bytes. The measured fields reported vendor `PIE`, product `MF Scanner`, firmware `1.70`, and little-endian discriminator `0x0048` at offsets 116–117. The reference classifies this as the reflecta RPS 10M / PrimeFilm XAs family. That family code is shared across retail names. The final advertised byte was outside the requested allocation.

Decode a separately obtained standard INQUIRY reply offline with `cargo run --locked --example decode-inquiry -- inquiry.bin`. Five bytes suffice for the header. If at least 36 bytes of a format-2 response are available, the tool also reports its standard vendor, product, and revision strings.

## Experimental identity diagnostics

The examples require the measured USB IDs, bridge revision, active configuration, interface, alternate setting, and endpoints. Run either without arguments for help. On an idle, recovered unit with other scanner clients closed, an operator can choose the allocation:

```sh
cargo run --locked --example probe-header -- --execute
cargo run --locked --example identify-prefix -- --execute
```

`probe-header` requests only five bytes. `identify-prefix` completes and validates the same five-byte header before requesting the observed 184-byte vendor prefix in the same interface claim. It checks the second header and actual length before reading identity text and the discriminator. A different discriminator is reported as an unknown family. Both commands print the first header bytes received if completion or validation then fails.

The native five-byte probe reached the bulk read and observed completion status `0x03`. In a controlled reference simulation the same status caused additional read-only polls until `0x00`. Each Rust command polls only the same status register after `0x03` and limits completion to 64 reads or two seconds. Each individual transfer has at most a one-second timeout. The gate sets the requested reply length. nusb supplies a 512-byte host buffer. The simulated tests cover repeated busy responses, time and count limits, unexpected statuses, incomplete packets, and the second allocation. A normal app launch or enumeration never invokes these bench commands. [Observation and evidence limits](docs/inquiry-observation.md)

## Infrared strip capture

To build 0.3.0, use the [pinned scanner-interface source](https://github.com/Maierhofer-Technology/SilverCraft/tree/2bdc67bddb183ddad46715761dfd1b0b97037013/drivers/scanner-interface) as the sibling crate. An older standalone checkout can have the same version string while missing `RawFrame::with_infrared` and `infrared_samples`. Build against the pinned source in a separate directory if you need to retain that checkout.

`--infrared-controls` describes one fixed RGB16 + IR16 profile at 1,250 ppi, 100% relative exposure and absolute focus 1. This offline query is separate from the unchanged RGB-only `--capture-controls` response. Only a client that explicitly requests protocol 1 operation `{"command":"capture_infrared_strip"}` can receive this profile. It takes no parameters. It requires a stationary, settled filmstrip and verifies focus on the same relative index before a single exposure. No slide, left-exit, film transport or automatic retry is available through this command.

The capture header contains `infrared_samples` only for this operation. Its value is 2,122,900. The payload contains the original interleaved RGB16LE plane followed by one complete IR16LE plane. Both grids have 1,775 × 1,196 samples per channel. An infrared client must verify the presence of the extra plane. The measured grids have the same dimensions, but full-field optical registration remains unverified. See the [infrared bench notes](BENCH.md#infrared-strip-capture).

## High-resolution strip capture

Worker 0.3.0 adds a separate, offline `--high-resolution-strip-controls` query. Profile version 1 describes one full-frame, stationary RGB16 strip capture at 5,000 ppi, 100% relative exposure and absolute focus 1 or 8. The existing `--capture-controls` and `--infrared-controls` queries are unchanged.

Check `worker::high_resolution_strip_index` against a fresh status. Only the exact [measured start state](BENCH.md#high-resolution-strip-capture) at relative index 0 qualifies. In protocol 1 use an explicit operation such as `{"command":"capture_high_resolution_strip","expected_index":0,"focus":8}`. The worker checks the gate twice, verifies focus before exposure and requires the same position with focus 0 afterward. Preserve both focus readings and the original request. The operation has no transport, crop, infrared, or automatic retry.

Use `Capture::decode_high_resolution_strip` with the requested index and focus to verify the response. Allow for the JSON header plus 203,827,104 bytes of RGB16LE data and several minutes of capture time. After any error inspect the film and scanner before issuing a new request.

## Capture controls

Run `silvercraft-reflecta-rps10m --capture-controls` to print the worker's JSON capabilities without accessing USB. Worker 0.3.0 retains the following RGB-only combinations from 0.1.2. Each preserves RGB16 samples.

| Carrier | Resolution | Dimensions | Relative RGB exposure | Focus |
| --- | ---: | --- | --- | --- |
| Filmstrip | 1,250 ppi | 1,775 × 1,196 | 100% | 1 through 30, default 1 |
| Mounted slide | 1,250 ppi | 1,775 × 1,196 | 100% or 125% | No focus command |
| Mounted slide | 2,500 ppi | 3,550 × 2,392 | 100% | No focus command |
| Mounted slide | 5,000 ppi | 7,101 × 4,784 | 100% | No focus command |

See the [single-slide comparison](BENCH.md#mounted-slide-relative-exposure) and the [2,500 ppi](BENCH.md#mounted-slide-at-2500-ppi) and [5,000 ppi](BENCH.md#mounted-slide-at-5000-ppi) experiments. The 5,000 ppi pass took about four minutes. Physical registration of its shading columns remains unverified. The two slide controls are conditional. The 125% setting is available only at 1,250 ppi.

Protocol 1 supports `capture_configured`. Its operation object carries `mounted_slide`, optional `focus`, and `settings`. Start with the capability response's `defaults` object. For a mounted slide, select `resolution_ppi` from `mounted_resolutions_ppi` at 100%, or `relative_exposure_percent` from `mounted_exposure_percent` at 1,250 ppi. Requests that omit the percentage retain 100%. The `capture` and `capture_mounted` operations use 1,250 ppi and 100%. The worker rejects unknown parameters and unsupported combinations before opening the scanner, then verifies device identity and physical gate state for each capture. The host manages recipes.

Protocol 1 also accepts `nudge_from` with `expected_index`, a boolean `next` and `steps` from 1 through 255. It checks the current settled strip index in the same claim immediately before a single fine movement. A successful `motion` reply confirms that the scanner still reports the same loaded index. Check optical alignment separately. Never repeat an uncertain movement automatically.

## Capture and film transport

On December 8 and 14, 2026, a loaded strip on firmware 1.70 reported a different status at byte 5 after a power cycle. Its meaning and duration remain unknown. The state persisted beyond three seconds on December 14. For that specific startup response the acquisition path can repeat the read-only status request up to 30 times, three seconds apart. Only the exact previously observed transition to the measured loaded state permits the normal checks to continue. Changes in position, other responses, and transfer errors stop the operation. This does not retry exposure, focus, or transport. A rejected scan start with status 0x02 or unknown film flags 0x4d requires operator attention.

Open a unique candidate with `transport::Scanner::open_unique()` and call `identify()` to obtain an exclusively claimed `IdentifiedScanner`. Each operation checks the measured firmware and family and consumes the claim. `acquisition::capture_current_frame` uses the 1,250 ppi color settings from the physical reference pass. On the physical RPS 10M, this native Rust path passed identity validation and returned 1,775 × 1,196 pixels with 6,368,700 preserved RGB16 samples.

`IdentifiedScanner::film_status()` waits for readiness, then reads eight raw status bytes once. `IdentifiedScanner::move_film(FilmDirection::Next)` requests the next relative strip index. `FilmDirection::Previous` requests the preceding index. Each operation checks a loaded strip, sends one movement request and reads the resulting status. The receipt exposes both raw readings. `expected_index_reported()` checks whether the scanner still reports a loaded strip and the expected neighboring index. At index zero the driver rejects a previous request. On the bench, the operator watched the loaded strip move one frame to the right as a native next request changed the index from 0 to 1. Previous from a positive index has been verified in simulation. Use the viewing window or a scan to identify the resulting image. [Bench procedure](BENCH.md#verify-film-transport)

For strip series, protocol 1 command `advance_from` requires `expected_index`. It checks the starting DD response before focus preparation, then confirms the same settled index before submitting one forward request in the same USB claim. The motion reply contains both readings and a confirmation flag. An unchanged index or an uncertain outcome requires a physical check before another request. A client must never fall back to an unguarded move when an older worker rejects this command.

Both `advance_from` and `nudge_from` stop at a possible strip end. A settled strip with DD byte 6 equal to `0x35` was observed at the last full exposure on two strips. Check the image before any further movement. Leave the left exit clear before a restart because this scanner can eject the strip.

The separate [mounted slide bench experiment](BENCH.md#mounted-slide-experiment) uses the explicit protocol 1 command `capture_mounted`. It accepts no settings, requires two identical readings of a measured occupied slide-slot state, and sends no focus or transport request. Optical support remains experimental.

## Manual optical focus

On a loaded strip, ordinary capture also checks the strip index and default focus position 1 after setting focus and before starting optics. This is a read-only check. It cannot predict every start rejection. The separately observed left-exit gate keeps its original sequence. Relative transport stops before submitting a step if preparation changes the strip index.

`IdentifiedScanner::focus_status()` reads the reported focus and range on a loaded strip. `IdentifiedScanner::set_focus(position)` sends one absolute setting, waits for readiness, and checks that the same strip index reports the requested focus. The selectable range on the measured unit is 1 through 30. A newly positioned strip can report current focus 0.

Use `acquisition::capture_current_frame_with_focus(scanner, Some(position))` for a scan at a selected position. It sends that focus setting before starting optics and checks it against the same strip index. It reads focus again after acquiring all image data. `CurrentFrame::focus` contains both observations or the post-scan diagnostic if the device could no longer be read. The complete image survives a failed post-scan focus read. Ordinary capture without a manual selection retains the reference default of 1. Focus units are device positions. [Bench evidence](BENCH.md#verify-manual-focus)

Contributors can share redacted identity observations and synthetic protocol fixtures. Keep unrelated USB traffic, serial numbers, vendor files, and personal film images out of shared captures.

The [bench procedure](BENCH.md) covers device-scoped traffic capture, offline identity decoding, and comparison of a physical scan with an independently decoded image export.
