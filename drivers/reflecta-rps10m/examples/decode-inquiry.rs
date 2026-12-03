use std::fs::File;
use std::io::{self, Read};

use reflecta_rps10m::inquiry::{decode, decode_header};

fn main() -> io::Result<()> {
    let path = std::env::args_os().nth(1).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Pass a binary standard INQUIRY response file",
        )
    })?;
    let mut prefix = Vec::with_capacity(36);
    File::open(path)?.take(36).read_to_end(&mut prefix)?;
    let header = decode_header(&prefix)?;
    println!(
        "Peripheral type: 0x{:02x}\nVersion byte: 0x{:02x}\nResponse format: {}\nAdvertised response length: {} bytes\nVerified scanner model: unknown",
        header.peripheral_type,
        header.version,
        header.response_format,
        header.advertised_total_length
    );
    if header.response_format == 2 && prefix.len() == 36 {
        let identity = decode(&prefix)?;
        println!(
            "Vendor: {}\nProduct: {}\nRevision: {}",
            identity.vendor, identity.product, identity.revision
        );
    }
    Ok(())
}
