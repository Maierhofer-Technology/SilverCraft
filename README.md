# reflecta RPS 10M

This Rust backend detects USB family candidates for the reflecta RPS 10M and Pacific Image PrimeFilm XAs. It currently supports discovery and standard USB descriptor inspection. Film capture, calibration, focusing, film advance, and ejection are pending.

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

These endpoint descriptors do not identify the framing, a model inquiry, or the packing of image data. The next bench experiment is to observe a reference driver's identity-only operation on an idle unit. Record the request, reply, status, timeouts, firmware identity, and any physical activity. Repeat after reconnecting. An independent implementer can then reproduce the observed transaction and compare its identity reply before enabling a scan.

Contributors can share redacted identity observations and synthetic protocol fixtures. Keep unrelated USB traffic, serial numbers, vendor files, and personal film images out of shared captures.

The [bench procedure](BENCH.md) covers device-scoped traffic capture, offline identity decoding, and comparison of a physical scan with an independently decoded image export.
