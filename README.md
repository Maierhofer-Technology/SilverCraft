[![CI](https://github.com/Maierhofer-Technology/SilverCraft/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/Maierhofer-Technology/SilverCraft/actions/workflows/ci.yml?query=branch%3Amain) [![Latest release](https://img.shields.io/github/v/release/Maierhofer-Technology/SilverCraft?label=release)](https://github.com/Maierhofer-Technology/SilverCraft/releases/latest) [![Downloads](https://img.shields.io/github/downloads/Maierhofer-Technology/SilverCraft/total?label=downloads)](https://github.com/Maierhofer-Technology/SilverCraft/releases) [![Apache-2.0 license](https://img.shields.io/badge/license-Apache--2.0-blue)](LICENSE) [![GitHub stars](https://img.shields.io/github/stars/Maierhofer-Technology/SilverCraft?style=flat)](https://github.com/Maierhofer-Technology/SilverCraft/stargazers)

# SilverCraft

SilverCraft is open-source film and slide scanner software for macOS, Windows, and Linux, focused on capturing and preserving the original scanner samples. Native USB capture profiles for the reflecta RPS 10M and Epson Perfection V850 Pro have been tested on Intel macOS. SilverCraft saves scans as RGB16 TIFFs and verifies the samples by reading them back. An archive TIFF can also retain a separate infrared image when one is available.

Use **Transmission** to inspect the negative. The optional positive proof is a quick framing preview. For negative inversion, color correction, and development, export a linear RGB DNG to LightCraft or a dedicated negative converter.

[Download the latest release](https://github.com/Maierhofer-Technology/SilverCraft/releases/latest) · [Report an issue](https://github.com/Maierhofer-Technology/SilverCraft/issues/new/choose) · [Join the discussion](https://github.com/Maierhofer-Technology/SilverCraft/discussions) · [Support on Ko-fi](https://ko-fi.com/maierhofertechnology)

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

## Scanner compatibility

Use **Scanner drivers…** in SilverCraft to find your model. **Description** opens the selected driver's README. **Refresh catalog** retrieves new listings independently of app updates and uses the last available list offline. **Check for driver updates** looks for compatible packages from each worker's release feed. [reflecta RPS 10M driver releases](https://github.com/Maierhofer-Technology/reflecta-rps10m/releases) · [Epson V850 driver releases](https://github.com/Maierhofer-Technology/epson-v850/releases)

| Scanner | Current support |
| --- | --- |
| reflecta RPS 10M | Firmware 1.70 was tested on an Intel Mac at 1250 ppi, including RGB16 capture, film transport, fine positioning, and manual focus. |
| Epson Perfection V850 Pro | Native USB RGB16 capture of the measured dry-holder area at 150 and 300 ppi on firmware 1.11. The downloadable planning worker also covers reflective crops and the optional fluid mount. |
| Other models | Open a scanner observation to help investigate support. |

Native infrared capture on both scanners is still under investigation.

## Scan and organize a roll

1. On **Choose a scanner**, click **Refresh USB** and select the unit by USB location. Use **Scanner drivers…** to install the reflecta RPS 10M worker. Search by model, short name, or USB ID. Driver updates are separate from app updates. Press **Command+T** on macOS or **Ctrl+T** on Windows and Linux to start another scanner session. Each tab keeps its own scanner, controls, and project folder.
2. In **Position & focus**, align the film, set focus where supported, and make a **Preview scan**. The Epson scans at 150 ppi for previews. The reflecta displays a reduced preview of its 1250 ppi capture.
3. In **Capture**, set a project folder, filename prefix, and next number. For example, a prefix of `2026-08 Verona Leica M2 FP4` yields `2026-08 Verona Leica M2 FP4 - 001.tiff`. Choose a supported optical resolution and, optionally, a crop within the captured region in millimeters. **Scan frame** saves the original samples in that area and verifies the TIFF. **Scan series…** on the reflecta starts at a manually aligned full frame and advances between scans. **Save folder settings** writes the capture settings, manual focus, and fine-positioning step count to `SilverCraft.toml`.
4. In **Inspect**, use ↑ and ↓ to step through SilverCraft-generated `.tiff` files in the folder. **Density** reads relative RGB optical density over the original transmission samples. **Edit frames…** assigns an estimated analog capture date, renames or numbers one or all project frames, and can increment a complete timestamp by a fixed interval.
5. In **Export**, save a DNG for development. The DNG preserves RGB16 sample values and uses a generic color interpretation for uncalibrated scans. When an infrared plane is available, keep the archive TIFF alongside the DNG to preserve it. **Open Folder** lets you review a folder offline. **Open TIFFs…** opens individual RGB16 files, including legacy `.tif` scans.

## Help bring another scanner back

You can contribute a compatible-model report, test a package, document a repeatable result, or work on a Rust issue. Owners can also offer access to a physical scanner for clean-room driver development. The operator can run agreed tests locally. If remote operation would help, open a discussion about an authenticated overlay network to an isolated test computer with operator supervision. That would let the scanner stay on your bench. Use the hardware form to describe the model and how it can be tested. [Offer scanner access](https://github.com/Maierhofer-Technology/SilverCraft/issues/new?template=hardware-access.yml) · [Contributor guide](CONTRIBUTING.md) · [Roadmap](ROADMAP.md)

## Build and automate

The desktop runs the installed reflecta worker for USB operations. The CLI and MCP server also provide the in-process Rust acquisition path for development. Both paths use the same capture code and TIFF writer. This checkout includes the scanner crates. Network downloads use curl.

```sh
cargo run --locked
cargo run --locked -- export-replay sample.tiff
cargo run --locked -- project /absolute/path/to/scans
cargo run --locked -- mcp --output-dir /absolute/path/to/scans
```

The MCP server uses stdio. Point your client to the SilverCraft executable and pass `mcp --output-dir /absolute/path/to/scans`. Use `list_devices` and `inspect_scanner` to identify a unit. Hardware tools accept the explicit USB `location`. The CLI accepts `--device <location>` before a scanner command. [Design guide](DESIGN.md) · [Architecture](docs/architecture.md) · [Build guide](docs/ci.md) · [Protocol and name research](docs/research.md)

SilverCraft is available under the Apache License 2.0. Packages include third-party notices. [License](LICENSE) · [Dependency notices](THIRD_PARTY.md)
