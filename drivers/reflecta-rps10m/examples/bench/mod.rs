//! Presentation for the two opt-in INQUIRY bench commands.
use reflecta_rps10m::transport::{Observation, Scanner};
use std::{ffi::OsStr, io};

fn execute(include_vendor_prefix: bool) -> io::Result<()> {
    let scanner = Scanner::open_unique()?;
    if !include_vendor_prefix {
        return print_header(&scanner.probe_header()?);
    }
    let identified = scanner.identify()?;
    print_header(identified.header())?;
    let extended = identified.prefix();
    let vendor = identified.identity();
    println!(
        "Vendor prefix: {} of 185 advertised bytes\nCompletion status: 0x00 after {} reads ({:?})\nVendor: {}\nProduct: {}\nFirmware: {}\nReference discriminator: 0x{:04x}\nReference family: {}",
        extended.packet.len(),
        extended.status_reads,
        extended.elapsed,
        vendor.identity.vendor,
        vendor.identity.product,
        vendor.identity.revision,
        vendor.discriminator.code,
        vendor.discriminator.family.unwrap_or("unknown")
    );
    identified.release()
}

fn print_header(observation: &Observation) -> io::Result<()> {
    let header = reflecta_rps10m::inquiry::decode_header(&observation.packet)?;
    println!(
        "Header: {:02x?}\nPeripheral type: 0x{:02x}\nVersion byte: 0x{:02x}\nResponse format: {}\nAdvertised response length: {} bytes\nCompletion status: 0x00 after {} reads ({:?})\nVerified scanner model: unknown",
        observation.packet,
        header.peripheral_type,
        header.version,
        header.response_format,
        header.advertised_total_length,
        observation.status_reads,
        observation.elapsed
    );
    Ok(())
}

pub(super) fn run(include_vendor_prefix: bool) -> io::Result<()> {
    let usage = if include_vendor_prefix {
        "identify-prefix --execute\nRun a five-byte inquiry followed by a 184-byte vendor prefix on the matching idle scanner. Close other scanner clients first."
    } else {
        "probe-header --execute\nRun one experimental five-byte inquiry on the matching idle scanner. Close other scanner clients first."
    };
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match args.as_slice() {
        [flag] if flag == OsStr::new("--execute") => execute(include_vendor_prefix),
        [] => {
            println!("{usage}");
            Ok(())
        }
        [flag] if flag == OsStr::new("--help") || flag == OsStr::new("-h") => {
            println!("{usage}");
            Ok(())
        }
        _ => Err(io::Error::new(io::ErrorKind::InvalidInput, usage)),
    }
}
