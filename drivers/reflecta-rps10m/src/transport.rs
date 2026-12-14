//! Exclusive access to the measured scanner. Discovery alone never opens the device.
use crate::identity_transaction as transaction;
use crate::inquiry::{self, VendorPrefix};

use nusb::{
    Endpoint, Interface, MaybeFuture,
    descriptors::{ConfigurationDescriptor, DeviceDescriptor, TransferType},
    transfer::{Buffer, Bulk, ControlIn, ControlOut, ControlType, In, Recipient},
};
use std::{
    io,
    time::{Duration, Instant},
};

const HIGH_RES_TOTAL: Duration = Duration::from_secs(300);
pub(crate) const HIGH_RES_CONTROL: Duration = Duration::from_secs(15);
pub(crate) const HIGH_RES_COMPLETION: Duration = Duration::from_secs(16);
const HIGH_RES_BULK: Duration = Duration::from_secs(30);

fn bounded_timeout(
    deadline: Option<Instant>,
    normal: Duration,
    extended: Duration,
) -> io::Result<Duration> {
    let Some(end) = deadline else {
        return Ok(normal);
    };
    let allowed = extended.min(end.saturating_duration_since(Instant::now()));
    if allowed < Duration::from_millis(1) {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "The five-minute scan USB deadline expired.",
        ));
    }
    Ok(allowed)
}

pub(crate) trait Transport {
    fn begin_high_resolution_scan(&mut self) {}
    fn high_resolution_active(&self) -> bool {
        false
    }
    fn write_register(&mut self, request: u8, register: u16, data: &[u8]) -> io::Result<()>;
    fn read_status(&mut self, timeout: Duration) -> io::Result<u8>;
    fn read_bulk(&mut self, length: usize) -> io::Result<Vec<u8>>;
}

const TIMEOUT: Duration = Duration::from_secs(1);

fn matches_layout(device: DeviceDescriptor, config: ConfigurationDescriptor<'_>) -> bool {
    if (device.vendor_id(), device.product_id()) != crate::USB_ID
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

/// One checked INQUIRY allocation and its terminal status timing.
#[derive(Debug)]
pub struct Observation {
    pub packet: Vec<u8>,
    pub status_reads: usize,
    pub elapsed: Duration,
}

/// A descriptor-checked claim. Commands consume it to prevent implicit retries.
pub struct Scanner {
    session: Session,
}

/// The two INQUIRY allocations completed in one claim. Retains exclusive access.
pub struct IdentifiedScanner {
    session: Session,
    header: Observation,
    prefix: Observation,
}

impl Scanner {
    pub fn open_unique() -> io::Result<Self> {
        Ok(Self {
            session: open_scanner(None)?,
        })
    }

    /// Reopen a discovery entry on the same host bus and address.
    /// The caller still has to identify the scanner before using its capabilities.
    pub fn open_at(location: &str) -> io::Result<Self> {
        validate_usb_location(location)?;
        Ok(Self {
            session: open_scanner(Some(location))?,
        })
    }

    pub fn probe_header(mut self) -> io::Result<Observation> {
        let result = transaction::probe(&mut self.session)?;
        self.session.release().map_err(|e| {
            io::Error::new(
                e.kind(),
                format!(
                    "Received header {:02x?}, release failed: {e}",
                    result.packet
                ),
            )
        })?;
        Ok(result)
    }

    pub fn identify(mut self) -> io::Result<IdentifiedScanner> {
        let header = transaction::probe(&mut self.session)?;
        let prefix = transaction::extended_prefix(&mut self.session)
            .and_then(|packet| {
                inquiry::decode_vendor_prefix_0302(&packet.packet)?;
                Ok(packet)
            })
            .map_err(|e| {
                io::Error::new(
                    e.kind(),
                    format!(
                        "First header {:02x?}, vendor prefix failed: {e}",
                        header.packet
                    ),
                )
            })?;
        Ok(IdentifiedScanner {
            session: self.session,
            header,
            prefix,
        })
    }
}

impl IdentifiedScanner {
    pub fn header(&self) -> &Observation {
        &self.header
    }
    pub fn prefix(&self) -> &Observation {
        &self.prefix
    }
    pub fn identity(&self) -> VendorPrefix<'_> {
        inquiry::decode_vendor_prefix_0302(&self.prefix.packet)
            .expect("validated immutable vendor prefix")
    }
    pub fn supports_measured_profile(&self) -> bool {
        matches_scan_identity(&self.identity())
    }

    pub fn release(self) -> io::Result<()> {
        self.session.release()
    }

    pub(crate) fn into_scan_transport(self) -> io::Result<Session> {
        if !matches_scan_identity(&self.identity()) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "The fixed acquisition requires the measured PIE MF Scanner firmware 1.70 and family code 0x0048",
            ));
        }
        Ok(self.session)
    }
}

fn matches_scan_identity(identified: &VendorPrefix<'_>) -> bool {
    identified.discriminator.code == 0x0048
        && identified.identity.vendor == "PIE"
        && identified.identity.product == "MF Scanner"
        && identified.identity.revision == "1.70"
}

pub(crate) struct Session {
    interface: Interface,
    bulk_in: Endpoint<Bulk, In>,
    scan_deadline: Option<Instant>,
}

impl Session {
    pub(crate) fn release(self) -> io::Result<()> {
        drop(self.bulk_in);
        self.interface.release().wait().map_err(io::Error::other)
    }
}

impl Transport for Session {
    fn begin_high_resolution_scan(&mut self) {
        self.scan_deadline
            .get_or_insert_with(|| Instant::now() + HIGH_RES_TOTAL);
    }
    fn high_resolution_active(&self) -> bool {
        self.scan_deadline.is_some()
    }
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
                bounded_timeout(self.scan_deadline, TIMEOUT, HIGH_RES_CONTROL)?,
            )
            .wait()
            .map_err(|e| {
                io::Error::other(format!(
                    "Control OUT {request:02x}/{register:04x} failed: {e}"
                ))
            })
    }

    fn read_status(&mut self, timeout: Duration) -> io::Result<u8> {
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
                bounded_timeout(self.scan_deadline, timeout, timeout.min(HIGH_RES_CONTROL))?,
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

    fn read_bulk(&mut self, length: usize) -> io::Result<Vec<u8>> {
        let buffer = Buffer::new(bulk_capacity(length, self.bulk_in.max_packet_size())?);
        let timeout = if length <= 184 {
            TIMEOUT
        } else {
            Duration::from_secs(5)
        };
        self.bulk_in
            .transfer_blocking(
                buffer,
                bounded_timeout(self.scan_deadline, timeout, HIGH_RES_BULK)?,
            )
            .into_result()
            .map(|b| b.into_vec())
            .map_err(|e| io::Error::other(format!("Bulk read of {length} bytes failed: {e}")))
    }
}

fn bulk_capacity(logical: usize, packet_size: usize) -> io::Result<usize> {
    // The measured reference splits each gate into at most 16 KiB per USB read.
    // The claimed endpoint descriptor fixes the nonzero packet size at 512 bytes.
    if !(1..=16 * 1024).contains(&logical) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Bulk request outside the measured acquisition limits",
        ));
    }
    Ok(logical.next_multiple_of(packet_size))
}

pub use crate::protocol::transport::validate_usb_location;

fn select_device<T>(
    devices: impl Iterator<Item = (String, T)>,
    location: Option<&str>,
) -> io::Result<T> {
    let mut candidates =
        devices.filter(|(address, _)| location.is_none_or(|selected| selected == address.as_str()));
    let (_, info) = candidates.next().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            match location {
                Some(_) => {
                    "No matching scanner at the requested USB location. Refresh the device list."
                }
                None => "No scanner with the measured USB IDs and revision.",
            },
        )
    })?;
    if candidates.next().is_some() {
        return Err(io::Error::other(
            "Multiple matching scanners. Select the intended USB location.",
        ));
    }
    Ok(info)
}

fn open_scanner(location: Option<&str>) -> io::Result<Session> {
    let devices = nusb::list_devices()
        .wait()
        .map_err(io::Error::other)?
        .filter(|d| {
            (d.vendor_id(), d.product_id()) == crate::USB_ID && d.device_version() == 0x0302
        })
        .map(|d| (format!("{}:{}", d.bus_id(), d.device_address()), d));
    let info = select_device(devices, location)?;
    let device = info.open().wait().map_err(io::Error::other)?;
    // A cold-started macOS USB device can still be in the Address state. Check
    // its complete, unique advertised layout before selecting configuration 1.
    let advertised = device
        .configurations()
        .any(|config| matches_layout(device.device_descriptor(), config));
    if !advertised {
        return Err(io::Error::other(
            "USB descriptors differ from the measured layout",
        ));
    }
    if device.active_configuration().is_err() {
        device
            .set_configuration(1)
            .wait()
            .map_err(io::Error::other)?;
    }
    let active = device.active_configuration().map_err(io::Error::other)?;
    if !matches_layout(device.device_descriptor(), active) {
        return Err(io::Error::other("Unexpected active USB configuration"));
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
    Ok(Session {
        interface,
        bulk_in,
        scan_deadline: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn high_resolution_limits_preserve_normal_timeout_and_reject_expired_deadlines() {
        assert_eq!(
            bounded_timeout(None, TIMEOUT, HIGH_RES_CONTROL).unwrap(),
            TIMEOUT
        );
        let full = Some(Instant::now() + HIGH_RES_TOTAL);
        assert_eq!(
            bounded_timeout(full, TIMEOUT, HIGH_RES_CONTROL).unwrap(),
            Duration::from_secs(15)
        );
        assert_eq!(
            bounded_timeout(full, TIMEOUT, HIGH_RES_BULK).unwrap(),
            Duration::from_secs(30)
        );
        let short = Some(Instant::now() + Duration::from_secs(2));
        assert!(bounded_timeout(short, TIMEOUT, HIGH_RES_BULK).unwrap() <= Duration::from_secs(2));
        let elapsed = Some(Instant::now());
        assert_eq!(
            bounded_timeout(elapsed, TIMEOUT, HIGH_RES_CONTROL)
                .unwrap_err()
                .kind(),
            io::ErrorKind::TimedOut
        );
    }

    #[test]
    fn selection_is_exact_and_never_falls_back_to_another_scanner() {
        let inventory = || [("bus:7".to_owned(), 7), ("bus:12".to_owned(), 12)].into_iter();
        assert_eq!(select_device(inventory(), Some("bus:12")).unwrap(), 12);
        assert!(select_device(inventory(), None).is_err());
        assert_eq!(select_device(inventory().take(1), None).unwrap(), 7);
        assert_eq!(
            select_device(inventory().take(1), Some("bus:12"))
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound
        );
        assert!(
            select_device(
                [("bus:7".to_owned(), 1), ("bus:7".to_owned(), 2)].into_iter(),
                Some("bus:7")
            )
            .is_err()
        );
    }

    #[test]
    fn rounds_only_host_capacity_and_bounds_each_bulk_read() {
        assert_eq!(bulk_capacity(5, 512).unwrap(), 512);
        assert_eq!(bulk_capacity(184, 512).unwrap(), 512);
        assert_eq!(bulk_capacity(4640, 512).unwrap(), 5120);
        assert_eq!(bulk_capacity(16384, 512).unwrap(), 16384);
        assert!(bulk_capacity(16385, 512).is_err());
        assert!(bulk_capacity(0, 512).is_err());
    }

    #[test]
    fn scan_identity_guard_checks_the_entire_measured_identity() {
        let mut bytes = [0; 184];
        bytes[..5].copy_from_slice(&inquiry::OBSERVED_HEADER);
        bytes[8..11].copy_from_slice(b"PIE");
        bytes[16..26].copy_from_slice(b"MF Scanner");
        bytes[32..36].copy_from_slice(b"1.70");
        bytes[116] = 0x48;
        assert!(matches_scan_identity(
            &inquiry::decode_vendor_prefix_0302(&bytes).unwrap()
        ));
        for index in [8, 16, 35, 116] {
            bytes[index] ^= 1;
            assert!(!matches_scan_identity(
                &inquiry::decode_vendor_prefix_0302(&bytes).unwrap()
            ));
            bytes[index] ^= 1;
        }
    }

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
