# Roadmap

M1 passed on December 3, 2026. The native Rust driver acquired three full images from a Kodak Gold 200 strip on the physical reflecta RPS 10M. SilverCraft verified the original RGB16 samples on export, an independent reader decoded all three TIFFs, and LightCraft developed the first final frame at full captured size. The prototype remains private. [Bench results](docs/bench/2026-12-03.md#final-three-frame-acceptance)

| Milestone | Demonstration and exit criteria |
| --- | --- |
| M1 · Preserve one RPS 10M frame (complete) | Identify the scanner beyond its shared USB bridge. Acquire a negative or slide with the independent Rust backend. Export original 16-bit RGB samples and known acquisition settings, verify every decoded sample, and open the frame in LightCraft or a named negative converter. |
| M2 · Private prototype to public preview | Verify full resolution, a mounted slide and a negative, a second reader, and repeatable capture on the bench. Apply cancellation and timeout tests, run all six native builds, smoke-test the downloadable artifacts, and document platform coverage. Review the public name, dependency notices, clean-room record and release contents. The maintainer decides when to publish. |
| M3 · Epson V850 transparency acquisition | Distinguish the V800/V850 family, identify the transparency unit, acquire one holder frame and verify the same preservation contract. Record which USB binding works on each tested OS. |
| M4 · Archival interchange and film batches | Measure memory use with maximum-size strips. Preserve infrared separately when its layout is verified. Evaluate linear DNG with measured calibration and two independent readers. Add resumable frame batches after single-frame transport and recovery are reliable. |

## Next strip-capture task

Automate the manually verified sequence on a test strip. Locate the first exposed frame past the leader, center it with fine positioning, then capture each complete frame to a new TIFF. Check the image edges after each full step and stop when the strip ends or the position becomes uncertain. Preserve completed frames across a stop or disconnect. Test this against the three manually aligned frames and a second strip before enabling unattended capture. [Batch recovery issue](https://github.com/Maierhofer-Technology/SilverCraft/issues/8)

[Milestones and open work on GitHub](https://github.com/Maierhofer-Technology/SilverCraft/milestones)
