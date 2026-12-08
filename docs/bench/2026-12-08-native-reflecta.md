# Reflecta capture and recovery on Intel macOS

The RPS 10M reported model `0x0048` and firmware `1.70`. The first native acquisition attempt with a loaded strip returned `0x02` at the scan start command. The device still replied to a read-only query and reported `0x4d` in the film flags byte. Its physical Eject button did not respond. The meaning of the extra `0x40` bit is unknown.

After the operator power-cycled the scanner and reinserted the test strip, the first status read differed from the measured loaded profile at zero-based offset 5. A subsequent read returned the measured loaded state. SilverCraft acquired one RGB16 frame at 1250 ppi without requesting a frame advance. The TIFF writer verified all 6,368,700 samples. LibTIFF confirmed 1,775 × 1,196 pixels with a resolution of 1,250 pixels per inch on both axes, giving a captured area of 36.068 × 24.303 mm.

The scanner reported focus 15 before exposure and 0 after exposure. It continued to answer read-only requests after the completed scan and reported the original relative film index. This run establishes a successful recovery sequence for this attempt. The earlier failure's cause and infrared capture remain unverified. [Prior reflecta transport observations](2026-12-03.md#native-film-acquisition-and-frame-indexing)

A separate desktop tab then connected through the installed reflecta worker and captured another RGB16 TIFF with the same geometry and resolution. The Epson tab remained open in the same window. LibTIFF confirmed the desktop output's geometry and format.

A two-frame series initially saved its first RGB16 TIFF. The status command before film advance returned `0x08` where the transport expected `0x01`. The worker submitted no movement request, and SilverCraft retained the TIFF and stopped. A later read-only query returned the original loaded state and relative index zero. The observed exchange does not establish a meaning for `0x08`.

SilverCraft now waits briefly for a readable film status before asking the worker to advance. The repeated two-frame test saved both full-gate RGB16 TIFFs at 1250 ppi. The scanner reported relative index zero before the series and one afterward. That verifies one frame advance between the captures. The test started at the film leader and verifies transport and saving. Automatic image-boundary detection remains open.
