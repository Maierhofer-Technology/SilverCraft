use std::fs::File;
use std::io::{self, Read};

fn main() -> io::Result<()> {
    let path = std::env::args_os().nth(1).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Pass a binary standard INQUIRY response file",
        )
    })?;
    let mut prefix = [0; 36];
    File::open(path)?.read_exact(&mut prefix)?;
    let identity = reflecta_rps10m::inquiry::decode(&prefix)?;
    println!(
        "Vendor: {}\nProduct: {}\nRevision: {}",
        identity.vendor, identity.product, identity.revision
    );
    Ok(())
}
