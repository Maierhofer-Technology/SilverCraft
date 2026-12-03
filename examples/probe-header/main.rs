//! Opt-in bench diagnostic. Never start a transfer while discovering devices.
#![forbid(unsafe_code)]

mod transaction;

use nusb::{
    Endpoint, Interface, MaybeFuture,
    descriptors::{ConfigurationDescriptor, DeviceDescriptor, TransferType},
    transfer::{Buffer, Bulk, ControlIn, ControlOut, ControlType, In, Recipient},
};
use std::{ffi::OsStr, io, time::Duration};
use transaction::Transport;

const TIMEOUT: Duration = Duration::from_secs(1);
const USAGE: &str = "probe-header --execute\nRun one experimental five-byte inquiry on the matching idle scanner. Close other scanner clients first.";

fn matches_layout(device: DeviceDescriptor, config: ConfigurationDescriptor<'_>) -> bool {
    if (device.vendor_id(), device.product_id()) != reflecta_rps10m::USB_ID
        || device.device_version() != 0x0302
        || device.usb_version() != 0x0200
        || (device.class(), device.subclass(), device.protocol()) != (0xff, 0xff, 0xff)
        || device.manufacturer_string_index().is_some()
        || device.product_string_index().is_some()
        || device.num_configurations() != 1
        || config.configuration_value() != 1
        || config.num_interfaces() != 1
    {
        return false;
    }
    let mut settings = config.interface_alt_settings();
    let Some(interface) = settings.next() else {
        return false;
    };
    if settings.next().is_some()
        || interface.interface_number() != 0
        || interface.alternate_setting() != 0
        || (
            interface.class(),
            interface.subclass(),
            interface.protocol(),
        ) != (0xff, 0xff, 0xff)
        || interface.num_endpoints() != 3
    {
        return false;
    }
    let mut endpoints: Vec<_> = interface
        .endpoints()
        .map(|ep| (ep.address(), ep.transfer_type(), ep.max_packet_size()))
        .collect();
    endpoints.sort_by_key(|ep| ep.0);
    endpoints
        == [
            (0x02, TransferType::Bulk, 512),
            (0x81, TransferType::Bulk, 512),
            (0x83, TransferType::Interrupt, 1),
        ]
}

struct ClaimedScanner {
    interface: Interface,
    bulk_in: Endpoint<Bulk, In>,
}

impl Transport for ClaimedScanner {
    fn write_register(&mut self, request: u8, register: u16, data: &[u8]) -> io::Result<()> {
        self.interface
            .control_out(
                ControlOut {
                    control_type: ControlType::Vendor,
                    recipient: Recipient::Device,
                    request,
                    value: register,
                    index: 0,
                    data,
                },
                TIMEOUT,
            )
            .wait()
            .map_err(|e| {
                io::Error::other(format!(
                    "Control OUT {request:02x}/{register:04x} failed: {e}"
                ))
            })
    }

    fn read_status(&mut self) -> io::Result<u8> {
        let bytes = self
            .interface
            .control_in(
                ControlIn {
                    control_type: ControlType::Vendor,
                    recipient: Recipient::Device,
                    request: 0x0c,
                    value: 0x84,
                    index: 0,
                    length: 1,
                },
                TIMEOUT,
            )
            .wait()
            .map_err(|e| io::Error::other(format!("Status read failed: {e}")))?;
        match bytes.as_slice() {
            [status] => Ok(*status),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Status read returned {} bytes, expected one", bytes.len()),
            )),
        }
    }

    fn read_bulk_packet(&mut self) -> io::Result<Vec<u8>> {
        // nusb requires a whole packet of host capacity. The bridge gate requests five bytes.
        let buffer = Buffer::new(self.bulk_in.max_packet_size());
        self.bulk_in
            .transfer_blocking(buffer, TIMEOUT)
            .into_result()
            .map(|b| b.into_vec())
            .map_err(|e| io::Error::other(format!("Bulk header read failed: {e}")))
    }
}

fn execute() -> io::Result<()> {
    let mut candidates = nusb::list_devices()
        .wait()
        .map_err(io::Error::other)?
        .filter(|d| {
            (d.vendor_id(), d.product_id()) == reflecta_rps10m::USB_ID
                && d.device_version() == 0x0302
        });
    let info = candidates.next().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "No scanner with the measured USB IDs and revision",
        )
    })?;
    if candidates.next().is_some() {
        return Err(io::Error::other(
            "Multiple matching scanners. Connect only the unit under test.",
        ));
    }
    let device = info.open().wait().map_err(io::Error::other)?;
    let config = device.active_configuration().map_err(io::Error::other)?;
    if !matches_layout(device.device_descriptor(), config) {
        return Err(io::Error::other(
            "USB descriptors differ from the measured layout",
        ));
    }
    let interface = device.claim_interface(0).wait().map_err(io::Error::other)?;
    if interface.get_alt_setting() != 0 {
        return Err(io::Error::other(
            "The active interface alternate setting differs from the measured layout",
        ));
    }
    let bulk_in = interface
        .endpoint::<Bulk, In>(0x81)
        .map_err(io::Error::other)?;
    let mut usb = ClaimedScanner { interface, bulk_in };
    let observation = transaction::probe(&mut usb)?;
    drop(usb.bulk_in);
    usb.interface.release().wait().map_err(io::Error::other)?;
    let header = reflecta_rps10m::inquiry::decode_header(&observation.header)?;
    println!(
        "Header: {:02x?}\nPeripheral type: 0x{:02x}\nVersion byte: 0x{:02x}\nResponse format: {}\nAdvertised response length: {} bytes\nObserved completion status: 0x{:02x}\nVerified scanner model: unknown",
        observation.header,
        header.peripheral_type,
        header.version,
        header.response_format,
        header.advertised_total_length,
        observation.completion
    );
    Ok(())
}

fn main() -> io::Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match args.as_slice() {
        [flag] if flag == OsStr::new("--execute") => execute(),
        [] => {
            println!("{USAGE}");
            Ok(())
        }
        [flag] if flag == OsStr::new("--help") || flag == OsStr::new("-h") => {
            println!("{USAGE}");
            Ok(())
        }
        _ => Err(io::Error::new(io::ErrorKind::InvalidInput, USAGE)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_the_exact_measured_configuration_and_device_revision() {
        let mut dev = [
            18, 1, 0, 2, 255, 255, 255, 64, 0xe3, 5, 0x44, 1, 2, 3, 0, 0, 0, 1,
        ];
        let mut cfg = [
            9, 2, 39, 0, 1, 1, 0, 0x80, 50, 9, 4, 0, 0, 3, 255, 255, 255, 0, 7, 5, 0x81, 2, 0, 2,
            0, 7, 5, 0x02, 2, 0, 2, 0, 7, 5, 0x83, 3, 1, 0, 1,
        ];
        let accepts = |dev: &[u8], cfg: &[u8]| {
            matches_layout(
                DeviceDescriptor::new(dev).unwrap(),
                ConfigurationDescriptor::new(cfg).unwrap(),
            )
        };
        assert!(accepts(&dev, &cfg));
        dev[12] = 3;
        assert!(!accepts(&dev, &cfg));
        dev[12] = 2;
        cfg[22] = 64;
        assert!(!accepts(&dev, &cfg));
    }
}
