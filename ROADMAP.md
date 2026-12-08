# Roadmap

M1 passed on December 3, 2026. The native Rust driver acquired three full images from a Kodak Gold 200 strip on the physical reflecta RPS 10M. SilverCraft verified the original RGB16 samples on export, an independent reader decoded all three TIFFs, and LightCraft developed the first final frame at full captured size. The public preview begins with v0.1.1. [Bench results](docs/bench/2026-12-03.md#final-three-frame-acceptance)

| Milestone | Demonstration and exit criteria |
| --- | --- |
| M1 · Preserve one RPS 10M frame (complete) | Identify the scanner beyond its shared USB bridge. Acquire a negative or slide with the independent Rust backend. Export original 16-bit RGB samples and known acquisition settings, verify every decoded sample, and open the frame in LightCraft or a named negative converter. |
| M2 · Extend the public preview | Verify full resolution, a mounted slide and a negative, a second reader, and repeatable capture on the bench. Apply cancellation and timeout tests, run all six native builds, smoke-test the downloadable artifacts, and document platform coverage. Review the public name, dependency notices, clean-room record and release contents. The maintainer decides when to publish. |
| M3 · Epson V850 acquisition | Identify the scanner and light source through an independently verified exchange. Acquire a reflective crop and a transparency crop referenced to the bed. Verify placement and capture bounds for dry holders, large film on the film area guide, and the optional fluid mount. Record which USB binding works on each tested OS. [Epson characterization issue](https://github.com/Maierhofer-Technology/SilverCraft/issues/6) |
| M4 · Archival interchange and film batches | Independently establish RGB and infrared wire layout and registration for the Epson V850 and reflecta RPS 10M. Verify retained RGB and infrared samples in TIFF. Measure memory use and evaluate streaming BigTIFF for full-bed scans. Evaluate linear DNG with measured calibration and two independent readers. Add resumable frame batches after single-frame transport and recovery are reliable. |

## Next strip-capture task

The app's first supervised series starts at a manually aligned full frame. Check repeated acquisition and confirmed frame advances on the physical reflecta. Then find image boundaries past the leader from previews and let the operator confirm format and alignment. Test full-frame 35 mm, half-frame, and 24 × 65 mm XPan panoramas, including a strip that mixes standard and panoramic exposures. Treat the device's index as a transport position. Check image edges and coverage before exporting each exposure. [Batch recovery issue](https://github.com/Maierhofer-Technology/SilverCraft/issues/8) · [Hasselblad XPan manual](https://cdn.hasselblad.com/manuals/XPan_User_Manual/1.0.0.0/XPan---Manual.pdf#page=16)

A reflecta capture can contain more than one half-frame. Detect the internal frame boundary and preserve the original source capture when exporting separate crops. A 24 × 65 mm panorama exceeds the measured reflecta gate. Verify overlap and repeatable positioning before stitching multiple captures, or use a single Epson transparency crop when available. Stop when a frame is clipped or its position is uncertain. Preserve completed files across stop, disconnect, and retry. When RGB and IR are available, apply the same crop and registration to both while retaining the original planes. [Measured reflecta gate](docs/bench/2026-12-03.md#native-film-acquisition-and-frame-indexing)

## Diagnose application exits and scanner stalls

Reproduce from a cold scanner start with only one capture app open. Test SilverCraft and SilverFast in separate runs. Record the scanner state, last command, timeout or return status, and whether the physical Eject button still responds. Check the macOS crash report when an app exits. The cause of the reported SilverFast exits and reflecta stalls is unconfirmed.

Verify that SilverCraft reports a busy scanner, disconnect, or timed-out transfer without closing the app or repeating a film movement. Test USB claim release and device rediscovery after a canceled or failed acquisition. Keep diagnostic logs local and exclude image data, serial numbers, and private paths from shared reports. [Batch recovery issue](https://github.com/Maierhofer-Technology/SilverCraft/issues/8)

[Milestones and open work on GitHub](https://github.com/Maierhofer-Technology/SilverCraft/milestones)
