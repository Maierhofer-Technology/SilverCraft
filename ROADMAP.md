# Roadmap

The first milestone is complete when a physical RPS 10M produces a reusable full-resolution frame through the independent Rust driver. The workbench can already exercise the export path with a deterministic test frame. Hardware status belongs in the relevant issue with the machine, firmware, acquisition settings, and observed result.

| Milestone | Demonstration and exit criteria |
| --- | --- |
| M1 · Preserve one RPS 10M frame | Identify the scanner beyond its shared USB bridge. Acquire a negative and a mounted slide using the Rust backend. Export original RGB samples in 16-bit TIFF, retain polarity and known acquisition metadata, verify every decoded sample, and open the file in LightCraft and a named negative converter. Exercise a disconnect without losing an earlier capture. |
| M2 · Private prototype to public preview | Demonstrate a repeatable scan on the bench, apply cancellation and timeout tests, run all six native builds, smoke-test the downloadable artifacts, and document platform coverage. Review the public name, dependency notices, clean-room record and release contents. The maintainer decides when to publish. |
| M3 · Epson V850 transparency acquisition | Distinguish the V800/V850 family, identify the transparency unit, acquire one holder frame and verify the same preservation contract. Record which USB binding works on each tested OS. |
| M4 · Archival interchange and film batches | Measure memory use with maximum-size strips. Preserve infrared separately when its layout is verified. Evaluate linear DNG with measured calibration and two independent readers. Add resumable frame batches after single-frame transport and recovery are reliable. |

[Milestones and open work on GitHub](https://github.com/Maierhofer-Technology/SilverCraft/milestones)
