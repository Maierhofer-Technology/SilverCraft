//! One observed Epson V850 holder crop over the Epson ESC/I extended protocol.
use super::PixelRect;
use nusb::{
    Endpoint, MaybeFuture,
    descriptors::{ConfigurationDescriptor, DeviceDescriptor, TransferType},
    transfer::{Buffer, Bulk, Completion, In, Out},
};
use scanner_interface::RawFrame;
use std::{
    io,
    time::{Duration, Instant},
};

/// Device pixel rectangle for the observed 300 ppi 46 × 107 mm holder origin.
pub const HOLDER_300PPI: PixelRect = PixelRect {
    x: 543,
    y: 1_264,
    width: 832,
    height: 1_016,
};
/// Device pixel rectangle for the observed 150 ppi holder preview of the same crop.
pub const HOLDER_150PPI: PixelRect = PixelRect {
    x: 272,
    y: 632,
    width: 416,
    height: 508,
};

const USB_ID: (u16, u16) = (0x04b8, 0x0151);
const USB_REVISION: u16 = 0x0100;
const PACKET_SIZE: usize = 512;
const COMMAND_TIMEOUT: Duration = Duration::from_secs(3);
const SCAN_TIMEOUT: Duration = Duration::from_secs(90);

const EXTENDED_ID: [u8; 2] = [0x1c, 0x49];
const STATUS: [u8; 2] = [0x1c, 0x46];
const INITIALIZE: [u8; 2] = [0x1b, 0x40];
const SET_PARAMETERS: [u8; 2] = [0x1c, 0x57];
const SET_FOCUS: [u8; 2] = [0x1b, 0x70];
const HOLDER_FOCUS: [u8; 1] = [0x59];
const READ_PARAMETERS: [u8; 2] = [0x1c, 0x53];
const START_CAPTURE: [u8; 2] = [0x1c, 0x47];
const ACK: [u8; 1] = [0x06];
const READY: [u8; 16] = [0x01, 0, 0x80, 0, 0, 0, 0, 0, 0, 0x80, 0, 0, 0, 0, 0, 0];
const HOLDER_READY: [u8; 16] = [0x01, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x80, 0, 0, 0, 0, 0, 0];

// Matches the observed 64-byte parameter block. The source selects the dry
// transparency holder. The format is interleaved RGB with 16-bit samples.
const RGB_300_PARAMETERS: [u8; 64] = [
    0x2c, 0x01, 0, 0, 0x2c, 0x01, 0, 0, 0x1f, 0x02, 0, 0, 0xf0, 0x04, 0, 0, 0x40, 0x03, 0, 0, 0xf8,
    0x03, 0, 0, 0x13, 0x10, 0x01, 0, 0x0d, 0x02, 0, 0, 0x01, 0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];
const RGB_150_PARAMETERS: [u8; 64] = [
    0x96, 0, 0, 0, 0x96, 0, 0, 0, 0x10, 0x01, 0, 0, 0x78, 0x02, 0, 0, 0xa0, 0x01, 0, 0, 0xfc, 0x01,
    0, 0, 0x13, 0x10, 0x01, 0, 0x1a, 0x02, 0, 0, 0x01, 0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];
const BLOCK_BYTES: usize = 64_896;

struct HolderProfile {
    geometry: PixelRect,
    parameters: [u8; 64],
    header: [u8; 14],
    blocks: usize,
    final_bytes: usize,
}

impl HolderProfile {
    const fn frame_bytes(&self) -> usize {
        self.geometry.width as usize * self.geometry.height as usize * 6
    }
}

const RGB_300: HolderProfile = HolderProfile {
    geometry: HOLDER_300PPI,
    parameters: RGB_300_PARAMETERS,
    header: [0x02, 0x12, 0x80, 0xfd, 0, 0, 0x4e, 0, 0, 0, 0, 0x27, 0, 0],
    blocks: 78,
    final_bytes: 9_984,
};
const RGB_150: HolderProfile = HolderProfile {
    geometry: HOLDER_150PPI,
    parameters: RGB_150_PARAMETERS,
    header: [
        0x02, 0x12, 0x80, 0xfd, 0, 0, 0x13, 0, 0, 0, 0x80, 0x88, 0, 0,
    ],
    blocks: 19,
    final_bytes: 34_944,
};
const _: () = {
    assert!(BLOCK_BYTES * RGB_300.blocks + RGB_300.final_bytes == RGB_300.frame_bytes());
    assert!(BLOCK_BYTES * RGB_150.blocks + RGB_150.final_bytes == RGB_150.frame_bytes());
};

/// Identify the supported device revision by its extended identity reply.
pub fn identify_at(location: &str) -> io::Result<String> {
    identify(&mut UsbSession::open(location)?).map(str::to_owned)
}

/// Acquire the observed 300 ppi holder crop. `RawFrame` reports actual image dimensions.
pub fn capture_holder_300ppi(location: &str) -> io::Result<RawFrame> {
    capture(&mut UsbSession::open(location)?, &RGB_300)
}

/// Acquire the observed 150 ppi holder preview with its native optical resolution.
pub fn capture_holder_150ppi(location: &str) -> io::Result<RawFrame> {
    capture(&mut UsbSession::open(location)?, &RGB_150)
}

trait Wire {
    fn write(&mut self, data: &[u8]) -> io::Result<()>;
    fn read(&mut self, bytes: usize, timeout: Duration) -> io::Result<Vec<u8>>;
}

fn identify(wire: &mut impl Wire) -> io::Result<&'static str> {
    // Epson's published FS I exchange returns the 80 identity bytes directly.
    wire.write(&EXTENDED_ID)?;
    let response = wire.read(80, COMMAND_TIMEOUT)?;
    let known = response
        .as_slice()
        .first_chunk::<80>()
        .is_some_and(|identity| {
            response.len() == identity.len()
                && &identity[..2] == b"B8"
                && &identity[46..53] == b"GT-X980"
                && identity[53..62]
                    .iter()
                    .all(|&value| matches!(value, 0 | b' '))
                && &identity[62..66] == b"1.11"
        });
    if known {
        Ok("1.11")
    } else {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Epson identity differs from B8 GT-X980 firmware 1.11.",
        ))
    }
}

fn check_ready(wire: &mut impl Wire, expected: &[[u8; 16]]) -> io::Result<()> {
    wire.write(&STATUS)?;
    let status = wire.read(READY.len(), COMMAND_TIMEOUT)?;
    if !expected.iter().any(|known| status == *known) {
        return Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "The Epson holder scanner is not in the measured ready state.",
        ));
    }
    Ok(())
}

fn acknowledged(wire: &mut impl Wire, payload: &[u8], operation: &str) -> io::Result<()> {
    wire.write(payload)?;
    if wire.read(1, COMMAND_TIMEOUT)? != ACK {
        return Err(invalid(format!(
            "The Epson scanner did not acknowledge {operation}."
        )));
    }
    Ok(())
}

fn capture(wire: &mut impl Wire, profile: &HolderProfile) -> io::Result<RawFrame> {
    identify(wire)?;
    check_ready(wire, &[READY, HOLDER_READY])?;
    acknowledged(wire, &INITIALIZE, "initialization")?;
    acknowledged(wire, &SET_PARAMETERS, "the parameter command")?;
    acknowledged(wire, &profile.parameters, "the holder profile")?;
    acknowledged(wire, &SET_FOCUS, "the focus command")?;
    acknowledged(wire, &HOLDER_FOCUS, "holder focus")?;
    wire.write(&READ_PARAMETERS)?;
    if wire.read(profile.parameters.len(), COMMAND_TIMEOUT)? != profile.parameters {
        return Err(invalid(
            "The holder parameters did not round-trip unchanged.",
        ));
    }
    check_ready(wire, &[HOLDER_READY])?;

    let mut image = Vec::new();
    image
        .try_reserve_exact(profile.frame_bytes())
        .map_err(io::Error::other)?;
    let deadline = Instant::now() + SCAN_TIMEOUT;
    wire.write(&START_CAPTURE)?;
    if wire.read(profile.header.len(), time_left(deadline)?)? != profile.header {
        return Err(invalid(
            "The Epson scan header differs from the selected RGB holder profile.",
        ));
    }
    for (index, length) in std::iter::repeat_n(BLOCK_BYTES, profile.blocks)
        .chain(std::iter::once(profile.final_bytes))
        .enumerate()
    {
        let data = wire.read(length + 1, time_left(deadline)?)?;
        // The published FS G framing appends one status byte to each raster block.
        if data.len() != length + 1 || data.last() != Some(&0) {
            return Err(invalid(
                "The Epson raster block is incomplete or returned an unexpected status.",
            ));
        }
        image.extend_from_slice(&data[..length]);
        // The last block completes the transfer without a host acknowledgment.
        if index < profile.blocks {
            wire.write(&ACK)?;
        }
    }
    RawFrame::from_le_rgb16(profile.geometry.width, profile.geometry.height, &image)
}

fn time_left(deadline: Instant) -> io::Result<Duration> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "The Epson capture deadline elapsed.",
        ));
    }
    Ok(left)
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

struct UsbSession {
    out: Endpoint<Bulk, Out>,
    input: Endpoint<Bulk, In>,
}

impl UsbSession {
    fn open(location: &str) -> io::Result<Self> {
        if !location.rsplit_once(':').is_some_and(|(bus, address)| {
            !bus.is_empty()
                && !address.is_empty()
                && address.bytes().all(|byte| byte.is_ascii_digit())
                && address.parse::<u8>().is_ok()
        }) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Select an explicit Epson USB location (bus:address).",
            ));
        }
        let mut matches = nusb::list_devices()
            .wait()
            .map_err(io::Error::other)?
            .filter(|info| {
                (info.vendor_id(), info.product_id()) == USB_ID
                    && info.device_version() == USB_REVISION
                    && format!("{}:{}", info.bus_id(), info.device_address()) == location
            });
        let info = matches.next().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "No matching Epson USB device at the selected location.",
            )
        })?;
        if matches.next().is_some() {
            return Err(invalid(
                "Multiple Epson devices report the selected USB location.",
            ));
        }
        let device = info.open().wait().map_err(io::Error::other)?;
        let descriptor = device.device_descriptor();
        if !device
            .configurations()
            .any(|configuration| matches_layout(&descriptor, configuration))
        {
            return Err(invalid(
                "The Epson USB descriptors differ from the measured layout.",
            ));
        }
        if device.active_configuration().is_err() {
            device
                .set_configuration(1)
                .wait()
                .map_err(io::Error::other)?;
        }
        let active = device.active_configuration().map_err(io::Error::other)?;
        if !matches_layout(&descriptor, active) {
            return Err(invalid(
                "The active Epson USB configuration differs from the measured layout.",
            ));
        }
        let interface = device.claim_interface(0).wait().map_err(io::Error::other)?;
        if interface.get_alt_setting() != 0 {
            return Err(invalid(
                "The Epson USB interface is not using alternate setting zero.",
            ));
        }
        let out = interface
            .endpoint::<Bulk, Out>(0x01)
            .map_err(io::Error::other)?;
        let input = interface
            .endpoint::<Bulk, In>(0x82)
            .map_err(io::Error::other)?;
        Ok(Self { out, input })
    }
}

fn matches_layout(
    descriptor: &DeviceDescriptor,
    configuration: ConfigurationDescriptor<'_>,
) -> bool {
    if (descriptor.vendor_id(), descriptor.product_id()) != USB_ID
        || descriptor.device_version() != USB_REVISION
        || descriptor.usb_version() != 0x0200
        || descriptor.num_configurations() != 1
        || configuration.configuration_value() != 1
        || configuration.num_interfaces() != 1
    {
        return false;
    }
    let mut settings = configuration.interface_alt_settings();
    let Some(interface) = settings.next() else {
        return false;
    };
    if settings.next().is_some()
        || (interface.interface_number(), interface.alternate_setting()) != (0, 0)
        || (
            interface.class(),
            interface.subclass(),
            interface.protocol(),
        ) != (0xff, 0xff, 0xff)
        || interface.num_endpoints() != 2
    {
        return false;
    }
    let mut addresses = interface.endpoints().filter_map(|endpoint| {
        (endpoint.transfer_type() == TransferType::Bulk
            && endpoint.max_packet_size() == PACKET_SIZE)
            .then(|| endpoint.address())
    });
    matches!(
        (addresses.next(), addresses.next(), addresses.next()),
        (Some(0x01), Some(0x82), None) | (Some(0x82), Some(0x01), None)
    )
}

impl Wire for UsbSession {
    fn write(&mut self, data: &[u8]) -> io::Result<()> {
        self.out.submit(Buffer::from(data.to_vec()));
        let complete = match self.out.wait_next_complete(COMMAND_TIMEOUT) {
            Some(complete) => complete,
            None => {
                self.out.cancel_all();
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "The Epson USB write timed out.",
                ));
            }
        };
        let actual = complete.actual_len;
        complete.into_result().map_err(io::Error::other)?;
        if actual != data.len() {
            return Err(invalid("The Epson USB write was incomplete."));
        }
        Ok(())
    }

    fn read(&mut self, bytes: usize, timeout: Duration) -> io::Result<Vec<u8>> {
        let requested = bytes.next_multiple_of(PACKET_SIZE);
        self.input.submit(Buffer::new(requested));
        let complete = match self.input.wait_next_complete(timeout) {
            Some(complete) => complete,
            None => {
                self.input.cancel_all();
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "The Epson USB read timed out.",
                ));
            }
        };
        checked_read(complete, bytes)
    }
}

fn checked_read(complete: Completion, expected: usize) -> io::Result<Vec<u8>> {
    let contents = complete.into_result().map_err(io::Error::other)?.into_vec();
    if contents.len() != expected {
        return Err(invalid(format!(
            "The Epson USB read returned {} bytes, expected {expected}.",
            contents.len()
        )));
    }
    Ok(contents)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    #[derive(Debug)]
    enum Exchange {
        Write(Vec<u8>),
        Read { requested: usize, received: Vec<u8> },
    }

    #[derive(Default)]
    struct MockWire(VecDeque<Exchange>);

    impl MockWire {
        fn exchange(&mut self, command: &[u8], reply: &[u8]) {
            self.0.push_back(Exchange::Write(command.to_vec()));
            self.0.push_back(Exchange::Read {
                requested: reply.len(),
                received: reply.to_vec(),
            });
        }

        fn prepared(profile: &HolderProfile) -> Self {
            let mut wire = MockWire::default();
            wire.exchange(&EXTENDED_ID, &known_identity());
            wire.exchange(&STATUS, &READY);
            for command in [
                &INITIALIZE[..],
                &SET_PARAMETERS,
                &profile.parameters,
                &SET_FOCUS,
                &HOLDER_FOCUS,
            ] {
                wire.exchange(command, &ACK);
            }
            wire.exchange(&READ_PARAMETERS, &profile.parameters);
            wire.exchange(&STATUS, &HOLDER_READY);
            wire.exchange(&START_CAPTURE, &profile.header);
            wire
        }
    }

    impl Wire for MockWire {
        fn write(&mut self, data: &[u8]) -> io::Result<()> {
            match self.0.pop_front() {
                Some(Exchange::Write(expected)) => assert_eq!(data, expected),
                event => panic!("expected a USB write, got {event:?}"),
            }
            Ok(())
        }

        fn read(&mut self, bytes: usize, timeout: Duration) -> io::Result<Vec<u8>> {
            assert!(!timeout.is_zero() && timeout <= SCAN_TIMEOUT);
            match self.0.pop_front() {
                Some(Exchange::Read {
                    requested,
                    received,
                }) => {
                    assert_eq!(bytes, requested);
                    Ok(received)
                }
                event => panic!("expected a USB read, got {event:?}"),
            }
        }
    }

    fn known_identity() -> [u8; 80] {
        let mut identity = [0; 80];
        identity[..2].copy_from_slice(b"B8");
        identity[46..53].copy_from_slice(b"GT-X980");
        identity[53..62].fill(b' ');
        identity[62..66].copy_from_slice(b"1.11");
        identity
    }

    #[test]
    fn measured_rgb_stream_preserves_samples_and_acks_only_intermediate_blocks() {
        for profile in [&RGB_300, &RGB_150] {
            let mut wire = MockWire::prepared(profile);
            let sample = [0x34, 0x12, 0xff, 0xff, 0x00, 0x08];
            for index in 0..=profile.blocks {
                let size = if index < profile.blocks {
                    BLOCK_BYTES
                } else {
                    profile.final_bytes
                };
                let mut received = sample.repeat(size / sample.len());
                received[0] = index as u8;
                received.push(0);
                wire.0.push_back(Exchange::Read {
                    requested: size + 1,
                    received,
                });
                if index < profile.blocks {
                    wire.0.push_back(Exchange::Write(ACK.to_vec()));
                }
            }
            let frame = capture(&mut wire, profile).unwrap();
            assert!(wire.0.is_empty());
            assert_eq!(
                (frame.width(), frame.height()),
                (profile.geometry.width, profile.geometry.height)
            );
            assert_eq!(&frame.samples()[..3], &[0x1200, 0xffff, 0x0800]);
            assert_eq!(
                &frame.samples()[BLOCK_BYTES / 2..BLOCK_BYTES / 2 + 3],
                &[0x1201, 0xffff, 0x0800]
            );
            assert_eq!(frame.samples().len() * 2, profile.frame_bytes());
            assert!(frame.infrared_samples().is_none());
        }
    }

    #[test]
    fn malformed_identity_or_nonidle_state_prevents_initialization() {
        let mut bad = known_identity();
        bad[65] = b'2';
        let mut wire = MockWire::default();
        wire.exchange(&EXTENDED_ID, &bad);
        assert_eq!(
            capture(&mut wire, &RGB_300).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
        assert!(wire.0.is_empty());

        let mut wire = MockWire::default();
        wire.exchange(&EXTENDED_ID, &known_identity());
        let mut status = READY;
        status[0] |= 0x02;
        wire.exchange(&STATUS, &status);
        assert_eq!(
            capture(&mut wire, &RGB_300).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        assert!(wire.0.is_empty());
    }

    #[test]
    fn malformed_raster_stops_without_ack_or_partial_frame() {
        for received in [vec![0; BLOCK_BYTES - 1], vec![0x80; BLOCK_BYTES + 1]] {
            let mut wire = MockWire::prepared(&RGB_300);
            wire.0.push_back(Exchange::Read {
                requested: BLOCK_BYTES + 1,
                received,
            });
            assert_eq!(
                capture(&mut wire, &RGB_300).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
            assert!(wire.0.is_empty());
        }
    }
}
