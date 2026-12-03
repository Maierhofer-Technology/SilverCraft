# reflecta RPS 10M

This Rust backend detects USB family candidates for the reflecta RPS 10M and Pacific Image PrimeFilm XAs. It supports discovery and standard USB descriptor inspection. A standalone experimental example can request a five-byte INQUIRY header from the measured revision. Film capture, calibration, focusing, film advance, and ejection are pending.

Place the shared crate in a sibling directory named `scanner-interface`. From this checkout run:

```sh
cargo test --locked --all-targets
cargo clippy --locked --all-targets -- -D warnings
cargo run --locked --example discover
cargo run --locked --example descriptors
```

Discovery only reads the system inventory. The descriptor example opens matching devices to obtain their standard USB configuration descriptors. It neither claims an interface nor issues a vendor command. Access to an open device depends on the platform and its driver binding. [nusb platform notes](https://docs.rs/nusb/)

## Device evidence

An RPS 10M owner reported the USB pair `05e3:0144` and scanner-specific model number `0x0048`. The latter belongs to a separate identification exchange. It is not the standard USB device revision. [Owner's hardware report](https://www.mail-archive.com/sane-devel@alioth-lists.debian.net/msg02858.html)

On December 3, 2026, the Rust probe on Intel macOS observed one attached candidate with the following descriptors. The standard USB descriptors do not contain a manufacturer or product string on this unit.

| Field | Observation |
| --- | --- |
| USB vendor / product | `05e3:0144` |
| USB version / device revision | `0x0200` / `0x0302` |
| Device class / subclass / protocol | `ff/ff/ff` |
| Configuration / interface / alternate setting | `1 / 0 / 0` |
| Interface class / subclass / protocol | `ff/ff/ff` |
| Bulk endpoints | `0x81` IN and `0x02` OUT, each 512-byte maximum packet |
| Interrupt endpoint | `0x83` IN, 1-byte maximum packet |

A separate identity-only bench observation yielded the standard INQUIRY prefix `06 00 02 01 b4`. Its peripheral type is `0x06`, its version byte is `0x02`, and its response format is 1. The device advertised 185 bytes in total. Only the five-byte prefix was verified. The exact product, firmware revision, and scanner-specific model remain unknown.

Decode a separately obtained standard INQUIRY reply offline with `cargo run --locked --example decode-inquiry -- inquiry.bin`. Five bytes suffice for the header. If at least 36 bytes of a format-2 response are available, the tool also reports its standard vendor, product, and revision strings. Interpreting this unit's format-1 identity fields requires a separate complete observation.

## Experimental header probe

The `probe-header` example is a bench tool for the measured bridge revision and descriptor layout. Run it without arguments for help. On an idle, recovered unit with other scanner clients closed, an operator can request one five-byte header with `cargo run --locked --example probe-header -- --execute`. It claims interface 0, checks the command-ready status, gates five bytes, consumes the bulk packet, and reads the completion status before inspecting the header. nusb requires a 512-byte host buffer on this endpoint. A success requires exactly five matching bytes and completion status zero. The example uses one-second transfer timeouts and exits on error. Keep any error and observed scanner state with the bench record before trying another client.

The reference's initial register writes and five-byte header were observed on hardware across separate claims. The final status read came from a simulation. The same-claim sequence and its failure paths have been tested with a fake transport. A normal app launch or enumeration never invokes this example. The example requests neither a second INQUIRY allocation nor a scan, and sends no recovery commands. [Observation and evidence limits](docs/inquiry-observation.md)

Contributors can share redacted identity observations and synthetic protocol fixtures. Keep unrelated USB traffic, serial numbers, vendor files, and personal film images out of shared captures.

The [bench procedure](BENCH.md) covers device-scoped traffic capture, offline identity decoding, and comparison of a physical scan with an independently decoded image export.
