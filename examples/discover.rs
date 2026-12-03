use std::io;

fn main() -> io::Result<()> {
    let inventory = scanner_interface::list_usb_devices()?;
    let mut count = 0;
    for device in inventory
        .iter()
        .filter(|device| epson_v850::matches(device))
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
        "{count} Epson V800/V850/GT-X980 family candidate(s) in {} USB device(s)",
        inventory.len()
    );
    Ok(())
}
