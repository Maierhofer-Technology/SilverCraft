# Working on SilverCraft

SilverCraft preserves film scanner samples for later development. Start with the first open milestone in ROADMAP.md and the matching GitHub issue. Keep one user-visible outcome per pull request. The maintainer can discuss work in German. Write repository content, tools, filenames, interface text, GitHub issues, commits, and release material in US English.

## Branch names

Use tool-neutral names that describe the work, such as `feature/mounted-slides` or `fix/strip-startup`. Omit tool, assistant, and vendor branding from all branch names, including prefixes and automatically generated names.

## Private photographs and scans

- Never commit, push, or upload private photographs or scans to any repository, including private repositories. This includes negatives, slides, raw files, crops, previews, screenshots displaying the images, and files that embed them.
- Keep physical test images under the ignored `local-captures/` directory or another local directory outside version control. Keep them out of issue and pull request attachments, CI and release artifacts, and Git history. Use synthetic fixtures or approved public images for shared material.

## Acquisition and provenance

- Keep protocol behavior in the device crate, the frame contract in scanner-interface, and file handling in the app core. Route desktop, CLI, and MCP commands through the same core operations.
- Treat a USB ID as a candidate. Record the observed descriptor, firmware revision when known, transport, sample encoding, channel order, and evidence source before promoting a model or scan mode to supported.
- Label generated frames as synthetic everywhere, including saved files. Preserve all original channel samples, orientation, and acquisition settings before making a display transform. A reference scan, a replay, and a scan acquired by our Rust driver are three different results.
- Use public specifications and independently recorded behavior. Keep the observer's private traces, vendor binaries, personal photographs, serial numbers, profiles, and bundled firmware outside Git. Give implementers a factual protocol description and independently created fixtures. Record source, date, and uncertainties. See docs/research.md.
- Use expendable, authorized test media for transport experiments. Check error, disconnect, cancel, and retry behavior before advertising a capture mode. USB discovery and CI tests must work without film motion.
- Use native Rust for scanner communication. Keep the existing operating system USB interface underneath it. Preserve an explicit capability error when a device, format, or operation is unverified.
- Run the commands in CONTRIBUTING.md, exercise the changed entry point, and record exactly what was tested. Use a new path for capture output. Verify the decoded samples against the acquired buffer. Keep terminal diagnostics off MCP stdout.
- Update the canonical driver repository first and synchronize its subtree under drivers/. Keep the shared interface and backend working together in a fresh checkout. See docs/architecture.md.
- Use GitHub issues and milestones as the task queue. An agent may implement and test a change. The maintainer decides hardware-support claims, merges, and releases. The public app repository accepts issues and pull requests. Keep private bench evidence out of all repositories, issue attachments, and build artifacts. Release publishing requires an explicit dispatch on the reviewed tag.

## Desktop design

Use [DESIGN.md](DESIGN.md) for the application shell, workspace controls, scanner selection, Settings and image inspection. The maintainer authorizes direct reuse of their TerraCraft UI code. The independent protocol implementation rules above apply to scanner acquisition.

## Release versions and macOS cleanup

- Ship backward-compatible bug fixes as patch releases from the affected release line. Keep new features on the next minor version and carry the patch forward. Give each release its own review, tag, notes, and verification.
- Before building or downloading release artifacts on the maintainer's Mac, check free space. Reuse an existing target directory and the hosted release builds. Download only the artifact needed for installation or verification.
- After each successful release, finish verification and stop any remaining build and test jobs for that release. Remove all release-specific Rust artifacts from the app and driver workspaces, including Cargo target directories, incremental outputs, intermediate object files, and temporary toolchain copies. Remove temporary build and test directories, logs, synthetic fixtures, unpacked staging copies, and redundant release downloads. Check for leftovers and report the free space recovered.
- Preserve installed apps and driver packages, source checkouts, private captures and derived images, user settings, and toolchains or caches shared with other projects. If a directory is shared, remove only files attributable to this release.
