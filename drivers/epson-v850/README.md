# Epson Perfection V850 Pro

This Rust backend discovers candidates for the Epson Perfection V800, V850 Pro, and GT-X980 family and validates offline scan plans for the V850 Pro. The family shares USB ID `04b8:0151`. Device capture and control of the transparency unit require an independently verified protocol. [SANE hardware catalog](https://www.sane-project.org/sane-mfgs.html)

## Install with SilverCraft

Open **Scanner drivers…** in a compatible SilverCraft version to install or update the offline planning worker. Native capture is pending. [Driver releases](https://github.com/Maierhofer-Technology/epson-v850/releases) contain workers for Intel and ARM on macOS, Windows, and Linux, plus `SHA256SUMS`.

Place the shared crate in a sibling directory named `scanner-interface`. Run the following in this checkout:

```sh
cargo test --locked --all-targets
cargo clippy --locked --all-targets -- -D warnings
cargo run --locked --example discover
cargo run --locked --example plan
cargo run --locked --bin silvercraft-epson-v850 -- --plan fluid-mount negative 29100 38500 60000 66000 2400 rgb-ir16
```

## Scan planning

`ScanPlan` takes an arbitrary rectangular crop in micrometers on a bed view with its origin at the upper left. It checks the bed bounds and the crop size for the requested source and rounds the output pixel bounds outward. The film holders describe how the media is mounted. A crop can include the frame, border, or several neighboring frames within the recorded source limits. The plan reports its sample byte count without allocating image data.

| Source | Available scan-plan geometry |
| --- | --- |
| Reflective | Scan bed up to 8.5 × 11.7 in |
| Dry film holder | 35 mm strips, mounted 35 mm slides, 120 medium format, or 4 × 5 in sheet film within a maximum 5.9 × 9.74 in optical aperture |
| Film area guide | Oversize film up to 8 × 10 in |
| Epson fluid mount | Maximum 5.9 × 9.74 in optical aperture for film up to 5 × 9 in |

The dimensions limit the planned crop size. The source-specific optical origin and resolution-dependent camera geometry still require a physical observation. The advertised output resolution range is 25 through 12,800 ppi. [Epson specifications](https://epson.com/For-Work/Scanners/Photo-and-Graphics/Epson-Perfection-V850-Pro-Photo-Scanner/p/B11B224201) · [General specifications](https://files.support.epson.com/docid/cpd4/cpd41530.pdf#page=99) · [Fluid-mount instructions](https://files.support.epson.com/docid/cpd4/cpd41530/source/scanners/source/placing_originals/tasks/using_fluid_mount_pv800_v850.html)

Plans preserve positive or negative polarity and request RGB16 or, for holder and fluid modes, RGB16 with a separate IR16 plane. Bench verification needs to establish the sensor's native infrared support, sample encoding, and pixel registration. The planner reports raw infrared as unverified for reflective scanning and the film area guide. Epson documents that its DIGITAL ICE feature is unavailable in film-area-guide mode. [Epson film-area-guide instructions](https://files.support.epson.com/docid/cpd4/cpd41530/source/scanners/source/placing_originals/tasks/placing_film_area_guide_pv800_v850.html)

## Passive device evidence

On December 8, 2026, the macOS I/O Registry on an Intel Mac listed `Epson Perfection V850`, USB vendor and product `04b8:0151`, and USB device revision `0x0100`. A read-only extended identity query returned command level B8, model `GT-X980`, and firmware `1.11`. The experimental native path checks this identity and the observed USB configuration before attempting a measured holder profile. The 300 ppi profile uses device pixel origin `(543, 1264)` and yields an 832 × 1016 RGB16 raster. The 150 ppi profile uses `(272, 632)` and yields a 416 × 508 RGB16 raster. Infrared registration and acquisition remain separate bench work. [Epson V800/V850 operating guide](https://files.support.epson.com/docid/cpd4/cpd41530/helpcontents.html)

The protocol implementation draws on the independently observed USB exchange and the manufacturer's description of the extended command framing in sections 3.3 and 4.30–4.34. [Epson ESC/I command specification](https://stephan.win31.de/perf1200.pdf#page=13)

Contributions can include device-detection reports, source-selection observations, and synthetic row-layout fixtures. Remove serial numbers and personal image data before sharing evidence.
