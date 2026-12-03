# RPS 10M family inquiry observations

Observed December 3, 2026 on Intel macOS 15.8.3. The scanner operator identified the unit as a reflecta RPS 10M. The external reference was the published pieusb 0.4.0 wheel on PyUSB 1.3.1. The observer recorded calls at the public USB transport boundary of the documented device-list operation. A separate simulation used a fabricated peripheral and disabled native USB backends. [Reference API](https://pypi.org/project/pieusb/0.4.0/)

## Initial physical prefix

The unit enumerated as `05e3:0144`, `bcdDevice=0302`, with a vendor-specific interface, configuration 1, interface 0, alternate 0. Endpoint `81` is bulk IN with a 512-byte maximum packet. Product and manufacturer USB string indexes are zero. Querying the current configuration and claiming interface 0 preceded the control transfers. No configuration change occurred. Register values and byte strings below are hexadecimal.

1. A one-byte write uses request type `40`, request `0c`, index `0000`, and the selected register as wValue. Each byte below is a separate transfer with a one-byte successful completion.
2. The reference sent two nearly identical groups. For each, it wrote `ff aa 55 00 ff 87 78 X` in succession to register `0088`, wrote `05 04` to `0087`, then wrote `ff` to `0088`. The first group's X was `30`; the second's was `e0`. About 3–4 ms elapsed between the submission of X and `05`; ordinary submits were roughly 0.6–1.2 ms apart in this one recording. These intervals include host scheduling and transfer completion. They establish neither minimum delays nor general timing requirements.
3. The reference wrote `12 00 00 00 05 00` to register `0085`, one byte per transfer. A one-byte vendor IN request of type `c0`, request `0c`, wValue `0084`, index zero returned `01`.
4. A single vendor OUT request of type `40`, request `04`, wValue `0082`, index zero, with payload `00 00 00 00 05 00 00 00` completed with count 8.
5. The observer stopped inadvertently before submitting the pending bulk IN read because the library supplied an endpoint object instead of an integer. The reference released interface 0. Another device-list attempt timed out partway through the second command and the reference's built-in recovery also timed out. A separate, explicitly authorized 1-second read of exactly five bytes from endpoint `81` then succeeded and released the interface. The returned bytes were `06 00 02 01 b4`. A third reference attempt timed out on its first vendor write. Its process exited. The scanner did not return a full device identity in any of these runs.

In this initial run the five-byte header indicated peripheral device type 6 and a response data format nibble of 1. Byte four is `b4`. The standard additional-length interpretation would yield 185 bytes in total. The Rust decoder can report the header for response format 1. Its standard vendor and product field decoder is restricted to format 2. These five bytes did not reach the vendor, product, or firmware fields. The later 184-byte physical observation below established those fields for this unit.

## Reference procedure on a simulated peripheral

The mock presented the real five-byte header. All bytes after it were deliberately synthetic. The mock returned status `01` after command submission and `00` after consuming the requested bulk data. Native USB backends, dynamic USB-library opens, and native USB device discovery were disabled. This session establishes what the reference requested under those assumptions. It does not establish a hardware response or firmware-specific model-code layout.

1. After its first five-byte read, the reference issued the same one-byte status IN (`c0/0c/0084/0000`) and accepted `00`.
2. To request more data it repeated only the group ending in `e0`, then sent `12 00 00 00 b8 00` to `0085` one byte at a time.
3. After receiving `01` from `0084`, it sent `00 00 00 00 b8 00 00 00` using `40/04/0082/0000`, and read exactly `b8` (184) bytes on `81`. It read status again, accepted `00`, and released the interface. The full requested length is the measured reference choice for this synthetic case. No general length formula has been established across devices.

## Implementation boundary

The initial physical evidence supported tests for the five-byte header and bounded discovery prefix. Complete both the requested bulk transfer and its completion-status read in the same claimed session on future normal tests. Incomplete handshakes may survive process exit and interfere with later clients. Keep identity distinct from optical acquisition and film movement. Each additional operation requires its own observations. Never replay a partial transcript during automatic GUI discovery.

## Model discriminator in simulated replies

With all USB access replaced by the synthetic peripheral, changing only two bytes of a fabricated 184-byte reply changed the public model classification. First, writing each byte's own index to all extension offsets identified candidate offsets 116 and 117. Four targeted trials then verified the endian order. Offsets below are zero-based. The vendor identification field still contained only a fabricated lab label.

| Bytes 116 and 117 | Reference's reported classification |
| --- | --- |
| `23 34` | Unknown, model `3423` |
| `34 23` | Unknown, model `2334` |
| `48 00` | RPS 10M / PrimeFilm XAs family |
| `00 48` | Unknown, model `4800` |

This supports a conditional decoder for the observed **reference** model discriminator when enough reply bytes are available. Reading these offsets requires at least 118 bytes. The separately published owner observation agrees on the expected RPS code; the initial physical five-byte reply did not reach that field. [Independent owner measurement](https://www.mail-archive.com/sane-devel@alioth-lists.debian.net/msg02858.html)

## Physical 184-byte reference prefix

A later acquisition pass on the same USB bridge yielded the header `06 00 02 01 b4` and then the 184-byte vendor prefix within one claim. Both commands produced statuses `01 03 00`. The prefix reported `PIE` at offset 8, `MF Scanner` at 16, firmware `1.70` at 32, and `48 00` at offsets 116–117. The product field used trailing NUL padding. This independently matches the family discriminator observed in the reference simulation. The operator identified the physical unit as a reflecta RPS 10M. The device-reported family code also covers the PrimeFilm XAs. The allocation ended one byte before the header's advertised total length.

An earlier native five-byte Rust probe reached the bulk read and observed completion status `03`. A simulation verified that four consecutive `03` statuses cause only additional reads of vendor status register `0084` until `00`. The Rust driver now bounds this polling by count and elapsed time. It validates the complete header transaction before beginning the optional second allocation. [Native diagnostic commands](../README.md#experimental-identity-diagnostics)

The subsequent native Rust acquisition passed the descriptor, five-byte header, 184-byte vendor prefix, text, firmware, and family checks before capturing the current frame on this physical unit. It produced 1,775 × 1,196 RGB16 pixels (6,368,700 samples). The capture CLI did not log intermediate identity statuses. The `01 03 00` sequences above come from the separate reference acquisition.
