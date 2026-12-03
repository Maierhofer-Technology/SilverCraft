# RPS 10M bench procedure

## What the evidence supports

Our Intel macOS unit exposed a vendor-specific USB interface with bulk endpoints `0x81` and `0x02` and interrupt endpoint `0x83`. The descriptor run identified the USB pair and device revision only. The operator reported that the scanner contained no film. The only device handle opened by our Rust probe was used to read standard descriptors. [Measured descriptors](README.md#device-evidence)

An independent implementation documents an IEEE 1284 bridge between USB vendor-control requests and SCSI commands. Its authors describe their Wireshark sample inquiry as synthetic, built around a different scanner's recorded response. The RPS 10M owner's published model-number observation supplies a comparison point, but does not establish a byte offset or a complete transaction. [Dissector documentation](https://github.com/davide-b/pieusb/blob/104b50c9c3802bc864f7b824af5d0a4f0e00ffc5/wireshark/README.md) · [RPS 10M owner report](https://www.mail-archive.com/sane-devel@alioth-lists.debian.net/msg02858.html)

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

1. Leave the film path empty. Start the isolated capture before opening the reference app's device list. Request identification once, record the displayed identity and any physical motion, then stop capture. Keep preview, calibration, focusing, film advance, and scan operations out of this observation.
2. Pair control submits and completions by URB ID. Record direction, request, value, index, length, status, and timing for the bridge operation. Pair each bulk reply with its command using captured endpoint, completion length, and status. Repeat after reconnecting, with the new bus address. Mark unresolved bytes explicitly.
3. If the wire evidence identifies a standard SCSI INQUIRY with EVPD clear and response format 2, export the reply's first 36 bytes to `inquiry.bin`. Confirm that copied bytes match the complete bulk reply's prefix at the same offsets in both traces. Decode offline with `cargo run --locked --example decode-inquiry -- inquiry.bin`. The parser returns standard vendor, product, and revision strings. It never opens a device. Establish a separate observation for any proposed vendor model discriminator. [Standard INQUIRY layout, table 71](https://www.seagate.com/content/dam/seagate/migrated-assets/staticfiles/support/docs/manual/Interface%20manuals/100293068m.pdf#page=104)
4. Give implementers a short clean-room specification containing the supported exchange, bounded lengths and timeouts, reply comparison, status handling, and evidence dates. Strip serials, bus paths, usernames, and unrelated transfers from shareable observations. Publish only original synthetic fixtures or authorized redacted data.

## Acquire a test frame

1. Start a separate experiment when the operator confirms suitable test film is loaded. Use a project-owned calibration pattern, a blank frame, or film explicitly cleared for the bench. Select one frame and record requested geometry, resolution, source polarity, bit depth, channel layout, exposure, and settings that affect shading and tone. Keep the original trace and image private.
2. Record the acquisition phases, declared transfer sizes, actual completion lengths, row tags or padding, channel order, and any separate infrared plane. Retain the byte counts before and after each documented unpacking operation. Preserve partial, failed, and canceled outcomes separately from complete frames.
3. Compare samples from the independent Rust decoder against the observed data for the exact same pass. Check first and last pixels, row boundaries, a known orientation marker, low bits, and channel order. Read the exported image back with an independent decoder and compare every sample. Repeated optical scans can differ because of noise and exposure drift. Byte-for-byte equality applies to two representations of the same captured frame.
4. Record the reproducible commands, sample counts, image dimensions, and SHA-256 digests of the full private capture and exported pixel plane. Before sharing a fixture, strip identifiers and verify its decoded content; a packet trace of a scan may contain the entire photograph.
