# Storytold libraries reviewed for SilverCraft 0.3.0

On December 14, 2026, we reviewed Storytold's source and manifests. We kept the existing [TIFF pipeline](../src/lib.rs) and [repair engine](../src/repair.rs). We did not add a dependency or benchmark the alternatives.

An archive contains RGB16 and, when available, a labeled, aligned Gray16 infrared image in a separate TIFF directory. SilverCraft compares every decoded sample with the input before publishing a new file. The repair sidecar binds the edits to the source samples. Infrared detection proposes a mask, manual strokes refine it, and local interpolation uses nearby unmasked original pixels. Only masked RGB pixels change in the [repaired copy](../src/repair_io.rs). This approach targets small defects. A broad scratch across a textured area can still look smooth.

## Candidates for a later release

| Library | Evaluation criteria |
| --- | --- |
| [craft-tiff](https://github.com/storytold/craft-libs/blob/9ec2cac84c18bb63644957f3c74566b7ff36fec4/crates/tiff/Cargo.toml) | Try its TIFF and BigTIFF directory parser as a second check of plane order, tags, strip offsets and malformed inputs. The [writer](https://github.com/storytold/craft-libs/blob/9ec2cac84c18bb63644957f3c74566b7ff36fec4/crates/tiff/src/writer.rs#L70) returns the whole file in memory. Measure peak memory on large synthetic scans and retain independent sample verification. The optional [RGBA16 encoder](https://github.com/storytold/craft-libs/blob/9ec2cac84c18bb63644957f3c74566b7ff36fec4/crates/tiff/src/plain.rs) has no separate IR plane. |
| [craft-atomic](https://github.com/storytold/craft-libs/blob/9ec2cac84c18bb63644957f3c74566b7ff36fec4/crates/atomic/src/lib.rs) | Compare checked saves with existing same-directory staging. Test stale edits from two tabs, private permissions, interrupted writes, and exclusive creation on volumes without hard links. Distinguish a failed save from a completed rename followed by a failed directory flush. |
| [craft_develop::inpaint](https://github.com/storytold/craft-libs/blob/9ec2cac84c18bb63644957f3c74566b7ff36fec4/crates/develop/src/inpaint.rs) | [LightCraft's Remove tool library](https://github.com/storytold/lightcraft/blob/8727e7f383e1c7ee51debc44be0cdf31654852b8/crates/inpaint/src/lib.rs) re-exports PatchMatch and harmonic fill. The [development pipeline](https://github.com/storytold/craft-libs/blob/9ec2cac84c18bb63644957f3c74566b7ff36fec4/crates/develop/Cargo.toml) also brings in raw decoding, color transforms and Rayon. Compare texture continuity, latency, memory and cancellation on bounded synthetic crops. Require exact preservation of unmasked RGB samples and the source IR plane. |

## Dependency source

The [craft-libs workspace](https://github.com/storytold/craft-libs/blob/9ec2cac84c18bb63644957f3c74566b7ff36fec4/Cargo.toml#L6-L11) at `9ec2cac84c18bb63644957f3c74566b7ff36fec4` declares version 0.1.0, Rust 1.95 and MIT OR Apache-2.0. Storytold [defers crates.io publication](https://github.com/storytold/craft-libs/blob/9ec2cac84c18bb63644957f3c74566b7ff36fec4/README.md#L39). Pin a reviewed Git revision for experiments. The [registry package named craft-atomic](https://crates.io/crates/craft-atomic/1.4.7) points to a different repository.
