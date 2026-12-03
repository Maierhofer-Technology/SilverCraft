//! Collects standard USB descriptors for a bench observation. No interface
//! is claimed and no scanner-specific command or endpoint transfer is issued.
use nusb::MaybeFuture;
use std::io;

fn main() -> io::Result<()> {
    let devices = nusb::list_devices().wait().map_err(io::Error::other)?;
    let mut count = 0;
    for info in devices.filter(|d| (d.vendor_id(), d.product_id()) == reflecta_rps10m::USB_ID) {
        count += 1;
        println!(
            "USB {:04x}:{:04x}, USB version {:04x}, device revision {:04x}, class {:02x}/{:02x}/{:02x}",
            info.vendor_id(),
            info.product_id(),
            info.usb_version(),
            info.device_version(),
            info.class(),
            info.subclass(),
            info.protocol()
        );
        let device = info.open().wait().map_err(io::Error::other)?;
        for config in device.configurations() {
            println!("Configuration {}", config.configuration_value());
            for interface in config.interface_alt_settings() {
                println!(
                    "  Interface {} alt {}, class {:02x}/{:02x}/{:02x}",
                    interface.interface_number(),
                    interface.alternate_setting(),
                    interface.class(),
                    interface.subclass(),
                    interface.protocol()
                );
                for endpoint in interface.endpoints() {
                    println!(
                        "    Endpoint 0x{:02x}, {:?}, max packet {} bytes",
                        endpoint.address(),
                        endpoint.transfer_type(),
                        endpoint.max_packet_size()
                    );
                }
            }
        }
    }
    println!("{count} candidate(s)");
    Ok(())
}
