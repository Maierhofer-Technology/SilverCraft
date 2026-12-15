//! Measured Epson V850 capture fields over the Epson ESC/I extended protocol.
use super::{
    HolderField, PixelRect,
    controls::{Profile, Settings, Source},
    geometry::OVERVIEW_PROFILES,
};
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

const USB_ID: (u16, u16) = (0x04b8, 0x0151);
const USB_REVISION: u16 = 0x0100;
const PACKET_SIZE: usize = 512;
const COMMAND_TIMEOUT: Duration = Duration::from_secs(3);
const WARMUP_TIMEOUT: Duration = Duration::from_secs(15);
const WARMUP_INTERVAL: Duration = Duration::from_millis(250);

const EXTENDED_ID: [u8; 2] = [0x1c, 0x49];
const STATUS: [u8; 2] = [0x1c, 0x46];
const INITIALIZE: [u8; 2] = [0x1b, 0x40];
const SET_PARAMETERS: [u8; 2] = [0x1c, 0x57];
const SET_FOCUS: [u8; 2] = [0x1b, 0x70];
const READ_PARAMETERS: [u8; 2] = [0x1c, 0x53];
const START_CAPTURE: [u8; 2] = [0x1c, 0x47];
const ACK: [u8; 1] = [0x06];
const READY: [u8; 16] = [0x01, 0, 0x80, 0, 0, 0, 0, 0, 0, 0x80, 0, 0, 0, 0, 0, 0];
const HOLDER_READY: [u8; 16] = [0x01, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x80, 0, 0, 0, 0, 0, 0];

// These device selectors describe measured setups. They have no public
// configuration or serialization path. In particular, gamma is a table
// selector and brightness is not an exposure or light-output control.
#[derive(Clone, Copy)]
enum HolderFocus {
    DryHolder = 0x59,
}

struct Processing {
    scan_mode: u8,
    gamma_selector: u8,
    brightness: i8,
    color_correction: u8,
    halftone_selector: u8,
    threshold: u8,
    auto_area_segmentation: bool,
    sharpness: i8,
    mirrored: bool,
    film_type: u8,
}

const HOLDER_PROCESSING: Processing = Processing {
    scan_mode: 0,
    gamma_selector: 2,
    brightness: 0,
    color_correction: 0,
    halftone_selector: 1,
    threshold: 128,
    auto_area_segmentation: false,
    sharpness: 0,
    mirrored: false,
    // Preserve the measured positive-film scanner setting for transmission data.
    film_type: 0,
};

// FS S after ESC @ on the measured GT-X980. Verify these defaults on every
// reflective acquisition before sending FS W. No focus command is needed.
const PRINT_PROCESSING: Processing = Processing {
    gamma_selector: 1,
    color_correction: 128,
    halftone_selector: 0,
    ..HOLDER_PROCESSING
};

struct CaptureProfile {
    settings: Settings,
    field: HolderField,
    geometry: PixelRect,
    lines: u8,
    processing: Processing,
}

impl CaptureProfile {
    fn new(settings: Settings) -> io::Result<Self> {
        Ok(Self::from_profile(settings, settings.profile()?))
    }

    fn overview(resolution_ppi: u32) -> io::Result<Self> {
        let profile = OVERVIEW_PROFILES
            .iter()
            .copied()
            .find(|p| p.resolution_ppi == resolution_ppi)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    "No verified Epson holder overview at this resolution.",
                )
            })?;
        let settings = Settings {
            resolution_ppi,
            ..Settings::default()
        };
        Ok(Self::from_profile(settings, profile))
    }

    fn from_profile(settings: Settings, profile: Profile) -> Self {
        Self {
            settings,
            field: profile.field,
            geometry: profile.geometry,
            lines: profile.rows_per_block,
            processing: match settings.source {
                Source::DryHolder => HOLDER_PROCESSING,
                Source::Reflective => PRINT_PROCESSING,
            },
        }
    }

    // Epson ESC/I FS W, offsets 0 through 23 are six little-endian words.
    // The remaining fields follow JIS-295 §4.32 with measured GT-X980 values.
    fn parameters(&self) -> [u8; 64] {
        let PixelRect {
            x,
            y,
            width,
            height,
        } = self.geometry;
        let mut data = [0; 64];
        let ppi = self.settings.resolution_ppi;
        for (target, value) in data[..24]
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip([ppi, ppi, x, y, width, height])
        {
            target.copy_from_slice(&value.to_le_bytes());
        }
        let tone = &self.processing;
        data[24] = self.settings.channels as u8;
        data[25] = self.settings.bits_per_channel;
        data[26] = self.settings.source as u8;
        data[27] = tone.scan_mode;
        data[28] = self.lines;
        data[29] = tone.gamma_selector;
        data[30] = tone.brightness as u8;
        data[31] = tone.color_correction;
        data[32] = tone.halftone_selector;
        data[33] = tone.threshold;
        data[34] = u8::from(tone.auto_area_segmentation);
        data[35] = tone.sharpness as u8;
        data[36] = u8::from(tone.mirrored);
        data[37] = tone.film_type;
        data
    }

    fn frame_bytes(&self) -> usize {
        self.geometry.width as usize * self.geometry.height as usize * 6
    }

    fn scan_timeout(&self) -> Duration {
        Duration::from_secs(self.field.scan_timeout_secs())
    }

    // FS I, section 4.30. The base grid describes physical extent, not the
    // maximum output ppi. The glass and transparency unit report distinct areas.
    fn check_field(&self, identity: &[u8; 80]) -> io::Result<()> {
        let area = match self.field {
            HolderField::Standard => return Ok(()),
            HolderField::Center35mm | HolderField::Overview => 36,
            HolderField::ReflectivePrint => 20,
        };
        let word =
            |offset: usize| u32::from_le_bytes(identity[offset..offset + 4].try_into().unwrap());
        let (base, min, max, line_limit) = (word(4), word(8), word(12), word(16));
        let ppi = self.settings.resolution_ppi;
        let g = self.geometry;
        let fits = |extent: u32, available: u32| {
            u64::from(extent) * u64::from(base) <= u64::from(available) * u64::from(ppi)
        };
        // The overview reaches the measured lower edge of the transparency unit.
        // Require the complete set of observed limits even on a larger unit.
        let changed_overview_limits = self.field == HolderField::Overview
            && (min, max, line_limit, word(36), word(40)) != (25, 12800, 40800, 28320, 46560);
        if base != 4800
            || changed_overview_limits
            || min == 0
            || !(min..=max).contains(&ppi)
            || g.width > line_limit
            || !fits(g.x + g.width, word(area))
            || !fits(g.y + g.height, word(area + 4))
        {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "The Epson scanner does not report the limits required for this capture area.",
            ));
        }
        Ok(())
    }

    fn block_bytes(&self) -> usize {
        self.geometry.width as usize * 6 * usize::from(self.lines)
    }

    // FS G counts only blocks that require an ACK. A final block with the
    // same number of rows as an intermediate block still ends the transfer.
    fn blocks(&self) -> usize {
        (self.frame_bytes() - 1) / self.block_bytes()
    }

    fn final_bytes(&self) -> usize {
        self.frame_bytes() - self.blocks() * self.block_bytes()
    }

    fn header(&self) -> [u8; 14] {
        let mut header = [0; 14];
        header[..2].copy_from_slice(&[2, 0x12]);
        for (field, n) in header[2..].as_chunks_mut::<4>().0.iter_mut().zip([
            self.block_bytes(),
            self.blocks(),
            self.final_bytes(),
        ]) {
            field.copy_from_slice(&(n as u32).to_le_bytes());
        }
        header
    }
}

/// Capture only a listed RGB16 dry-holder profile. Validate it before USB access.
pub fn capture_holder_at(location: &str, resolution_ppi: u32) -> io::Result<RawFrame> {
    capture_configured_at(
        location,
        Settings {
            resolution_ppi,
            ..Settings::default()
        },
    )
}

/// Capture a fixed dry-holder overview. Standard holder presets remain separate.
pub fn capture_holder_overview_at(location: &str, resolution_ppi: u32) -> io::Result<RawFrame> {
    let selected = CaptureProfile::overview(resolution_ppi)?;
    capture(&mut UsbSession::open(location)?, &selected)
}

/// Resolve all capture fields and reject unsupported formats before USB access.
pub fn capture_configured_at(location: &str, settings: Settings) -> io::Result<RawFrame> {
    let selected = CaptureProfile::new(settings)?;
    capture(&mut UsbSession::open(location)?, &selected)
}

/// Identify the supported device revision by its extended identity reply.
pub fn identify_at(location: &str) -> io::Result<String> {
    identify(&mut UsbSession::open(location)?).map(|_| "1.11".to_owned())
}

/// Acquire the observed 300 ppi holder crop. `RawFrame` reports actual image dimensions.
pub fn capture_holder_300ppi(location: &str) -> io::Result<RawFrame> {
    capture_holder_at(location, 300)
}

/// Acquire the observed 150 ppi holder preview with its native optical resolution.
pub fn capture_holder_150ppi(location: &str) -> io::Result<RawFrame> {
    capture_holder_at(location, 150)
}

trait Wire {
    fn write(&mut self, data: &[u8]) -> io::Result<()>;
    fn read(&mut self, bytes: usize, timeout: Duration) -> io::Result<Vec<u8>>;
}

fn identify(wire: &mut impl Wire) -> io::Result<[u8; 80]> {
    // Epson's published FS I exchange returns the 80 identity bytes directly.
    wire.write(&EXTENDED_ID)?;
    let identity: [u8; 80] = wire
        .read(80, COMMAND_TIMEOUT)?
        .try_into()
        .map_err(|_| invalid("Unexpected Epson identity length."))?;
    if &identity[..2] == b"B8"
        && &identity[46..53] == b"GT-X980"
        && identity[53..62]
            .iter()
            .all(|&value| matches!(value, 0 | b' '))
        && &identity[62..66] == b"1.11"
    {
        Ok(identity)
    } else {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Epson identity differs from B8 GT-X980 firmware 1.11.",
        ))
    }
}

fn check_ready(wire: &mut impl Wire, expected: &[[u8; 16]]) -> io::Result<()> {
    wait_for_ready(wire, expected, WARMUP_TIMEOUT)
}

fn wait_for_ready(
    wire: &mut impl Wire,
    expected: &[[u8; 16]],
    timeout: Duration,
) -> io::Result<()> {
    // Epson ESC/I §4.31, FS F byte 0 bit 1. Poll only while warm-up is
    // the sole difference from a measured state. Never repeat FS G.
    let deadline = Instant::now() + timeout;
    loop {
        wire.write(&STATUS)?;
        let status = wire.read(READY.len(), COMMAND_TIMEOUT)?;
        if expected.iter().any(|known| status == *known) {
            return Ok(());
        }
        let warming = expected.iter().any(|known| {
            let mut warming = *known;
            warming[0] |= 0x02;
            status == warming
        });
        if !warming {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "The Epson scanner is not ready for the selected source. Check the cover and scanner lights.",
            ));
        }
        if deadline.saturating_duration_since(Instant::now()) <= WARMUP_INTERVAL {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "The Epson scanner is still warming up. Wait for a steady light before scanning.",
            ));
        }
        std::thread::sleep(WARMUP_INTERVAL);
    }
}

fn check_header(header: &[u8], profile: &CaptureProfile) -> io::Result<()> {
    if header == profile.header() {
        return Ok(());
    }
    // ESC/I §§3.3–3.4. Never accept a partially matching geometry or log
    // the raw reply, which might belong to an interrupted transfer.
    let [0x02, status, ..] = header else {
        return Err(invalid(
            "Invalid Epson scan start (FS G). Check the scanner connection.",
        ));
    };
    if *status == 0x92 {
        let accessory = match profile.settings.source {
            Source::DryHolder => "holder",
            Source::Reflective => "document mat",
        };
        return Err(io::Error::other(format!(
            "The Epson declined scan start (FS G status 0x92). Wait for a steady light and check the {accessory} before starting a new scan."
        )));
    }
    if status & 0x80 != 0 {
        return Err(io::Error::other(format!(
            "The Epson scanner reported a device error (FS G status 0x{status:02x}). Check the scanner lights and cover."
        )));
    }
    if status & 0x40 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            format!(
                "The Epson scanner is not ready (FS G status 0x{status:02x}). Close other scanning apps and wait for a steady light."
            ),
        ));
    }
    Err(invalid(format!(
        "The Epson scan header differs from the selected RGB profile (FS G status 0x{status:02x}). No image was accepted."
    )))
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

fn initialize_capture(wire: &mut impl Wire, profile: &CaptureProfile) -> io::Result<()> {
    profile.check_field(&identify(wire)?)?;
    check_ready(wire, &[READY, HOLDER_READY])?;
    acknowledged(wire, &INITIALIZE, "initialization")
}

fn read_parameters(wire: &mut impl Wire) -> io::Result<[u8; 64]> {
    wire.write(&READ_PARAMETERS)?;
    wire.read(64, COMMAND_TIMEOUT)?
        .try_into()
        .map_err(|_| invalid("Expected 64 Epson parameter bytes."))
}

fn set_holder_focus(wire: &mut impl Wire, focus: HolderFocus) -> io::Result<()> {
    acknowledged(wire, &SET_FOCUS, "the focus command")?;
    acknowledged(wire, &[focus as u8], "holder focus")
}

fn capture(wire: &mut impl Wire, profile: &CaptureProfile) -> io::Result<RawFrame> {
    initialize_capture(wire, profile)?;
    let parameters = profile.parameters();
    if matches!(
        profile.field,
        HolderField::ReflectivePrint | HolderField::Overview
    ) {
        let defaults = read_parameters(wire)?;
        // Both profiles start from the observed reflective defaults. Check the
        // option, scan mode, processing and reserved bytes before selecting film.
        let mut expected = [0; 64];
        expected[29] = 1;
        expected[31] = 128;
        expected[33] = 128;
        if defaults[26..28] != expected[26..28] || defaults[29..] != expected[29..] {
            return Err(invalid(
                "Unexpected Epson initialization defaults. No scan started.",
            ));
        }
    }
    acknowledged(wire, &SET_PARAMETERS, "the parameter command")?;
    acknowledged(wire, &parameters, "the capture profile")?;
    let ready = match profile.settings.source {
        Source::DryHolder => {
            set_holder_focus(wire, HolderFocus::DryHolder)?;
            HOLDER_READY
        }
        Source::Reflective => READY,
    };
    if read_parameters(wire)? != parameters {
        return Err(invalid(
            "The Epson parameters did not round-trip unchanged.",
        ));
    }
    if profile.field == HolderField::Overview {
        // Keep the settling interval used in the measured overview sequence.
        std::thread::sleep(Duration::from_millis(750));
    }
    check_ready(wire, &[ready])?;
    read_rgb(wire, profile)
}

fn read_rgb(wire: &mut impl Wire, profile: &CaptureProfile) -> io::Result<RawFrame> {
    // Decode directly into the frame. A second whole raster would add
    // more than 300 MiB of peak memory for the 2400 ppi holder profile.
    let mut samples = Vec::new();
    samples
        .try_reserve_exact(profile.frame_bytes() / 2)
        .map_err(io::Error::other)?;
    let deadline = Instant::now() + profile.scan_timeout();
    wire.write(&START_CAPTURE)?;
    let header = wire.read(profile.header().len(), time_left(deadline)?)?;
    check_header(&header, profile)?;
    for (index, length) in std::iter::repeat_n(profile.block_bytes(), profile.blocks())
        .chain(std::iter::once(profile.final_bytes()))
        .enumerate()
    {
        let data = wire.read(length + 1, time_left(deadline)?)?;
        // The published FS G framing appends one status byte to each raster block.
        if data.len() != length + 1 || data.last() != Some(&0) {
            return Err(invalid(
                "The Epson raster block is incomplete or returned an unexpected status.",
            ));
        }
        let (words, tail) = data[..length].as_chunks::<2>();
        if !tail.is_empty() {
            return Err(invalid("The Epson block ended inside a sample."));
        }
        samples.extend(words.iter().copied().map(u16::from_le_bytes));
        // The last block completes the transfer without a host acknowledgment.
        if index < profile.blocks() {
            wire.write(&ACK)?;
        }
    }
    RawFrame::new(profile.geometry.width, profile.geometry.height, samples)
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
    use crate::{HOLDER_RESOLUTIONS, holder_geometry};
    use std::collections::VecDeque;

    fn profile(resolution_ppi: u32) -> CaptureProfile {
        CaptureProfile::new(Settings {
            resolution_ppi,
            ..Settings::default()
        })
        .unwrap()
    }

    fn print() -> CaptureProfile {
        CaptureProfile::new(Settings {
            source: Source::Reflective,
            ..Settings::default()
        })
        .unwrap()
    }

    fn print_defaults() -> [u8; 64] {
        let mut defaults = [0; 64];
        defaults[29] = 1;
        defaults[31] = 128;
        defaults[33] = 128;
        defaults
    }

    fn print_parameters() -> [u8; 64] {
        let mut bytes = print_defaults();
        bytes[..8].copy_from_slice(&[0x2c, 1, 0, 0, 0x2c, 1, 0, 0]);
        bytes[16..26].copy_from_slice(&[0x40, 5, 0, 0, 0xa0, 7, 0, 0, 0x13, 16]);
        bytes[28] = 8;
        bytes
    }

    #[test]
    fn host_geometry_matches_every_worker_profile() {
        for &ppi in HOLDER_RESOLUTIONS {
            let profile = profile(ppi);
            assert_eq!(profile.settings.resolution_ppi, ppi);
            assert_eq!(profile.geometry, holder_geometry(ppi).unwrap());
        }
    }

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

        fn prepared(profile: &CaptureProfile) -> Self {
            if profile.settings.source == Source::Reflective {
                let mut wire = Self::initialized_with_defaults(&print_defaults());
                wire.exchange(&SET_PARAMETERS, &ACK);
                wire.exchange(&print_parameters(), &ACK);
                wire.exchange(&READ_PARAMETERS, &print_parameters());
                wire.exchange(&STATUS, &READY);
                wire.exchange(
                    &START_CAPTURE,
                    &[2, 0x12, 0, 0xfc, 0, 0, 243, 0, 0, 0, 0, 0xfc, 0, 0],
                );
                return wire;
            }
            let mut wire = MockWire::default();
            wire.exchange(&EXTENDED_ID, &known_identity());
            wire.exchange(&STATUS, &READY);
            wire.exchange(&INITIALIZE, &ACK);
            if profile.field == HolderField::Overview {
                wire.exchange(&READ_PARAMETERS, &print_defaults());
            }
            for command in [
                &SET_PARAMETERS[..],
                &profile.parameters(),
                &SET_FOCUS,
                &[0x59],
            ] {
                wire.exchange(command, &ACK);
            }
            wire.exchange(&READ_PARAMETERS, &profile.parameters());
            wire.exchange(&STATUS, &HOLDER_READY);
            wire.exchange(&START_CAPTURE, &profile.header());
            wire
        }

        fn initialized_with_defaults(defaults: &[u8; 64]) -> Self {
            let mut wire = Self::default();
            wire.exchange(&EXTENDED_ID, &known_identity());
            wire.exchange(&STATUS, &HOLDER_READY);
            wire.exchange(&INITIALIZE, &ACK);
            wire.exchange(&READ_PARAMETERS, defaults);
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
            assert!(!timeout.is_zero() && timeout <= Duration::from_secs(600));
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

    // Matches the observed 64-byte parameter block. The source selects the dry
    // transparency holder. The format is interleaved RGB with 16-bit samples.
    const RGB_300_PARAMETERS: [u8; 64] = [
        0x2c, 0x01, 0, 0, 0x2c, 0x01, 0, 0, 0x1f, 0x02, 0, 0, 0xf0, 0x04, 0, 0, 0x40, 0x03, 0, 0,
        0xf8, 0x03, 0, 0, 0x13, 0x10, 0x01, 0, 0x0d, 0x02, 0, 0, 0x01, 0x80, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ];
    const RGB_150_PARAMETERS: [u8; 64] = [
        0x96, 0, 0, 0, 0x96, 0, 0, 0, 0x10, 0x01, 0, 0, 0x78, 0x02, 0, 0, 0xa0, 0x01, 0, 0, 0xfc,
        0x01, 0, 0, 0x13, 0x10, 0x01, 0, 0x1a, 0x02, 0, 0, 0x01, 0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ];

    #[test]
    fn configured_setup_reads_back_all_sixty_four_bytes_before_optics() {
        let profile = CaptureProfile::new(Settings::default()).unwrap();
        assert_eq!(profile.parameters(), RGB_300_PARAMETERS);
        let mut wire = MockWire::default();
        wire.exchange(&EXTENDED_ID, &known_identity());
        wire.exchange(&STATUS, &READY);
        for payload in [
            &INITIALIZE[..],
            &SET_PARAMETERS,
            &RGB_300_PARAMETERS,
            &SET_FOCUS,
            &[0x59],
        ] {
            wire.exchange(payload, &ACK);
        }
        let mut mismatched = RGB_300_PARAMETERS;
        mismatched[63] = 1;
        wire.exchange(&READ_PARAMETERS, &mismatched);
        assert_eq!(
            capture(&mut wire, &profile).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert!(wire.0.is_empty());
    }

    #[test]
    fn published_fields_reproduce_both_observed_profiles() {
        assert_eq!(profile(150).parameters(), RGB_150_PARAMETERS);
        assert_eq!(profile(300).parameters(), RGB_300_PARAMETERS);
        assert_eq!(
            profile(150).header(),
            [2, 0x12, 0x80, 0xfd, 0, 0, 19, 0, 0, 0, 0x80, 0x88, 0, 0]
        );
        assert_eq!(
            profile(300).header(),
            [2, 0x12, 0x80, 0xfd, 0, 0, 78, 0, 0, 0, 0, 0x27, 0, 0]
        );
        for (ppi, x, y, w, h, block_bytes, blocks, tail) in [
            (600, 1086, 2528, 1664, 2032, 59_904, 338, 39936),
            (1200, 2172, 5056, 3328, 4064, 59_904, 1354, 39936),
            (2400, 4344, 10112, 6656, 8128, 39_936, 8127, 39936),
            (3200, 7936, 17376, 4608, 3072, 55_296, 1535, 55296),
            (4800, 11904, 26064, 6912, 4608, 41_472, 4607, 41472),
            (6400, 15872, 34752, 9216, 6144, 55_296, 6143, 55296),
        ] {
            let p = profile(ppi);
            assert_eq!(
                holder_geometry(ppi).unwrap(),
                PixelRect {
                    x,
                    y,
                    width: w,
                    height: h
                }
            );
            assert_eq!(p.parameters()[..4], ppi.to_le_bytes());
            assert_eq!(
                (p.block_bytes(), p.blocks(), p.final_bytes()),
                (block_bytes, blocks, tail)
            );
            assert_eq!(p.frame_bytes(), blocks * block_bytes + tail);
            assert_eq!(
                p.scan_timeout().as_secs(),
                if ppi > 2400 { 600 } else { 300 }
            );
            let mut expected = RGB_300_PARAMETERS;
            for (chunk, value) in expected[..24]
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip([ppi, ppi, x, y, w, h])
            {
                chunk.copy_from_slice(&value.to_le_bytes());
            }
            expected[28] = (block_bytes / (w as usize * 6)) as u8;
            assert_eq!(p.parameters(), expected);
        }
        assert_eq!(
            capture_holder_at("invalid", 601).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
    }

    fn known_identity() -> [u8; 80] {
        let mut identity = [0; 80];
        identity[..2].copy_from_slice(b"B8");
        for (i, n) in [
            (4, 4800u32),
            (8, 25),
            (12, 12800),
            (16, 40800),
            (20, 1344 * 16),
            (24, 1952 * 16),
            (36, 28320),
            (40, 46560),
        ] {
            identity[i..i + 4].copy_from_slice(&n.to_le_bytes());
        }
        identity[46..53].copy_from_slice(b"GT-X980");
        identity[53..62].fill(b' ');
        identity[62..66].copy_from_slice(b"1.11");
        identity
    }

    #[test]
    fn overview_requires_measured_identity_processing_and_readback() {
        let selected = CaptureProfile::overview(150).unwrap();
        let mut parameters = [0; 64];
        parameters[..8].copy_from_slice(&[150, 0, 0, 0, 150, 0, 0, 0]);
        parameters[16..24].copy_from_slice(&[0x70, 3, 0, 0, 0xaf, 5, 0, 0]);
        parameters[24..34].copy_from_slice(&[0x13, 16, 1, 0, 12, 2, 0, 0, 1, 128]);
        assert_eq!(selected.parameters(), parameters);
        assert_eq!(
            selected.header(),
            [2, 0x12, 0x80, 0xf7, 0, 0, 121, 0, 0, 0, 0xe0, 0x3d, 0, 0]
        );
        assert_eq!(selected.frame_bytes() / 2, 3_841_200);
        assert_eq!(selected.scan_timeout(), Duration::from_secs(300));

        for offset in [4, 8, 12, 16, 36, 40] {
            let mut identity = known_identity();
            identity[offset] ^= 1;
            let mut wire = MockWire::default();
            wire.exchange(&EXTENDED_ID, &identity);
            assert!(capture(&mut wire, &selected).is_err());
            assert!(wire.0.is_empty());
        }
        for offset in (26..28).chain(29..64) {
            let mut defaults = print_defaults();
            defaults[offset] ^= 1;
            let mut wire = MockWire::initialized_with_defaults(&defaults);
            assert!(capture(&mut wire, &selected).is_err());
            assert!(wire.0.is_empty());
        }
        let mut wire = MockWire::initialized_with_defaults(&print_defaults());
        wire.exchange(&SET_PARAMETERS, &ACK);
        wire.exchange(&parameters, &ACK);
        wire.exchange(&SET_FOCUS, &ACK);
        wire.exchange(&[0x59], &ACK);
        parameters[63] = 1;
        wire.exchange(&READ_PARAMETERS, &parameters);
        assert!(capture(&mut wire, &selected).is_err());
        assert!(wire.0.is_empty());
    }

    #[test]
    fn larger_overview_ends_with_a_full_unacknowledged_block() {
        let selected = CaptureProfile::overview(300).unwrap();
        let mut parameters = [0; 64];
        parameters[..8].copy_from_slice(&[0x2c, 1, 0, 0, 0x2c, 1, 0, 0]);
        parameters[16..24].copy_from_slice(&[0xe0, 6, 0, 0, 0x5e, 11, 0, 0]);
        parameters[24..34].copy_from_slice(&[0x13, 16, 1, 0, 6, 2, 0, 0, 1, 128]);
        assert_eq!(selected.parameters(), parameters);
        assert_eq!(
            selected.header(),
            [2, 0x12, 0x80, 0xf7, 0, 0, 0xe4, 1, 0, 0, 0x80, 0xf7, 0, 0]
        );
        assert_eq!(selected.frame_bytes() / 2, 15_364_800);
        assert_eq!(selected.scan_timeout(), Duration::from_secs(300));
    }

    #[test]
    fn declined_overview_start_never_retries_or_reads_a_raster() {
        let selected = CaptureProfile::overview(150).unwrap();
        let mut wire = MockWire::prepared(&selected);
        let Some(Exchange::Read { received, .. }) = wire.0.back_mut() else {
            unreachable!()
        };
        received[1] = 0x92;
        received[2..].fill(0);
        let error = capture(&mut wire, &selected).unwrap_err();
        assert!(error.to_string().contains("0x92"));
        assert!(wire.0.is_empty());
    }

    #[test]
    fn print_checks_flatbed_limits_before_initialization() {
        let selected = print();
        let mut identity = known_identity();
        identity[36..44].fill(0);
        selected.check_field(&identity).unwrap();
        for (i, n) in [
            (4, 0u32),
            (8, 301),
            (12, 299),
            (16, 1343),
            (20, 1344 * 16 - 1),
            (24, 1952 * 16 - 1),
        ] {
            let mut id = known_identity();
            id[i..i + 4].copy_from_slice(&n.to_le_bytes());
            let mut wire = MockWire::default();
            wire.exchange(&EXTENDED_ID, &id);
            assert_eq!(
                capture(&mut wire, &selected).unwrap_err().kind(),
                io::ErrorKind::Unsupported
            );
            assert!(wire.0.is_empty());
        }
    }

    #[test]
    fn print_rejects_changed_defaults_readback_or_holder_state_before_optics() {
        let selected = print();
        for offset in (26..28).chain(29..64) {
            let mut defaults = print_defaults();
            defaults[offset] ^= 1;
            let mut wire = MockWire::initialized_with_defaults(&defaults);
            assert_eq!(
                capture(&mut wire, &selected).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
            assert!(wire.0.is_empty());
        }
        for mismatch in [true, false] {
            let mut wire = MockWire::initialized_with_defaults(&print_defaults());
            wire.exchange(&SET_PARAMETERS, &ACK);
            wire.exchange(&print_parameters(), &ACK);
            let mut readback = print_parameters();
            readback[63] = u8::from(mismatch);
            wire.exchange(&READ_PARAMETERS, &readback);
            if !mismatch {
                wire.exchange(&STATUS, &HOLDER_READY);
            }
            let error = capture(&mut wire, &selected).unwrap_err();
            assert_eq!(
                error.kind(),
                if mismatch {
                    io::ErrorKind::InvalidData
                } else {
                    io::ErrorKind::WouldBlock
                }
            );
            assert!(wire.0.is_empty());
        }
    }

    #[test]
    fn rejected_print_does_not_repeat_start_or_request_a_raster() {
        let mut wire = MockWire::prepared(&print());
        let Some(Exchange::Read { received, .. }) = wire.0.back_mut() else {
            unreachable!()
        };
        received[1] = 0x92;
        let error = capture(&mut wire, &print()).unwrap_err();
        assert!(error.to_string().contains("document mat"));
        assert!(wire.0.is_empty());
    }

    #[test]
    fn center_crop_checks_device_limits_before_initialization() {
        for ppi in [3200, 4800, 6400] {
            let selected = profile(ppi);
            selected.check_field(&known_identity()).unwrap();
            for (i, n) in [
                (4, 0),
                (8, ppi + 1),
                (12, ppi - 1),
                (16, selected.geometry.width - 1),
                (36, 1),
                (40, 1),
            ] {
                let mut id = known_identity();
                id[i..i + 4].copy_from_slice(&n.to_le_bytes());
                let mut wire = MockWire::default();
                wire.exchange(&EXTENDED_ID, &id);
                assert_eq!(
                    capture(&mut wire, &selected).unwrap_err().kind(),
                    io::ErrorKind::Unsupported
                );
                assert!(wire.0.is_empty());
            }
        }
    }

    #[test]
    fn measured_rgb_stream_preserves_samples_and_acks_only_intermediate_blocks() {
        let one_line = CaptureProfile {
            geometry: PixelRect {
                x: 0,
                y: 0,
                width: 3,
                height: 2,
            },
            lines: 1,
            ..profile(2400)
        };
        assert_eq!(print().scan_timeout(), Duration::from_secs(300));
        assert_eq!(print().frame_bytes() / 2, 7_870_464);
        for profile in [
            &profile(300),
            &profile(150),
            &one_line,
            &print(),
            &CaptureProfile::overview(150).unwrap(),
            &CaptureProfile::overview(300).unwrap(),
        ] {
            let mut wire = MockWire::prepared(profile);
            let sample = [0x34, 0x12, 0xff, 0xff, 0x00, 0x08];
            for index in 0..=profile.blocks() {
                let size = if index < profile.blocks() {
                    profile.block_bytes()
                } else {
                    profile.final_bytes()
                };
                let mut received = sample.repeat(size / sample.len());
                received[0] = index as u8;
                received.push(0);
                wire.0.push_back(Exchange::Read {
                    requested: size + 1,
                    received,
                });
                if index < profile.blocks() {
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
                &frame.samples()[profile.block_bytes() / 2..profile.block_bytes() / 2 + 3],
                &[0x1201, 0xffff, 0x0800]
            );
            assert_eq!(frame.samples().len() * 2, profile.frame_bytes());
        }
    }

    #[test]
    fn malformed_identity_or_nonidle_state_prevents_initialization() {
        let mut bad = known_identity();
        bad[65] = b'2';
        let mut wire = MockWire::default();
        wire.exchange(&EXTENDED_ID, &bad);
        assert_eq!(
            capture(&mut wire, &profile(300)).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
        assert!(wire.0.is_empty());

        let mut wire = MockWire::default();
        wire.exchange(&EXTENDED_ID, &known_identity());
        let mut status = READY;
        // A simultaneous warm-up and fatal error must never trigger polling.
        status[0] |= 0x82;
        wire.exchange(&STATUS, &status);
        assert_eq!(
            capture(&mut wire, &profile(300)).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        assert!(wire.0.is_empty());
    }

    #[test]
    fn warmup_rechecks_only_status_and_requires_the_selected_holder() {
        let mut warming = HOLDER_READY;
        warming[0] |= 0x02;
        let mut wire = MockWire::default();
        wire.exchange(&STATUS, &warming);
        wire.exchange(&STATUS, &HOLDER_READY);
        check_ready(&mut wire, &[HOLDER_READY]).unwrap();
        assert!(wire.0.is_empty());

        wire.exchange(&STATUS, &warming);
        assert_eq!(
            wait_for_ready(&mut wire, &[HOLDER_READY], Duration::ZERO)
                .unwrap_err()
                .kind(),
            io::ErrorKind::TimedOut
        );
        wire.exchange(&STATUS, &warming);
        assert_eq!(
            check_ready(&mut wire, &[READY]).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        assert!(wire.0.is_empty());
    }

    #[test]
    fn scan_start_errors_never_repeat_the_command_or_read_the_raster() {
        for (byte, value, kind) in [
            (0, 0, io::ErrorKind::InvalidData),
            (1, 0x52, io::ErrorKind::WouldBlock),
            (1, 0x92, io::ErrorKind::Other),
            (1, 0xd2, io::ErrorKind::Other),
            (6, 0x01, io::ErrorKind::InvalidData),
        ] {
            let mut wire = MockWire::prepared(&profile(150));
            let Some(Exchange::Read { received, .. }) = wire.0.back_mut() else {
                panic!("expected the scan header");
            };
            received[byte] = value;
            let error = capture(&mut wire, &profile(150)).unwrap_err();
            assert_eq!(error.kind(), kind);
            assert!(error.to_string().contains("FS G"));
            assert!(wire.0.is_empty());
        }
    }

    #[test]
    fn malformed_raster_stops_without_ack_or_partial_frame() {
        let selected = &profile(300);
        for received in [
            vec![0; selected.block_bytes() - 1],
            vec![0x80; selected.block_bytes() + 1],
        ] {
            let mut wire = MockWire::prepared(selected);
            wire.0.push_back(Exchange::Read {
                requested: selected.block_bytes() + 1,
                received,
            });
            assert_eq!(
                capture(&mut wire, selected).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
            assert!(wire.0.is_empty());
        }
    }
}
