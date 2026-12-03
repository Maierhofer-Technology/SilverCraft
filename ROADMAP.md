# Roadmap

The first milestone is complete when a physical RPS 10M produces one reusable frame through the independent Rust driver. The private 0.1.0 workbench includes native 1250 ppi capture and a deterministic software replay. Hardware status belongs in the relevant issue with the machine, firmware, acquisition settings, and observed result.

| Milestone | Demonstration and exit criteria |
| --- | --- |
| M1 · Preserve one RPS 10M frame | Identify the scanner beyond its shared USB bridge. Acquire a negative or slide with the independent Rust backend. Export original 16-bit RGB samples and known acquisition settings, verify every decoded sample, and open the frame in LightCraft or a named negative converter. |
| M2 · Private prototype to public preview | Verify full resolution, a mounted slide and a negative, a second reader, and repeatable capture on the bench. Apply cancellation and timeout tests, run all six native builds, smoke-test the downloadable artifacts, and document platform coverage. Review the public name, dependency notices, clean-room record and release contents. The maintainer decides when to publish. |
| M3 · Epson V850 transparency acquisition | Distinguish the V800/V850 family, identify the transparency unit, acquire one holder frame and verify the same preservation contract. Record which USB binding works on each tested OS. |
| M4 · Archival interchange and film batches | Measure memory use with maximum-size strips. Preserve infrared separately when its layout is verified. Evaluate linear DNG with measured calibration and two independent readers. Add resumable frame batches after single-frame transport and recovery are reliable. |

[Milestones and open work on GitHub](https://github.com/Maierhofer-Technology/SilverCraft/milestones)
