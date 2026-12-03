use std::io;

fn main() -> io::Result<()> {
    let inventory = scanner_interface::list_usb_devices()?;
    let mut count = 0;
    for device in inventory
        .iter()
        .filter(|device| reflecta_rps10m::matches(device))
    {
        println!(
            "Family candidate {:04x}:{:04x} at {} ({})",
            device.vendor_id,
            device.product_id,
            device.location,
            device
                .product_name
                .as_deref()
                .unwrap_or("no cached product name")
        );
        count += 1;
    }
    println!(
        "{count} reflecta RPS 10M / PrimeFilm XAs family candidate(s) in {} USB device(s)",
        inventory.len()
    );
    Ok(())
}
