[![CI](https://github.com/Maierhofer-Technology/SilverCraft/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/Maierhofer-Technology/SilverCraft/actions/workflows/ci.yml?query=branch%3Amain) [![Latest release](https://img.shields.io/github/v/release/Maierhofer-Technology/SilverCraft?label=release)](https://github.com/Maierhofer-Technology/SilverCraft/releases/latest) [![Downloads](https://img.shields.io/github/downloads/Maierhofer-Technology/SilverCraft/total?label=downloads)](https://github.com/Maierhofer-Technology/SilverCraft/releases) [![Apache-2.0 license](https://img.shields.io/badge/license-Apache--2.0-blue)](LICENSE) [![GitHub stars](https://img.shields.io/github/stars/Maierhofer-Technology/SilverCraft?style=flat)](https://github.com/Maierhofer-Technology/SilverCraft/stargazers)

# SilverCraft

SilverCraft is an open-source scanner app for macOS, Windows, and Linux. Scan negatives, slides and photo prints, organize your collection and repair dust and scratches without changing the original files. SilverCraft saves the scanner's RGB16 samples in a TIFF and reads them back to verify every value. An archive TIFF can also retain a separate infrared image when one is available.

Use **Transmission** to inspect the negative. The optional positive proof is a quick framing preview. For negative inversion, color correction, and development, export a linear RGB DNG to LightCraft or a dedicated negative converter.

[Download the latest release](https://github.com/Maierhofer-Technology/SilverCraft/releases/latest) · [Supported drivers](#supported-clean-room-scanner-drivers) · [Report an issue](https://github.com/Maierhofer-Technology/SilverCraft/issues/new/choose) · [Join the discussion](https://github.com/Maierhofer-Technology/SilverCraft/discussions) · [Support on Ko-fi](https://ko-fi.com/maierhofertechnology)

![SilverCraft 0.2.1 Capture workspace showing a Kodak Gold 200 negative from the reflecta RPS 10M in Transmission view](docs/media/rps10m-transmission.jpg)

*Transmission view of a Kodak Gold 200 negative captured with a reflecta RPS 10M at 1250 ppi.*

## Install

[Download the installer for your operating system and CPU](https://github.com/Maierhofer-Technology/SilverCraft/releases/latest).

| System | Install | Portable download |
| --- | --- | --- |
| macOS | Open the Intel or Apple Silicon DMG and drag SilverCraft to Applications. The app bundle is ad-hoc signed. | ZIP |
| Windows | Run the x86-64 or ARM64 Setup executable to install for your user account. | ZIP |
| Linux | Install the AMD64 or ARM64 Debian package on a compatible system such as Ubuntu 24.04. The desktop uses X11 or XWayland. | TAR.GZ |

Verify packages with the release's `SHA256SUMS`. SilverCraft checks for a newer stable app release at startup when enabled in Settings. Use **Updates** in the top bar to check manually. On macOS, the app verifies the new bundle, replaces a writable installed copy, and relaunches. Windows and Linux use their verified platform installers.

## Supported clean-room scanner drivers

SilverCraft uses independently implemented Rust drivers. Each has its own source repository, issue tracker and package releases. These are the models with verified capture profiles.

| Scanner | Driver repository | Packages |
| --- | --- | --- |
| reflecta RPS 10M | [reflecta-rps10m](https://github.com/Maierhofer-Technology/reflecta-rps10m) | [Releases](https://github.com/Maierhofer-Technology/reflecta-rps10m/releases) |
| Epson Perfection V850 Pro | [epson-v850](https://github.com/Maierhofer-Technology/epson-v850) | [Releases](https://github.com/Maierhofer-Technology/epson-v850/releases) |

See the [clean-room research process](docs/research.md) and [tested capture profiles](#capture-profiles-tested-on-intel-macos) for the evidence and limits of each implementation.

### Scanner compatibility

SilverCraft installs without scanner drivers. You can list USB devices, open TIFFs and work on repairs before installing anything else. Install one SilverCraft package per model on the computer connected to the scanners.

Select the device row in **USB scanners**. **Install driver…** or **Update driver…** opens the matching entry in **Settings → Drivers**. Select the install or update action there, then select the device again. **Ready** means a capture package is available locally. Selecting the row checks the unit and firmware and opens the workspace directly. No scan or film movement starts on connection.

Use **Settings → Drivers** to review installed versions first, search for another model and check for driver updates. **Scanner drivers…** on the start screen and File menu opens the same page. Package changes take effect immediately for new connections. The app updater has its own **Settings → Updates** page. **Refresh catalog** updates model listings separately from the driver packages. Existing tabs retain their version until you reconnect. If a compatible package has not been published, the manager reports this. [reflecta packages](https://github.com/Maierhofer-Technology/reflecta-rps10m/releases) · [Epson packages](https://github.com/Maierhofer-Technology/epson-v850/releases) · [Local package tests](docs/bench/2026-12-14-packages.md)

### Capture profiles tested on Intel macOS

| Scanner | Current support |
| --- | --- |
| reflecta RPS 10M | Firmware 1.70. Full-frame 35 mm strips at 1,250 ppi with transport, fine positioning and manual focus. [Mounted positive slides](docs/bench/2026-12-14-recipes.md#reflecta-rps-10m-firmware-170) at 1,250, 2,500 and 5,000 ppi without film movement. |
| Epson Perfection V850 Pro | Firmware 1.11. [Dry film holder](docs/bench/2026-12-14-resolution.md) at 150, 300, 600, 1,200 and 2,400 ppi. The [3,200, 4,800 and 6,400 ppi profiles](docs/bench/2026-12-14-recipes.md) capture only the center 36.58 × 24.38 mm of that area. [Paper photos](#scan-a-paper-photo) on the glass at 300 ppi. Epson 0.1.x packages support offline planning only. |
| Other models | Open a scanner observation to help investigate support. |

The reflecta supports [native RGB + infrared on a strip](#infrared-on-a-film-strip) at 1,250 ppi. The Epson still needs a repeatable infrared selector. Both workflows can use a separately registered infrared image or a two-image HDRi TIFF for repair.

## Scan and organize a roll

1. Click the scanner row with the desired USB location or focus it and press Enter. Use **File → Choose scanner…** to reconnect a restarted scanner in the same tab. Press **Command+T** on macOS or **Ctrl+T** on Windows and Linux to start a second scanner session. Each tab keeps its own scanner, controls, and project folder.
2. In **Position & focus**, align the film, set focus where supported, and make a **Preview scan**. The Epson previews the standard holder field at 150 ppi or takes the matching center crop from a 300 ppi preview. The reflecta displays a reduced preview of its 1250 ppi capture.
3. In **Capture**, set a project folder, filename prefix, and next number. For example, a prefix of `2026-08 Verona Leica M2 FP4` yields `2026-08 Verona Leica M2 FP4 - 001.tiff`. Choose a verified scanner resolution and, optionally, a crop within the captured region in millimeters. **Scan frame** saves the original samples in that area and verifies the TIFF. Use **Scan series…** on the reflecta for a [supervised strip run](#scan-a-strip). **Save folder settings** writes the capture settings, manual focus, and fine-positioning step count to `SilverCraft.toml`.
4. In **Inspect**, use ↑ and ↓ to step through SilverCraft-generated `.tiff` files in the folder. **Density** reads relative RGB optical density over the original transmission samples. **Edit frames…** assigns an estimated analog capture date, renames or numbers one or all project frames, and can increment a complete timestamp by a fixed interval.
5. In **Export**, save a DNG for development. The DNG preserves RGB16 sample values and uses a generic color interpretation for uncalibrated scans. When an infrared plane is available, keep the archive TIFF alongside the DNG to preserve it. **Open Folder** lets you review a folder offline. **Open TIFFs…** opens individual RGB16 files, including legacy `.tif` scans.

## Choose a scan recipe

**Standard** in Capture selects 1,250 ppi for a 35 mm strip, 2,500 ppi for a mounted slide with a current driver, 1,200 ppi for the Epson film holder or 300 ppi for a paper photo. The resolution menu lists only measured choices for the installed driver and medium. Switching Epson sources or holder fields clears the output crop. Check the preview after switching. **Capture details** shows the raster, physical size, pitch, firmware and driver. The TIFF retains the request separately from focus readings. **Inspect** reports the original channel levels and endpoint counts.

For a mounted positive, remove the strip first and insert the slide in the front slot. Refresh the film status. At 1,250 ppi you can choose [100% or 125% relative RGB exposure](docs/bench/2026-12-14-slides.md). The brighter setting can clip highlights. Both 2,500 and 5,000 ppi use 100%. The 5,000 ppi test returned 7,101 × 4,784 pixels in about four minutes. The displayed sampling rate is independent of optical resolving power.

### Compare focus

With a scan folder selected, open **Compare focus** and choose the same detail for both samples. Scan A and B without moving the film. Inspect them side by side at the same scale and save your choice with **Use A** or **Use B**. On the Epson, set the holder height manually and record the marking. A smaller area saves a software crop after the entire field has been read.

The [5,000 ppi strip comparison](docs/bench/2026-12-15.md#stationary-strip-focus-comparison) requires reflecta driver 0.3.0 or later and the measured initial state at index 0. Choose focus 1 or 8 at 100% exposure. Each full RGB16 image takes about 195 MiB and four and a half minutes. Series and infrared use 1,250 ppi.

### Export individual slides or negatives

With Epson driver 0.3.0 or later, remove the white mat and align the dry holder. Use **Film holders → Scan holder…** at 150 or 300 ppi. After saving the overview, choose the [twelve-slide or three-strip layout](docs/bench/2026-12-15.md#epson-dry-holder-fields). Review the selections and margins. For 35 mm color negatives, choose detected frames to split a strip or select whole lanes manually. Confirm the layout and export one numbered RGB16 TIFF per selection. Each crop preserves the original orientation and overview resolution.

### Scan a paper photo

On the Epson, choose **Capture → Scan source → Paper photo**. This option requires a package with the [reflective profile](docs/bench/2026-12-14-recipes.md#reflective-paper-photo) introduced in 0.2.0-dev.4. The fixed field starts at the marked corner of the glass and covers 113.79 × 165.27 mm. A full capture produces a 1,344 × 1,952 RGB16 TIFF at 300 ppi.

1. Remove the film holder. Fit the [white document mat](https://files.support.epson.com/docid/cpd4/cpd41530.pdf#page=39) in the lid with the white side facing the glass.
2. Place one print up to 10 × 15 cm face down in portrait orientation at the [marked corner](https://files.support.epson.com/docid/cpd4/cpd41530.pdf#page=15). Close the lid gently.
3. Use **Preview scan** to check the edges before saving. To return to film, remove the mat, reinstall the holder and select **Film holder**.

### Infrared on a film strip

Use SilverCraft 0.6.0 or later and [reflecta driver 0.2.0](https://github.com/Maierhofer-Technology/reflecta-rps10m/releases/tag/v0.2.0) or later. Reconnect the scanner after updating. With a loaded 35 mm color negative strip, choose **Include infrared** in **Capture** or **Include infrared for every frame** in **Scan series…**. This optional setting lasts for the session. It uses the full 1,775 × 1,196 frame at 1,250 ppi, focus 1 and 100% relative exposure. Disabling it restores the previous crop and focus options. Mounted slides use RGB only.

Each numbered TIFF holds the native RGB16 image and a second Gray16 infrared image. Both are verified before the next advance. SilverCraft stops on a missing or incomplete plane. **Dust & scratches → Automatic** checks registration in 24 regions, then aligns a temporary infrared copy for the mask. If it cannot establish a consistent offset, manual repair remains available. Review the mask before saving a repaired copy. [Tests and limits](docs/bench/2026-12-14-infrared.md)

### Scan a strip

In **Scan series…**, edit **Prefix** and **First number** and check up to three example names. **Start series** applies the changes to the current session. Each saved frame gets one RGB16 TIFF. Existing files, repair sidecars and reserved names are skipped. Preview scans consume no file numbers. To save a second image inside each TIFF, choose **Include infrared for every frame**.

Supervise the reflecta and keep the film path clear. For a 35 mm color negative strip starting at index 0, **Scan series…** uses optical scans to locate the first image. It can advance up to two extra full frames across the leader and make fine adjustments totaling up to 240 motor steps per image. The series stops for inspection if alignment or transport is uncertain.

Choose a known frame count when possible. The open-ended option continues while positions can be confirmed. The film can leave the rollers. **Stop series** finishes the current operation and keeps verified files. The transport index alone cannot establish full coverage, detect a missed exposure, or distinguish a jam from the end of the strip.

## Remove dust and scratches

Open a saved RGB16 TIFF. Select **Dust & scratches** in the workspace switcher.

1. Choose **Heal**, set the brush radius in source pixels, then click a speck or trace a scratch. Zoom with the wheel and hold Space while dragging to pan. **Restore** removes repairs from the painted area.
2. For infrared repair, use a tagged SilverCraft RGB + IR archive. To create one, choose **Pair IR TIFF…** for a separate Gray8 or Gray16 image, or **Use page 2 as IR…** for a two-image HDRi file. Confirm that the IR scan shows the same film at the same scale, orientation and crop. SilverCraft checks the raster layout but cannot align two scans for you. Pairing creates a new archive with its own edit history.
3. Switch between **View infrared** and **Original** to check registration at the same magnification. Enable **Automatic**, adjust **Sensitivity** and review the pink **Mask**. Manual strokes override the automatic mask. Use manual repair when the IR image contains scene detail. Use **Undo** or **Redo** to refine the result.
4. SilverCraft saves each completed edit beside the source, for example in `frame.tiff.repair.json`. Back up this file with the TIFF. **Save copy…** writes a separate verified RGB16 TIFF. Keep the original archive for its unedited samples and infrared plane. The regular **Export** workspace still uses the original samples.

To change the workspace appearance, open **Settings → Workbench** and preview **System**, **Light**, or **Dark**. **Apply** saves your choices and **Cancel** restores the previous appearance.

## Help bring another scanner back

You can contribute a compatible-model report, test a package, document a repeatable result, or work on a Rust issue. Owners can also offer access to a physical scanner for clean-room driver development. The operator can run agreed tests locally. If remote operation would help, open a discussion about an authenticated overlay network to an isolated test computer with operator supervision. That would let the scanner stay on your bench. Use the hardware form to describe the model and how it can be tested. [Offer scanner access](https://github.com/Maierhofer-Technology/SilverCraft/issues/new?template=hardware-access.yml) · [Contributor guide](CONTRIBUTING.md) · [Roadmap](ROADMAP.md)

## Build and automate

The desktop, CLI and MCP server use the same package store and TIFF writer. USB acquisition runs in the selected model's separate Rust worker. The app builds with device features disabled. The repository contains source for building the workers independently. Network downloads use curl. Use `install-rps-driver` or `install-epson-driver` for compatible published packages. The [local build procedure](docs/architecture.md#local-driver-builds) is for development before publication.

```sh
cargo run --locked
cargo run --locked -- export-replay sample.tiff
cargo run --locked -- list-devices
cargo run --locked -- project /absolute/path/to/scans
cargo run --locked -- pair-infrared rgb.tiff ir.tiff paired.tiff
cargo run --locked -- export-repaired paired.tiff automatic.tiff --auto-ir 50
cargo run --locked -- export-repaired frame.tiff edited.tiff
cargo run --locked -- mcp --output-dir /absolute/path/to/scans
```

For a two-image HDRi TIFF, pass the same input path twice to `pair-infrared`. The `--auto-ir` option takes a sensitivity of 1–100 and leaves saved edits untouched. Omit it to render the saved edits. Choose a new filename for each output. A leftover `.repair.json` reserves the old name even if the TIFF has been moved.

For an Epson film holder, use `silvercraft --device <location> scan-epson-v850 <new.tiff> --ppi 600`. MCP exposes the same operation as `scan_epson_holder` with `filename`, `location` and `resolution_ppi`. The default is 300 ppi. The full 2,400 ppi holder raster produces a roughly 310 MiB TIFF and took about three minutes on the test Mac. Opening a scan starts no new exposure.

For a [paper photo](#scan-a-paper-photo), use `silvercraft --device <location> scan-epson-print <new.tiff>` or call `scan_epson_print` with `filename` and `location`. The print command uses the fixed 300 ppi field. It takes no resolution argument.

For a slide, use `silvercraft --device <location> scan-rps10m <new.tiff> --mounted-slide --ppi 1250 --exposure-percent 125`. MCP exposes `scan_current_frame` with `mounted_slide`, `resolution_ppi` and `exposure_percent`. Use `measure-frame <path>` to inspect original RGB16 values.

To request infrared, append `--infrared` to `scan-rps10m <new.tiff>` or `scan-strip <folder> <prefix> <count>`. The corresponding MCP tools `scan_current_frame` and `scan_strip` accept `infrared: true`. The default is RGB only.

For a supervised [strip run](#scan-a-strip) of three images, use `silvercraft --device <location> scan-strip <folder> Frame 3`. MCP uses `scan_strip` with `location`, `prefix` and either `count` or `until_stop: true`. The count refers to saved images. Locating and aligning frames can require additional scans and film movement.

The MCP server uses stdio. Point your client to the SilverCraft executable and pass `mcp --output-dir /absolute/path/to/scans`. Use `list_devices` and `inspect_scanner` to identify a unit. Hardware tools accept the explicit USB `location`. The CLI accepts `--device <location>` before a scanner command. [Design guide](DESIGN.md) · [Architecture](docs/architecture.md) · [Build guide](docs/ci.md) · [Protocol and name research](docs/research.md)

SilverCraft is available under the Apache License 2.0. Packages include third-party notices. [License](LICENSE) · [Dependency notices](THIRD_PARTY.md)
