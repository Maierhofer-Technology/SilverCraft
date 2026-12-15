# RPS 10M bench procedure

## What the evidence supports

On Intel macOS, the owner-identified scanner presented USB `05e3:0144`, device revision `0x0302`, and one vendor-specific interface. A physical reference run obtained 184 of the 185 bytes advertised by standard INQUIRY. Its vendor, product, firmware, and family discriminator were `PIE`, `MF Scanner`, `1.70`, and `0x0048`. An independent physical reference pass observed one 1,250 ppi RGB16 acquisition of the current film gate. The independent Rust path subsequently acquired the same current-gate geometry on this physical scanner and saved 6,368,700 RGB16 samples from a single native pass. Earlier descriptor-only and interrupted five-byte runs remain useful for diagnosing discovery and partial transactions. [Device measurements](README.md#device-evidence) · [Identity observations](docs/inquiry-observation.md)

## Isolate the capture

1. Use a bench machine with a supported capture interface. Connect the scanner directly, let it enumerate, record its physical label and the reference app and OS versions, and close other scanning clients. Keep the notes and original trace in a private directory outside the repository.
2. On Linux, run `lsusb -d 05e3:0144` and record the current bus and device address. Select the corresponding `usbmonN` interface in `dumpcap -D`. Check its link type with `dumpcap -i usbmonN -L`. The example below applies only to Linux USB monitor headers and illustrates decimal bus 4, address 9. Replace both numbers after every reconnect. [Linux usbmon binary header](https://docs.kernel.org/usb/usbmon.html)

   ```sh
   umask 077
   dumpcap -i usbmon4 -f 'link[11] = 9' -s 0 -a duration:30 -w identity.pcapng
   tshark -n -r identity.pcapng -T fields -e usb.bus_id -e usb.device_address | sort -u
   ```

   The offset selects the device address before packets reach the trace file. The result should contain exactly the expected bus and address. The filter was tested offline on synthetic USB_LINUX_MMAPPED records with three different addresses. Use the fixture-sized test before capturing on a new setup. If capture filtering is unavailable, use a dedicated controller with only the scanner connected.

3. On Windows, configure the USBPcap interface for the scanner's root hub, select the scanner in the attached-device list, and disable capture of unrelated or newly attached devices. Run a short inventory capture and confirm the resulting addresses as above. On macOS, the initial bench had no USB capture interface listed by `dumpcap -D`. The Linux procedure or a dedicated Windows USBPcap bench can observe the protocol without changing the Mac's security configuration. [USBPcap setup](https://desowin.org/usbpcap/tour.html) · [Wireshark USB capture](https://wiki.wireshark.org/CaptureSetup/USB)

## Identify the scanner

1. Record whether the film path is empty or loaded. Start the isolated capture before opening the reference app's device list. Request identification once, record the displayed identity and any physical motion, then stop capture. Keep preview, calibration, focusing, film advance, and scan operations out of this observation.
2. Pair control submits and completions by URB ID. Record direction, request, value, index, length, status, and timing for the bridge operation. Pair each bulk reply with its command using captured endpoint, completion length, and status. Repeat after reconnecting, with the new bus address. Mark unresolved bytes explicitly.
3. If the wire evidence identifies a standard SCSI INQUIRY with EVPD clear and response format 2, export the reply's first 36 bytes to `inquiry.bin`. Confirm that copied bytes match the complete bulk reply's prefix at the same offsets in both traces. Decode offline with `cargo run --locked --example decode-inquiry -- inquiry.bin`. The parser returns standard vendor, product, and revision strings. It never opens a device. Establish a separate observation for any proposed vendor model discriminator. [Standard INQUIRY layout, table 71](https://www.seagate.com/content/dam/seagate/migrated-assets/staticfiles/support/docs/manual/Interface%20manuals/100293068m.pdf#page=104)
4. Give implementers a short clean-room specification containing the supported exchange, bounded lengths and timeouts, reply comparison, status handling, and evidence dates. Strip serials, bus paths, usernames, and unrelated transfers from shareable observations. Publish only original synthetic fixtures or authorized redacted data.

## Acquire a test frame

1. Start a separate experiment when the operator confirms suitable test film is loaded. Use a project-owned calibration pattern, a blank frame, or film explicitly cleared for the bench. Select one frame and record requested geometry, resolution, source polarity, bit depth, channel layout, exposure, and settings that affect shading and tone. Keep the original trace and image private.
2. Record the acquisition phases, declared transfer sizes, actual completion lengths, row tags or padding, channel order, and any separate infrared plane. Retain the byte counts before and after each documented unpacking operation. Preserve partial, failed, and canceled outcomes separately from complete frames.
3. Compare samples from the independent Rust decoder against the observed data for the exact same pass. Check first and last pixels, row boundaries, a known orientation marker, low bits, and channel order. Read the exported image back with an independent decoder and compare every sample. Repeated optical scans can differ because of noise and exposure drift. Byte-for-byte equality applies to two representations of the same captured frame.
4. Record the reproducible commands, sample counts, image dimensions, and SHA-256 digests of the full private capture and exported pixel plane. Before sharing a fixture, strip identifiers and verify its decoded content; a packet trace of a scan may contain the entire photograph.

## Mounted slide experiment

On December 14, 2026, the operator confirmed a positive slide in the front slot of the RPS 10M running firmware 1.70. Two read-only `DD` checks returned `00 00 00 00 50 00 01 01`. With the slide removed, two checks returned `00 00 00 00 50 00 00 01`. Reinserting the slide restored the first response twice. These are status observations on one unit. The meaning of `50`, the optical focus, and the behavior of other mounts remain unverified. The earlier left-exit observation below is a separate state.

On that same unit, a single mounted positive slide capture with worker 0.1.1-dev.2 completed in about 21 seconds. The scanner reported `00 00 00 00 50 00 01 01` at both checks. The saved TIFF preserved all 6,368,700 RGB16 samples. Independent LibTIFF inspection confirmed the orientation tag, 1,775 × 1,196 dimensions and 1,250 ppi resolution. With the slide still in place, three read-only checks returned `00 00 00 03 50 00 01 01`. After removal, two checks returned `00 00 00 03 50 00 00 01`. Reinsertion restored `00 00 00 00 50 00 01 01` twice. The meaning of the changed fourth byte remains unknown.

A second independent 0.1.1-dev.2 capture after reinsertion started from `00 00 00 00 50 00 01 01` and completed through SilverCraft's MCP entry point. The application verified all 6,368,700 samples again. One `DD` request immediately after saving returned status `08`. Two further checks about 16 seconds later returned `00 00 00 03 50 00 01 01`. This timing does not establish a minimum wait.

For an operator-approved optical experiment, use the separate `capture_mounted` operation once with the front-mounted test slide and the strip path clear. Worker 0.1.1-dev.3 requires two identical readings of one of the observed occupied states in one claim, before configuration and after setup of the existing 1,250 ppi RGB16 profile. A transition between the two occupied responses also stops capture. It sends no `D1` focus or transport request. It attempts optical start at most once and checks the usual calibration transfers, geometry, sample lengths, and tagged rows. A failed gate check or rejected start ends the experiment. Inspect the scanner after it stops. Do not retry automatically.

Verify a completed frame against all 6,368,700 samples read back from the TIFF and check orientation, focus, clipping, and framing locally. Keep a separate record of each outcome. Synthetic tests cover both occupied states, transitions during setup, and guard failures. The subsequent exposure trial below started from the observed post-scan state.

## Mounted slide relative exposure

On December 14, 2026, an independent observer compared the public `pieusb` 0.4.0 exposure controls against a synthetic device. Changing `exp_rel_r`, `exp_rel_g`, and `exp_rel_b` together from 100 to 125 changed byte 6 of the eight-byte data payload in three `0A` writes with selector `13` and channel keys `02`, `04`, and `08`. The selector `14` payloads retained 100. The `DC` payload was unchanged. These byte positions are zero-based, and the percentages are decimal.

One operator-approved physical trial applied just those three changes on the same stationary positive slide at 1,250 ppi on firmware 1.70. The status before and after the trial was `00 00 00 03 50 00 01 01`. No `D1` was issued. All 6,368,700 RGB16 samples were verified. After alignment, the center-region mean ratios for the 125% pass relative to the 100% pass were 1.212555 for red, 1.250859 for green, and 1.257561 for blue. The reported maxima were at most 43,344 and no sample reached full scale. These measurements describe this slide and scanner. They establish neither a calibrated response nor a general proportionality law.

The driver accepts only the two measured percentages for mounted slides and applies one value to all three channels. Strip capture retains 100%. Both mounted settings require two identical observed slide states in the same claim and issue no focus or transport request. Synthetic tests compare every command at the two percentages and reject transitions between recognized slide states before optical start.

## Mounted slide at 2500 ppi

On December 14, 2026, the initial 2,500 ppi attempt stopped after calibration rows when the next control transfer was canceled. The cause remains unknown. No image was saved and the command was never replayed. After a restart, firmware 1.70 reported `00 00 e3 00 50 01 01 07` before settling. The operator confirmed two readings of `00 00 e3 00 50 00 01 07` with the slide present, two of `00 00 e3 00 50 00 00 07` with the slot empty and two of the occupied response after reinsertion. The third and eighth bytes differ from the earlier slot profile. The driver accepts only the exact observed settled responses.

An independent observation on a synthetic device associated 2,500 ppi with bytes 2 and 3 of the `15` payload, little-endian. An isolated native experiment changed just those bytes in the 100% profile and extended transfer timeouts after two identical occupied checks. It sent no `D1` and started optics once. The TIFF verified all 25,474,800 samples at 3,550 × 2,392 RGB16 and retained 3,550 calibration columns. Two subsequent checks with the slide still present returned `00 00 e3 03 50 00 01 07`.

The high-resolution path limits control transfers to 15 seconds, completion phases to 16 seconds and bulk transfers to 30 seconds. A five-minute USB deadline covers optical start through the final transfer. Identification and profile setup retain the original timing. The driver requires the exact geometry and calibration width from the successful pass and permits 2,500 ppi only for a mounted slide at 100%. Single-unit verification leaves repeatability and cross-platform behavior open.

On a later December 14 restart with the positive slide inserted, three stable readings returned `00 00 e3 00 50 00 01 17`. The operator removed the slide and confirmed two empty readings of `00 00 e3 00 50 00 00 17`. Reinsertion restored the occupied response twice. After a separate interrupted experiment with the slide still in place, one status command returned `02`. Three subsequent readings returned `00 00 e3 03 50 00 01 17`. No corresponding empty state with the fourth byte `03` has been established. The driver still requires identical occupied readings on both sides of profile setup.

## Mounted slide at 5000 ppi

On December 14, 2026, an initial attempt stopped on 7,101 selected calibration columns instead of the projected 7,100. A subsequent geometry check returned 7,101 × 4,784 with 14,202 payload bytes per channel row. Neither incomplete attempt was retried automatically.

The successful isolated native pass on firmware 1.70 took 241 seconds including file verification. It checked the same occupied response `00 00 e3 03 50 00 01 17` before and after setup. It used the 100% RGB profile with the 5,000 ppi value in the `15` payload, the high-resolution timeouts above, no `D1` and one optical start. The TIFF verified all 101,913,552 RGB16 samples and retained 7,101 shading columns. The driver requires the exact measured dimensions, row size and a single contiguous span of 7,101 selected sensor columns. It preserves those columns in sensor order and leaves the RGB samples unchanged. Equal widths alone do not establish physical registration, optical resolving power or repeatability. This observation covers one positive mounted slide on one unit.

## Infrared strip capture

A local SilverCraft bench record from December 8, 2026 documents a stationary strip on firmware 1.70. Manual focus 1 was observed before exposure and 0 afterward at the original index. A native 1,250 ppi acquisition took 38.05 seconds. An independent offline recheck on December 14 reproduced the archived RGB16 and IR16 planes sample for sample. The 16,992,768 image bytes contained 1,196 rows each of `RR`, `GG`, `BB` and `II`. Each tagged row had 3,550 payload bytes. The paired output held 6,368,700 interleaved RGB samples and 2,122,900 separate infrared samples. Calibration rows alone would not demonstrate an infrared image channel.

An independent observer compared RGB16 and RGB16 + IR16 using the public [pieusb 0.4.0](https://pypi.org/project/pieusb/0.4.0/) interface against a simulated device on December 14. The only setup difference was zero-based byte 4 of the 16-byte `15` payload, changing from `80` to `90`. Channel setup still used keys 2, 4 and 8. The 140 calibration rows and mask were unchanged. The worker requests 18 image blocks of 255 rows and one of 194 rows. Row tags determine channel order across block boundaries. Counts, width and height must agree exactly with the measured profile.

A new native acquisition on December 14 using the 0.2.0 development worker took 39 seconds. The scanner reported relative index 4 before and after the exposure. Focus was 1 before optics and 0 afterward, with no release warning. After the JSON header the worker returned exactly 16,983,200 bytes. The paired output contained 6,368,700 RGB16 samples and 2,122,900 IR16 samples. No transport command was issued.

These checks establish sample layout. A test target with shared visible and infrared landmarks is still needed to verify optical registration and any displacement across the field. Keep host processing separate from the original paired samples. No new capability is implied for mounted slides or other resolutions.

## Verify film transport

On December 3, 2026, the operator reinserted a strip and obtained status `00 00 00 00 1e 00 0d 01`. After a scan, byte 3 went from 0 to 1 with the film still at relative index 0. A native next request (`D1` with payload `04 01 00 00`) then changed `00 00 00 01 1e 00 0d 01` to `00 00 01 00 1e 00 0d 00`. The operator facing the scanner saw the loaded strip travel exactly one frame to the right as the relative index changed from 0 to 1. A preceding native previous request (`05 01 00 01`) at index 0 had left the index unchanged. Repeated images showed the same scratch pattern. The driver now checks the index boundary before sending that request. A previous step from an index greater than zero has been exercised in simulation and still needs independent physical confirmation.

An earlier native next request while the film extended from the left exit produced visible leftward movement. Byte 2 stayed at 225. The reference reports both medium and filmstrip carrier absent for the observed status `00 00 e1 03 00 00 08 00`. A physical acquisition succeeded at that gate. The driver permits this exact response only for a current-gate scan. Raw status alone cannot tell which photograph is in the viewing window.

Independent reference simulation exposed the single-request sequence in both directions. It read eight status bytes with `DD`, set the default focus to 1 with `D1` payload `10 01 00 00`, waited for readiness, and read `DD` again. The reference's advance action then issued one `D1` with `04 01 00 00`. Its rewind action used `05 01 00 01`. After the request, the reference polled TEST UNIT READY and read `DD` again. Readiness could yield `08` and repeat TEST UNIT READY. The four-byte payloads all used CDB `D1 00 00 00 04 00`.

After family identification, the standalone status diagnostic in 0.1.1-dev.3 checks readiness before requesting `DD` once. The existing bounded TEST UNIT READY sequence allows up to 16 checks, one second apart while readiness returns `08`. Other errors stop the query. A failed `DD` is never resubmitted. The internal status reads for acquisition, focus, and film movement retain their existing sequences. The loaded profile requires both medium and filmstrip indicators (byte 6 bits `0x01` and `0x04`, isolated by independent single-bit simulation). The observed full flags byte was `0x0d` at relative indices 0 and 1, then `0x1d` at index 2, `0x15` at index 3, and `0x35` at index 4. Medium and carrier remain present in all four flag combinations. The other observed bits vary with strip position. The relative index is byte 2. The reference reports byte 3 as focus and byte 4 as maximum focus, 30 on this unit. For the earlier profile with the measured last byte 0 or 1, the driver accepts all relative indices and focus through 30. A movement requires the loaded profile both before and after initialization. In preparation, the driver uses the current focus setting when it is positive and the reference default of 1 when the unit reports zero. The driver issues one movement request, waits for readiness, and returns both raw status readings. At relative index 0 it rejects Previous and at 255 it rejects Next. A disconnect or timeout after submission leaves position uncertain.

For an optical comparison, record the starting position of a known strip in the physical viewing window. Compare the gate or independent images before and after exactly one operator-selected request. The RPS 10M manual describes automatic centering after loading a strip in the left entrance, physical forward/reverse controls, and a separate slide slot. The XAs manual illustrates the difference between single-frame and eject controls in CyberView. Keep the film photographs private. [reflecta RPS 10M owner's manual, film loading and controls](https://www.scanexperte.de/uploads/1/1/6/7/11672625/rps10m-mehrsprachig_bedienungsanleitung.pdf#page=8) · [PrimeFilm XAs owner's manual, pages 8–10 and 24](https://www.scanace.com/archive/scanner/XAs/PrimeFilm%20XAs_User%20Manual_2021.pdf)

On December 14, 2026, following the mounted slide session, a freshly loaded strip twice returned `00 00 00 00 1e 00 0d 17`. Three readings after a focus request of 1 returned `00 00 00 01 1e 00 0d 17`. The driver recognizes these two exact additional responses at index zero. The last byte had also been `17` with the slide inserted and removed. Its meaning is unknown. A different focus, flag or index with this final byte requires a separate observation.

### December 15, 2026 — strip insertion and focus

The operator confirmed the leader of the same Kodak Gold strip at relative index 0 on one reflecta RPS 10M running firmware 1.70. Each status query returned eight `DD` bytes, shown here in hexadecimal. Times are CET.

| Observation | DD response | Result |
| --- | --- | --- |
| Standalone status at 13:38:56, 13:40:22, 13:40:23 and 13:44:50 | `00 00 00 00 1e 00 0d 07` | Index 0, focus 0 |
| Readback after one `D1` focus request for position 1, then two standalone checks one second apart | `00 00 00 01 1e 00 0d 07` | Index 0, focus 1 on all three readings |

The first test worker rejected the unfamiliar focus readback. The operator checked the status without repeating the focus request. No film movement or exposure was requested in this check. Focus positions and strip indices are device counts. These observations establish no physical distance or sharpness.

Version 0.2.1-dev.1 accepts only these two complete additional strip responses. The meaning of the final byte remains unknown. Neither reading establishes a later index, the number of frames remaining, or a physical end-of-strip indicator.

For a strip series test, confirm the number of available frames and path clearance at the gate. Record the settled relative index before each capture at 1,250 ppi and 100% relative exposure. Verify the saved TIFF and confirm the same index again before calling `advance_from` with that index. The new operation uses the measured Next sequence. Synthetic fixtures cover a stale initial index, an index change during preparation, one confirmed advance, an unchanged index, and a disconnect after submission. Confirm the neighboring index and physical placement before continuing. The observed flags do not establish the remaining frame count. Never repeat an unconfirmed step automatically.

## Fine positioning

On December 3, 2026, an offline observation of the public reference API's USB boundary found a film offset using CDB `D1 00 00 00 04 00`. The payload was `00 <count> 00 00` toward Next and `01 <count> 00 00` toward Previous, followed by TEST UNIT READY polling. Each count from 1 through 10 and representative counts through 255 produced one command in each direction. The nominal mechanical step is 1/240 inch (about 0.106 mm).

The driver checks readiness and the loaded-film status before sending one command for the requested count. The guarded `nudge_from` operation also checks the requested relative index immediately before that command in the same claim. A mismatch prevents movement. After submission, no failure triggers a second movement. The response confirms only acknowledgment and retention of the loaded index. On December 14, 2026, two guarded Next requests took a strip from relative index 0 to 1 and then 2. At index 2 the optical edge was measured near column 834 in the 1,250 ppi raster. One guarded eight-step fine movement toward Next placed that same edge near column 785, a shift of 49 pixels toward decreasing x. This is a relative observation on one strip. Measure the result again after a direction change, since backlash can change the displacement. Afterward it checks readiness and the same loaded relative index. The operator checks film clearance and observes actual displacement and backlash at the gate. Retention through a scan, frame move, or reloading requires separate observation. After a disconnect or unexpected status, inspect the gate before requesting another movement.

## Verify manual focus

The public reference reported the selectable range as 1–30 from the loaded RPS profile. In reference simulation, setting focus 15 read `DD` and sent one `D1 00 00 00 04 00` with data `10 0f 00 00`. It then polled TEST UNIT READY. Values 1 and 30 produced the corresponding second payload byte. The reference rejected 0 and 31 after reading the status, before sending a setting. In a separate simulated acquisition, changing the configured scan focus from 1 to 15 changed this same byte and left the other 2,079 transfers intact. A standalone focus command did not alter the reference's saved scan option. The transport's preparation also used the configured focus value.

In the first physical manual-focus capture, the scanner reported position 1 before optics and returned the complete 6,368,700-sample RGB16 image. The immediate post-scan `DD` command initially reported bridge status `03` and that run ended without a final focus observation. The updated driver waits for scanner readiness after the last pixel transfer. Once the `DD` command is submitted, it polls the status register while the data phase is pending, then opens the bulk gate only after `01`. The polling limit is 64 reads or two seconds. A simulator test covers a busy scanner followed by delayed `DD` data readiness and confirms a single `DD` submission.

The native manual capture checks the reported focus after settling and before starting optics, then again after the last image transfer. Both readings must match the request and relative strip index for `matched_before_and_after()` to return true. A pre-scan mismatch prevents exposure. An unavailable or different post-scan position is reported alongside the completed image. Bench confirmation of these readbacks establishes two observation times. Use a fine-detail test target to evaluate sharpness at different settings.

A cold restart on this Intel Mac left the bridge without an active USB configuration. SilverCraft checked its unique advertised layout, set configuration 1, then identified the device and reported the loaded strip at index 0. On this unit an eight-step fine movement produced a 48–49 pixel displacement of the same photographic edge at 1250 ppi. The next full frame step preserved fine registration. A manual setting of 15 was read back before the optical capture; the scanner returned to position 0 after capture. Preserve both observations with the file.

## December 15, 2026 · possible end of strip

On the RPS 10M, firmware 1.70, a three-exposure 35 mm color negative with
leader reported DD byte 6 as 0x0d, 0x0d, 0x1d, 0x15, 0x35 at positions
0–4. A six-exposure monochrome negative without that leader reported
0x0d, 0x0d, 0x1d, 0x1d, 0x15, 0x35 at positions 0–5. The operator
identified the last complete photograph independently on each strip.
0x35 was stable before and after the last scan in both runs. Neither
run advanced beyond the last image. Manual ejection of the first strip
returned the exact empty state 00 00 04 03 1e 00 24 00 twice.

Treat 0x35 on a settled loaded strip as a reason to block automatic
advance and alignment while retaining current-frame acquisition. The
off-by-one difference in the two terminal indices rules out a fixed
frame number. These trials do not establish the meaning of every bit,
remaining film length, or behavior with long trailers and unusual cuts.

The operator reports automatic ejection through the left exit at
restart. After the interrupted high-resolution trial the device moved
to a new USB address. The reloaded strip reported relative index 0,
although it had been at 5 before the restart. Recheck the film, the
device identity and optical alignment before requesting another scan.

## High-resolution strip capture

On December 15, 2026, an isolated native Rust test on an RPS 10M with
firmware 1.70 first attempted a full-field 5,000 ppi RGB16 strip capture
at relative index 5. After about 130 seconds a READ command (0x08)
received status 0x08 instead of 0x01. The test stopped without replay
or a TIFF. The failing block was not recorded.

After restart and reinsertion, two stationary passes on the same frame
started at exact DD status `00 00 00 00 1e 00 0d 17`. The test read
this status before and after setup, requested absolute focus once,
then checked that only byte 3 changed to the requested value. Each
pass used one optical start, 100% relative exposure, no film movement
and a 150 ms pause after each of 57 completed image blocks.

| Requested focus | Before exposure | After capture | Relative index before and after | Duration |
|---|---|---|---|---|
| 1 | 1 | 0 | 0 | 267.5 s |
| 8 | 8 | 0 | 0 | 273.5 s |

Both passes returned 7,101 × 4,784 pixels and 7,101 shading columns.
Each TIFF was decoded and all 101,913,552 RGB16 samples matched its
acquisition buffer. The original DD status returned after each pass.
The timing and starting position both changed after the failed trial.
These observations cannot establish the cause of the busy response,
the best focus setting, or the physical registration of shading columns.
Other strip positions, partial scans and infrared at this resolution
remain unverified.
