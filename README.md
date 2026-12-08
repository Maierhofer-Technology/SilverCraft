# SilverCraft

SilverCraft brings older film and slide scanners back into a modern workflow. It archives the original 16-bit transmission samples and exports linear RGB DNG for development in LightCraft. The preview can show a positive proof while the archive retains the scanner samples, including a separate infrared plane when available.

[Download the latest release](https://github.com/Maierhofer-Technology/SilverCraft/releases/latest) · [Report an issue](https://github.com/Maierhofer-Technology/SilverCraft/issues/new/choose) · [Join the discussion](https://github.com/Maierhofer-Technology/SilverCraft/discussions) · [Support on Ko-fi](https://ko-fi.com/maierhofertechnology)

![SilverCraft scanner picker showing the USB refresh control and offline project shortcuts](docs/media/scan-workspace.png)

## Install

[Download the installer for your operating system and CPU](https://github.com/Maierhofer-Technology/SilverCraft/releases/latest).

| System | Install | Portable download |
| --- | --- | --- |
| macOS | Open the Intel or Apple Silicon DMG and drag SilverCraft to Applications. The app bundle is ad-hoc signed. | ZIP |
| Windows | Run the x86-64 or ARM64 Setup executable to install for your user account. | ZIP |
| Linux | Install the AMD64 or ARM64 Debian package on a compatible system such as Ubuntu 24.04. The desktop uses X11 or XWayland. | TAR.GZ |

Verify packages with the release's `SHA256SUMS`. SilverCraft checks for a newer stable app release at startup when enabled in Settings. Use **File → Search for Updates…** to check manually. On macOS, the app verifies the new bundle, replaces a writable installed copy, and relaunches. Windows and Linux use their verified platform installers.

Use **Scanner drivers…** in SilverCraft to install or update the worker for your platform. Each worker has its own release schedule. [reflecta RPS 10M driver releases](https://github.com/Maierhofer-Technology/reflecta-rps10m/releases) · [Epson V850 driver releases](https://github.com/Maierhofer-Technology/epson-v850/releases)

| Scanner | Current support |
| --- | --- |
| reflecta RPS 10M | Firmware 1.70 was tested on an Intel Mac at 1250 ppi, including RGB16 capture, film transport, fine positioning, and manual focus. |
| Epson Perfection V850 Pro | USB family discovery and a downloadable offline planning worker for reflective crops, film holders, and the optional fluid mount. Native image acquisition is pending. |
| Other models | Open a scanner observation to help investigate support. |

## Scan and organize a roll

1. On **Choose a scanner**, click **Refresh USB** and select the unit by USB location. Use **Scanner drivers…** to install the reflecta RPS 10M worker. Search by model, short name, or USB ID. Driver updates are separate from app updates. Press **Command+T** on macOS or **Ctrl+T** on Windows and Linux to start another scanner session. Each tab keeps its own scanner, controls, and project folder.
2. In **Position & focus**, align the film gate, set focus, and make a **Preview scan**. The first release draws a reduced in-memory preview from the verified 1250 ppi optical profile.
3. In **Capture**, set a project folder, filename prefix, and next number. For example, a prefix of `2026-08 Verona Leica M2 FP4` yields `2026-08 Verona Leica M2 FP4 - 001.tiff`. **Scan frame** writes and verifies the current frame at full captured resolution. **Save folder settings** saves these settings, manual focus, and the fine-positioning step count in `SilverCraft.toml`.
4. In **Inspect**, use ↑ and ↓ to step through SilverCraft-generated `.tiff` files in the folder. **Density** reads relative RGB optical density over the original transmission samples. **Edit frames…** assigns an estimated analog capture date, renames or numbers one or all project frames, and can increment a complete timestamp by a fixed interval.
5. In **Export**, save a DNG for development. The DNG preserves RGB16 sample values and uses a generic color interpretation for uncalibrated scans. The archive TIFF retains the separate infrared plane. **Open Folder** lets you review a folder offline. **Open TIFFs…** opens individual RGB16 files, including legacy `.tif` scans.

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
