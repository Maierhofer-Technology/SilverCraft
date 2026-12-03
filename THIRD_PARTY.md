# Third-party notices

SilverCraft and its three scanner crates use the Apache License 2.0. Include the project `LICENSE` and `packaging/third-party-notices.txt` with each binary distribution. The latter indexes every registry package in the locked Cargo graph, including build tools and dependencies specific to other platforms. Each entry identifies the declared license, the source of each notice, and the matching text. [Project license](LICENSE) · [Bundled notices](packaging/third-party-notices.txt)

## Fonts and graphics data

The desktop embeds egui's default fonts. Hack includes its own text covering Hack, Bitstream Vera, and DejaVu. Ubuntu Light carries the Ubuntu Font Licence 1.0, Noto Emoji uses the SIL Open Font License 1.1, and Emoji Icon Font ships an MIT notice. The report preserves the supplied font terms and the copyright and trademark records found inside the font files. Keep those notices with the binaries. The report also includes Unicode data terms, copyright declarations in Wayland XML, and notices for Khronos graphics registries. [Upstream font package](https://docs.rs/crate/epaint_default_fonts/0.36.2/source/fonts/)

## Reproduce the notice report

Run the following from the app checkout with Python 3 and Cargo. Cargo verifies fetched crate archives against the locked checksums. The generator then runs offline. It groups identical text once and retains the path or upstream URL associated with each package. Source license text from upstream repositories is pinned to the crate's recorded revision whenever a registry archive omits its own license file. Supplemental documents and their content hashes are checked into the repository. [Generator](packaging/third-party.py) · [Supplemental source records](packaging/third-party-supplement.json)

```sh
cargo fetch --locked
python3 packaging/third-party.py
python3 packaging/third-party.py --check
```

When updating dependencies, inspect changed license expressions, copyright records, font or protocol data, and the actual target linkage. The generator stops when it cannot identify a primary notice for a package. For `dispatch` 0.2.0, the crate manifest identifies Steven Sheldon and declares MIT. The published crate and its recorded upstream revision omit a standalone license text. The report identifies the included SPDX MIT text as a reference copy. [Published manifest](https://docs.rs/crate/dispatch/0.2.0/source/Cargo.toml.orig)

## Linux distribution review

The first Linux build uses X11, including XWayland sessions. The file picker uses the XDG desktop portal. A native Wayland window backend remains a future option. Enabling it in the current winit version would add KDE's `blur.xml`, which declares LGPL-2.1-or-later. SilverCraft's initial Linux target graphs omit that dependency. [KDE blur protocol](https://docs.rs/crate/wayland-protocols-plasma/0.3.12/source/plasma-wayland-protocols/src/protocols/blur.xml)

The egui clipboard backend still brings in standard Wayland libraries, including `wayland-protocols-misc` through Smithay. The miscellaneous protocol archive contains `server-decoration.xml`, which declares LGPL-2.1-or-later separately from the crate's MIT license. The notices include the XML attribution and the LGPL text. Check the linked executable and any separately distributed libraries when preparing a public Linux release. The dependency inventory alone cannot establish the licensing obligations of the final linked artifact. [Protocol declaration](https://docs.rs/crate/wayland-protocols-misc/0.3.12/source/protocols/server-decoration.xml)
