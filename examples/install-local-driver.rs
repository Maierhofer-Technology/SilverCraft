//! Install a trusted local build using the same staged replacement as release packages.
//! This developer utility is separate from the desktop application.
use silvercraft::driver_packages::{Driver, Package, Store};
use std::{io, path::Path};

fn main() -> io::Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [id, version, digest, source] = args.as_slice() else {
        return Err(io::Error::other(
            "Usage: install-local-driver <model-id> <version> <sha256> <worker-path>",
        ));
    };
    let driver = Driver::ALL
        .into_iter()
        .find(|driver| driver.id() == id)
        .ok_or_else(|| io::Error::other("Unknown scanner model."))?;
    let source = Path::new(source);
    let package = Package {
        version: version.clone(),
        size: source.metadata()?.len(),
        sha256: digest.clone(),
    };
    let store = Store::for_user(driver)?;
    let installed = store.install_local(source, package)?;
    let active = store.capture_driver()?;
    if active.package.sha256 != installed.package.sha256 {
        return Err(io::Error::other("The package changed during installation."));
    }
    println!("Installed {} v{}", driver.model(), active.package.version);
    Ok(())
}
