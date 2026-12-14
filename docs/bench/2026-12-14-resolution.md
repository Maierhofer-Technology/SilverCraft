# Epson holder resolution and repair checks

The SilverCraft 0.3.1 development build used the same Intel macOS bench and Epson GT-X980 identity, B8 level, firmware 1.11, and bulk USB layout as the [December 8 dry-holder run](2026-12-08-native-epson.md). All captures were new, top-left RGB16 TIFFs. The app retained 300 ppi as the default and 150 ppi for positioning.

## Physical acquisition

The driver derives the resolution, offset, extent and line count from the [published ESC/I parameter fields](https://stephan.win31.de/perf1200.pdf#page=53) and the [framing rules](https://stephan.win31.de/perf1200.pdf#page=13). That specification describes an earlier scanner. Agreement with both measured low-resolution parameter blocks and headers was checked in synthetic tests before testing higher resolutions on the attached device. The physical area was held at about 70.44 × 86.02 mm. The driver requires an exact parameter readback and matching geometry, then checks each block and its status byte. An unknown resolution fails before USB access.

| Resolution | Device origin in pixels | Raster | Verified RGB samples | RGB correlation range |
| ---: | ---: | ---: | ---: | ---: |
| 600 ppi | 1,086 × 2,528 | 1,664 × 2,032 | 10,143,744 | 0.99791–0.99794 |
| 1,200 ppi | 2,172 × 5,056 | 3,328 × 4,064 | 40,574,976 | 0.99702–0.99760 |
| 2,400 ppi | 4,344 × 10,112 | 6,656 × 8,128 | 162,299,904 | 0.99474–0.99677 |

The first 600 ppi start returned status 0x92. No output file was created. A separate attempt after a wait passed the identity and readiness checks and completed in approximately 31 seconds. The 1,200 ppi run took about 56 seconds. A warm-up issue is possible. The cause of the rejected start remains unknown. No driver path replays the start command.

The final driver decodes each block into the destination sample buffer. A 2,400 ppi run took 185 seconds and yielded a 324,602,780-byte TIFF. A separate MCP stdio invocation of `scan_epson_holder` verified another 10,143,744 samples at 600 ppi, with correlations of 0.99583–0.99598. The four Epson files retained 223,162,368 RGB samples in total.

The application compared all decoded samples with the acquired buffer. An independent LibTIFF reader checked the dimensions, resolution, top-left orientation, sample depth and contiguous RGB layout. For each channel, the higher-resolution samples were averaged in square cells to the 300 ppi grid and compared with the earlier capture by Pearson correlation. Two 300 ppi captures gave 0.99654–0.99690. This supports a consistent field of view and orientation on this target. It does not measure optical resolving power or guarantee subpixel registration.

## Infrared and repair

A separate review of the December 8 observations confirmed one 832 × 1,016 grayscale candidate with eight bits per sample. The setup included an unexplained additional exchange. On that reference pair, the strongest whole-frame gradient match was at zero integer displacement, but local shifts were inconsistent. Neither optical registration nor spectral identity is established. An asymmetric target with known infrared transmission and repeated captures is needed before treating a native second pass as registered infrared.

For a reproducible synthetic file check, a 4,608 × 960 linear RGB ramp contained isolated dark specks and a narrow scratch across 2,008 pixels. A second page supplied an aligned infrared mask. At sensitivity 50 the automatic repair restored the known clean values of all three channels exactly. An independent LibTIFF comparison found no changed samples outside the defects. This is a simple interpolation case. It does not predict performance on textured film.

## RPS 10M follow-up

After approximately 18 minutes without a capture, the reflecta reported the measured loaded state before a new attempt. The unit rejected optical start with status 0x02. Byte 6 of the film status remained 0x4d even after byte 5 returned to zero. Read-only checks over more than a minute did not clear it. A later request stopped at the film check. Neither attempt published a TIFF or requested film transport. The association with elapsed time is unproven.

The operator restarted the scanner and confirmed the strip. Discovery found a different USB location. The first status request still showed the specific startup state. The installed 0.3.1 CLI used `scan-rps10m` with `--focus 1`. The gate check and scan took approximately 45 seconds. The scanner reported focus 1 before exposure and 0 after acquisition. SilverCraft preserved the mismatch in the report. It verified all 6,368,700 RGB samples. LibTIFF independently decoded the 1,775 × 1,196 top-left RGB16 image at 1,250 ppi.

The 0.3.2 built-in driver uses the same readback before optical start for ordinary loaded-strip captures. This checks focus and relative index without requesting an additional focus change. A synthetic change of index, unexpected focus, nonzero byte 5 or flag 0x4d blocks optical start. A rejected start is never repeated. This additional check does not establish a remedy for the 0x02 rejection.

The local 0.3.2 test executable acquired another frame with the default focus on the same loaded strip. The complete capture took 23 seconds and passed the same TIFF checks. The [0.4.0 package tests](2026-12-14-packages.md) cover the subsequent move to separate driver installations.
