//! Scanner discovery and lossless exports shared by the desktop, CLI, and MCP.
use std::{
    fs::{self, File},
    io::{self, Read},
    path::Path,
};

use reflecta_rps10m::calibration::{SENSOR_COLUMNS, ShadingCalibration};
use scanner_interface::{RawFrame, UsbDevice, list_usb_devices};
use serde::Serialize;
use tiff::{
    ColorType,
    decoder::{Decoder, DecodingResult},
    encoder::{Rational, TiffEncoder, colortype},
    tags::Tag,
};

pub mod mcp;

pub const REPLAY_DESCRIPTION: &str = "SilverCraft synthetic negative fixture. Source: software replay. Samples: uncorrected 16-bit RGB, interleaved, top-down. No scanner, exposure, profile, or optical resolution is implied.";
const EXTERNAL_DESCRIPTION: &str = "Externally supplied RGB16LE plane, interleaved, top-down. Scanner and prior processing are unknown. SilverCraft preserved the supplied sample values.";
const MAX_PLANE_BYTES: u64 = 1 << 30;

enum FrameOrigin<'a> {
    SyntheticReplay,
    ExternalRgb16Le,
    NativeRps {
        dpi: u32,
        shading: Option<&'a ShadingCalibration>,
        focus: Option<&'a reflecta_rps10m::focus::FocusVerification>,
    },
}

#[derive(Clone, Debug, Serialize)]
pub struct ScannerCandidate {
    pub family: &'static str,
    pub usb_id: String,
    pub product_name: Option<String>,
    pub location: String,
    /// Discovery does not establish an optical acquisition capability.
    pub capture_available: bool,
    /// A matching USB bridge still requires an active firmware and model check.
    pub capture_requires_identification: bool,
}

pub fn scanner_candidates() -> io::Result<Vec<ScannerCandidate>> {
    Ok(classify_usb_devices(list_usb_devices()?))
}

fn classify_usb_devices(devices: Vec<UsbDevice>) -> Vec<ScannerCandidate> {
    let mut candidates = Vec::new();
    for device in devices {
        let (family, capture_requires_identification) = if reflecta_rps10m::matches(&device) {
            ("Reflecta RPS family", true)
        } else if epson_v850::matches(&device) {
            ("Epson V800/V850 family", false)
        } else {
            continue;
        };
        candidates.push(ScannerCandidate {
            family,
            usb_id: format!("{:04x}:{:04x}", device.vendor_id, device.product_id),
            product_name: device.product_name,
            location: device.location,
            capture_available: false,
            capture_requires_identification,
        });
    }
    candidates.sort_by(|a, b| a.location.cmp(&b.location));
    candidates
}

#[derive(Debug, Serialize)]
pub struct ExportReport {
    pub source: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provenance: Option<&'static str>,
    pub width: u32,
    pub height: u32,
    pub bits_per_channel: u8,
    pub verified_rgb_samples: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub focus: Option<ScanFocusReport>,
}

pub fn export_replay(path: &Path) -> io::Result<ExportReport> {
    write_verified_tiff(
        &scanner_interface::replay_frame(),
        path,
        FrameOrigin::SyntheticReplay,
    )
}

/// Preserve one externally obtained top-down plane of packed little-endian RGB16.
pub fn export_rgb16le(
    width: u32,
    height: u32,
    input: &Path,
    output: &Path,
) -> io::Result<ExportReport> {
    let size = u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|pixels| pixels.checked_mul(6))
        .filter(|&bytes| bytes > 0 && bytes <= MAX_PLANE_BYTES)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Dimensions must describe a nonempty RGB16 plane of at most 1 GiB.",
            )
        })?;
    // Check special files before opening them, since opening a FIFO can block.
    if !fs::metadata(input)?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Choose a regular file containing the RGB16LE plane.",
        ));
    }
    let mut file = File::open(input)?;
    let actual = file.metadata()?.len();
    if actual != size {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Expected {size} bytes for {width} x {height} RGB16LE, found {actual}."),
        ));
    }

    // Convert in fixed-size chunks so the only full-plane allocation is RawFrame's.
    let mut samples = Vec::new();
    samples
        .try_reserve_exact((size / 2) as usize)
        .map_err(io::Error::other)?;
    let mut buffer = [0_u8; 32 * 1024];
    let mut remaining = size as usize;
    while remaining > 0 {
        let length = remaining.min(buffer.len());
        file.read_exact(&mut buffer[..length])?;
        samples.extend(
            buffer[..length]
                .as_chunks::<2>()
                .0
                .iter()
                .copied()
                .map(u16::from_le_bytes),
        );
        remaining -= length;
    }
    if file.read(&mut buffer[..1])? != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Input grew while the RGB16LE plane was being read.",
        ));
    }
    let frame = RawFrame::new(width, height, samples)?;
    write_verified_tiff(&frame, output, FrameOrigin::ExternalRgb16Le)
}

fn write_verified_tiff(
    frame: &RawFrame,
    path: &Path,
    origin: FrameOrigin<'_>,
) -> io::Result<ExportReport> {
    write_staged_tiff(frame, path, origin, prepare_output(path)?)
}

static DEVICE_OPERATION: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn claim_operation() -> io::Result<std::sync::MutexGuard<'static, ()>> {
    DEVICE_OPERATION
        .try_lock()
        .map_err(|_| io::Error::other("Another scanner operation is in progress."))
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct ScannerCapabilities {
    pub capture: bool,
    pub frame_transport: bool,
    pub fine_transport: bool,
    pub manual_focus: bool,
}

/// A verified session selection. USB addresses are rediscovered after reconnection.
#[derive(Clone, Debug, Serialize)]
#[non_exhaustive]
pub struct ScannerSelection {
    pub family: &'static str,
    pub location: String,
    pub model: String,
    pub firmware: String,
    pub capabilities: ScannerCapabilities,
}

impl ScannerSelection {
    pub fn connect(candidate: &ScannerCandidate) -> io::Result<Self> {
        if candidate.usb_id != "05e3:0144" {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "This scanner family currently supports discovery only.",
            ));
        }
        let _operation = claim_operation()?;
        let scanner = open_rps(Some(&candidate.location))?;
        let supported = scanner.supports_measured_profile();
        let firmware = scanner.identity().identity.revision.to_owned();
        scanner.release()?;
        if !supported {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "No capture profile for the reported scanner model and firmware.",
            ));
        }
        Ok(Self {
            family: "Reflecta RPS family",
            location: candidate.location.clone(),
            model: "RPS 10M / PrimeFilm XAs family".into(),
            firmware,
            capabilities: ScannerCapabilities {
                capture: true,
                frame_transport: true,
                fine_transport: true,
                manual_focus: true,
            },
        })
    }

    pub fn scan(&self, path: &Path, focus: Option<u8>) -> io::Result<ExportReport> {
        scan_rps_at(Some(&self.location), path, focus)
    }
    pub fn focus(&self, position: Option<u8>) -> io::Result<FocusReport> {
        focus_rps_at(Some(&self.location), position)
    }
    pub fn move_film(&self, direction: FilmDirection) -> io::Result<FilmMove> {
        move_rps_at(Some(&self.location), direction)
    }
    pub fn nudge(&self, direction: FilmDirection, steps: u8) -> io::Result<NudgeReport> {
        nudge_rps_at(Some(&self.location), direction, steps)
    }
}

pub fn inspect_scanner(location: &str) -> io::Result<ScannerSelection> {
    reflecta_rps10m::transport::validate_usb_location(location)?;
    let candidate = scanner_candidates()?
        .into_iter()
        .find(|candidate| candidate.location == location)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "Selected USB location is no longer present.",
            )
        })?;
    ScannerSelection::connect(&candidate)
}

fn open_rps(location: Option<&str>) -> io::Result<reflecta_rps10m::transport::IdentifiedScanner> {
    use reflecta_rps10m::transport::Scanner;
    match location {
        Some(address) => Scanner::open_at(address),
        None => Scanner::open_unique(),
    }?
    .identify()
}

/// Scan the current film gate and publish a new, sample-verified archival TIFF.
pub fn scan_rps10m(path: &Path) -> io::Result<ExportReport> {
    scan_rps10m_with_focus(path, None)
}

pub fn scan_rps10m_with_focus(path: &Path, focus: Option<u8>) -> io::Result<ExportReport> {
    scan_rps_at(None, path, focus)
}
pub fn scan_rps_at(
    location: Option<&str>,
    path: &Path,
    focus: Option<u8>,
) -> io::Result<ExportReport> {
    let output = prepare_output(path)?;
    let _operation = claim_operation()?;
    let scanner = open_rps(location)?;
    let capture = reflecta_rps10m::acquisition::capture_current_frame_with_focus(scanner, focus)?;
    write_staged_tiff(
        &capture.frame,
        path,
        FrameOrigin::NativeRps {
            dpi: capture.dpi,
            shading: capture.shading.as_ref(),
            focus: capture.focus.as_ref(),
        },
        output,
    )
}

/// Step relative to the scanner’s current frame index.
#[derive(Clone, Copy, Debug, Serialize, serde::Deserialize, rmcp::schemars::JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(rename_all = "lowercase")]
pub enum FilmDirection {
    Next,
    Previous,
}

#[derive(Debug, Serialize)]
pub struct FilmMove {
    pub direction: FilmDirection,
    pub expected_index_reported: bool,
    pub status_before: [u8; 8],
    pub status_after: [u8; 8],
}

pub fn film_status_rps10m() -> io::Result<[u8; 8]> {
    film_status_at(None)
}

pub fn film_status_at(location: Option<&str>) -> io::Result<[u8; 8]> {
    let _operation = claim_operation()?;
    open_rps(location)?.film_status()
}

#[derive(Debug, Serialize)]
pub struct NudgeReport {
    pub direction: FilmDirection,
    pub steps: u8,
    pub nominal_step_mm: f64,
    pub status_before: [u8; 8],
    pub status_after: [u8; 8],
}

#[derive(Debug, Serialize)]
pub struct FocusReport {
    pub current: u8,
    pub minimum: u8,
    pub maximum: u8,
    pub relative_index: u8,
}

#[derive(Debug, Serialize)]
pub struct ScanFocusReport {
    pub requested: u8,
    pub before_scan: u8,
    pub after_scan: Option<u8>,
    pub matched_before_and_after: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

pub fn focus_rps10m(position: Option<u8>) -> io::Result<FocusReport> {
    focus_rps_at(None, position)
}
pub fn focus_rps_at(location: Option<&str>, position: Option<u8>) -> io::Result<FocusReport> {
    let _operation = claim_operation()?;
    let scanner = open_rps(location)?;
    let focus = match position {
        Some(value) => scanner.set_focus(value)?,
        None => scanner.focus_status()?,
    };
    Ok(FocusReport {
        current: focus.current,
        minimum: focus.minimum,
        maximum: focus.maximum,
        relative_index: focus.relative_index,
    })
}

impl FilmDirection {
    fn driver(self) -> reflecta_rps10m::film_transport::FilmDirection {
        use reflecta_rps10m::film_transport::FilmDirection as D;
        match self {
            Self::Next => D::Next,
            Self::Previous => D::Previous,
        }
    }
}

pub fn nudge_rps10m(direction: FilmDirection) -> io::Result<NudgeReport> {
    nudge_rps10m_steps(direction, 1)
}

pub fn nudge_rps10m_steps(direction: FilmDirection, steps: u8) -> io::Result<NudgeReport> {
    nudge_rps_at(None, direction, steps)
}
pub fn nudge_rps_at(
    location: Option<&str>,
    direction: FilmDirection,
    steps: u8,
) -> io::Result<NudgeReport> {
    if steps == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Choose at least one fine-positioning step.",
        ));
    }
    let _operation = claim_operation()?;
    let scanner = open_rps(location)?;
    let step = scanner
        .nudge_film_steps(direction.driver(), steps)
        .map_err(io::Error::other)?;
    Ok(NudgeReport {
        direction,
        steps,
        nominal_step_mm: reflecta_rps10m::film_nudge::NOMINAL_STEP_MM,
        status_before: step.status_before,
        status_after: step.status_after,
    })
}

/// Issue one directional movement and report the device's raw status observations.
pub fn move_rps10m(direction: FilmDirection) -> io::Result<FilmMove> {
    move_rps_at(None, direction)
}
pub fn move_rps_at(location: Option<&str>, direction: FilmDirection) -> io::Result<FilmMove> {
    let _operation = claim_operation()?;
    let scanner = open_rps(location)?;
    let receipt = scanner
        .move_film(direction.driver())
        .map_err(io::Error::other)?;
    Ok(FilmMove {
        direction,
        expected_index_reported: receipt.expected_index_reported(),
        status_before: receipt.status_before,
        status_after: receipt.status_after,
    })
}

fn prepare_output(path: &Path) -> io::Result<tempfile::NamedTempFile> {
    let ext = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default();
    if !(ext.eq_ignore_ascii_case("tif") || ext.eq_ignore_ascii_case("tiff")) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Choose a .tif or .tiff filename.",
        ));
    }
    let directory = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    match path.symlink_metadata() {
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "The output path already exists.",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    tempfile::NamedTempFile::new_in(directory)
}

/// Open a top-left, contiguous RGB16 TIFF for the scan workspace.
pub fn open_rgb16_tiff(path: &Path) -> io::Result<RawFrame> {
    open_rgb16_tiff_with_shading(path).map(|(frame, _)| frame)
}

/// Open an RGB16 TIFF and its optional SilverCraft display calibration.
pub fn open_rgb16_tiff_with_shading(
    path: &Path,
) -> io::Result<(RawFrame, Option<ShadingCalibration>)> {
    let mut decoder = Decoder::new(File::open(path)?).map_err(io::Error::other)?;
    let (width, height) = decoder.dimensions().map_err(io::Error::other)?;
    let bytes = u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|n| n.checked_mul(6));
    let tag = |decoder: &mut Decoder<File>, key| -> io::Result<u32> {
        decoder
            .find_tag_unsigned(key)
            .map(|value| value.unwrap_or(1))
            .map_err(io::Error::other)
    };
    if !matches!(bytes, Some(1..=MAX_PLANE_BYTES))
        || decoder.colortype().map_err(io::Error::other)? != ColorType::RGB(16)
        || tag(&mut decoder, Tag::Orientation)? != 1
        || tag(&mut decoder, Tag::PlanarConfiguration)? != 1
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Choose a top-left, packed RGB16 TIFF, up to 1 GiB.",
        ));
    }
    let DecodingResult::U16(pixels) = decoder.read_image().map_err(io::Error::other)? else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "The TIFF has an unsupported sample format.",
        ));
    };
    let shading = (width as usize <= SENSOR_COLUMNS)
        .then(|| decoder.get_tag_u8_vec(SHADING_TAG).ok())
        .flatten()
        .and_then(|bytes| decode_shading_tag(&bytes, width as usize));
    Ok((RawFrame::new(width, height, pixels)?, shading))
}

const RPS_DESCRIPTION: &str = "Reflecta RPS 10M family, model 0x0048, firmware 1.70. Native SilverCraft USB capture at 1250 pixels per inch. Top-down scanner-native transmission RGB16, uncorrected by the host. No inversion or assigned color profile.";

// Private TIFF BYTE tag 65023. Format 1 starts with the magic and version below,
// followed by little-endian binary64 RGB target means and one RGB mean triplet
// per image column, left to right. Width comes from the same TIFF image directory.
const SHADING_TAG: Tag = Tag::Unknown(65_023);
const SHADING_HEADER: &[u8] = b"SilverCraft.Shading\0\x01";

fn encode_shading_tag(shading: &ShadingCalibration) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(SHADING_HEADER.len() + (1 + shading.columns().len()) * 24);
    bytes.extend_from_slice(SHADING_HEADER);
    for &value in shading
        .targets()
        .iter()
        .chain(shading.columns().iter().flatten())
    {
        bytes.extend(value.to_le_bytes());
    }
    bytes
}

fn decode_shading_tag(bytes: &[u8], width: usize) -> Option<ShadingCalibration> {
    let (triplets, remainder) = bytes.strip_prefix(SHADING_HEADER)?.as_chunks::<24>();
    let (targets, columns) = triplets.split_first()?;
    if !remainder.is_empty() || columns.len() != width || width > SENSOR_COLUMNS {
        return None;
    }
    let decode = |triplet: &[u8; 24]| {
        let (values, _) = triplet.as_chunks::<8>();
        std::array::from_fn(|channel| f64::from_le_bytes(values[channel]))
    };
    ShadingCalibration::from_means(decode(targets), columns.iter().map(decode).collect())
}

fn write_staged_tiff(
    frame: &RawFrame,
    path: &Path,
    origin: FrameOrigin<'_>,
    mut file: tempfile::NamedTempFile,
) -> io::Result<ExportReport> {
    let (source, description, provenance) = match origin {
        FrameOrigin::SyntheticReplay => ("synthetic-replay", REPLAY_DESCRIPTION, None),
        FrameOrigin::NativeRps { .. } => (
            "reflecta-rps10m-usb",
            RPS_DESCRIPTION,
            Some(RPS_DESCRIPTION),
        ),
        FrameOrigin::ExternalRgb16Le => (
            "external-rgb16le",
            EXTERNAL_DESCRIPTION,
            Some(EXTERNAL_DESCRIPTION),
        ),
    };
    let focus = match origin {
        FrameOrigin::NativeRps {
            focus: Some(readings),
            ..
        } => Some(ScanFocusReport {
            requested: readings.requested,
            before_scan: readings.before_scan.current,
            after_scan: readings.after_scan.as_ref().ok().map(|state| state.current),
            matched_before_and_after: readings.matched_before_and_after(),
            warning: readings
                .after_scan
                .as_ref()
                .err()
                .cloned()
                .or_else(|| readings.release_warning.clone()),
        }),
        _ => None,
    };
    let description = match &focus {
        Some(reading) => format!(
            "{description} Manual focus requested {}, before exposure {}, after exposure {}. Relative focus units.",
            reading.requested,
            reading.before_scan,
            reading
                .after_scan
                .map(|v| v.to_string())
                .unwrap_or_else(|| "unverified".to_owned())
        ),
        None => description.to_owned(),
    };
    let shading_bytes = match origin {
        FrameOrigin::NativeRps {
            shading: Some(shading),
            ..
        } if shading.columns().len() == frame.width() as usize => Some(encode_shading_tag(shading)),
        _ => None,
    };
    {
        let mut writer = TiffEncoder::new(file.as_file_mut()).map_err(io::Error::other)?;
        let mut image = writer
            .new_image::<colortype::RGB16>(frame.width(), frame.height())
            .map_err(io::Error::other)?;
        let tags = image.encoder();
        tags.write_tag(Tag::ImageDescription, description.as_str())
            .map_err(io::Error::other)?;
        if let Some(bytes) = &shading_bytes {
            tags.write_tag(SHADING_TAG, bytes.as_slice())
                .map_err(io::Error::other)?;
        }
        tags.write_tag(
            Tag::Software,
            concat!("SilverCraft ", env!("CARGO_PKG_VERSION")),
        )
        .map_err(io::Error::other)?;
        tags.write_tag(Tag::Orientation, 1_u16)
            .map_err(io::Error::other)?;
        let (unit, resolution) = match origin {
            FrameOrigin::NativeRps { dpi, .. } => (2, dpi),
            _ => (1, 1),
        };
        tags.write_tag(Tag::ResolutionUnit, unit as u16)
            .map_err(io::Error::other)?;
        for tag in [Tag::XResolution, Tag::YResolution] {
            tags.write_tag(
                tag,
                Rational {
                    n: resolution,
                    d: 1,
                },
            )
            .map_err(io::Error::other)?;
        }
        image
            .write_data(frame.samples())
            .map_err(io::Error::other)?;
    }
    file.as_file().sync_all()?;
    let mut decoder = Decoder::new(file.reopen()?).map_err(io::Error::other)?;
    let mismatch = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "TIFF readback differs from the original frame.",
        )
    };
    let dimensions = decoder.dimensions().map_err(io::Error::other)?;
    let color = decoder.colortype().map_err(io::Error::other)?;
    let stored_description = decoder
        .get_tag_ascii_string(Tag::ImageDescription)
        .map_err(io::Error::other)?;
    if dimensions != (frame.width(), frame.height())
        || color != ColorType::RGB(16)
        || stored_description != description
    {
        return Err(mismatch());
    }
    if let Some(bytes) = &shading_bytes
        && decoder
            .get_tag_u8_vec(SHADING_TAG)
            .map_err(io::Error::other)?
            != *bytes
    {
        return Err(mismatch());
    }
    let mut remaining = frame.samples();
    for index in 0..decoder.strip_count().map_err(io::Error::other)? {
        let DecodingResult::U16(values) = decoder.read_chunk(index).map_err(io::Error::other)?
        else {
            return Err(mismatch());
        };
        remaining = remaining
            .strip_prefix(values.as_slice())
            .ok_or_else(mismatch)?;
    }
    if !remaining.is_empty() {
        return Err(mismatch());
    }
    // Close the reader before publication, including on Windows.
    drop(decoder);
    file.persist_noclobber(path).map_err(|error| error.error)?;
    Ok(ExportReport {
        source,
        provenance,
        width: frame.width(),
        height: frame.height(),
        bits_per_channel: 16,
        verified_rgb_samples: frame.samples().len(),
        focus,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_reports_candidates_and_never_grants_hardware_capabilities() {
        let device = |vendor_id, product_id, location: &str| UsbDevice {
            vendor_id,
            product_id,
            product_name: Some("Scanner".into()),
            location: location.into(),
        };
        let candidates = classify_usb_devices(vec![
            device(0x05e3, 0x0144, "bus:2"),
            device(0x04b8, 0x0151, "bus:1"),
            device(0x1234, 0x0144, "bus:3"),
        ]);
        assert_eq!(candidates.len(), 2);
        let epson = &candidates[0];
        let reflecta = &candidates[1];
        assert_eq!(epson.location, "bus:1");
        assert_eq!(reflecta.usb_id, "05e3:0144");
        assert!(
            candidates
                .iter()
                .all(|candidate| !candidate.capture_available)
        );
        assert!(!epson.capture_requires_identification);
        assert!(reflecta.capture_requires_identification);
        assert_eq!(
            ScannerSelection::connect(epson).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
    }

    #[test]
    fn full_precision_pixels_provenance_and_no_clobber() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("negative.tif");
        let pixels = vec![0, 1, 255, 256, 511, u16::MAX];
        let frame = RawFrame::new(2, 1, pixels.clone()).unwrap();
        let report = write_verified_tiff(&frame, &path, FrameOrigin::SyntheticReplay).unwrap();
        assert_eq!(report.verified_rgb_samples, 6);
        let mut decoder = Decoder::new(std::fs::File::open(&path).unwrap()).unwrap();
        assert_eq!(
            decoder.get_tag_ascii_string(Tag::ImageDescription).unwrap(),
            REPLAY_DESCRIPTION
        );
        assert!(matches!(decoder.read_image().unwrap(), DecodingResult::U16(v) if v == pixels));
        drop(decoder);
        let original = std::fs::read(&path).unwrap();
        assert!(export_replay(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn shading_roundtrips_without_changing_samples_or_provenance() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("synthetic-native-fixture.tif");
        let frame = RawFrame::new(2, 1, vec![1, 200, 201, 255, 256, u16::MAX]).unwrap();
        let shading =
            ShadingCalibration::from_means([3., 5., 8.], vec![[2., 2., 1.], [3., 7., 8.]]).unwrap();
        let report = write_verified_tiff(
            &frame,
            &path,
            FrameOrigin::NativeRps {
                dpi: 1250,
                shading: Some(&shading),
                focus: None,
            },
        )
        .unwrap();
        assert_eq!(report.provenance, Some(RPS_DESCRIPTION));
        let mut independent = Decoder::new(File::open(&path).unwrap()).unwrap();
        assert_eq!(
            independent
                .get_tag_ascii_string(Tag::ImageDescription)
                .unwrap(),
            RPS_DESCRIPTION,
        );
        assert!(
            matches!(independent.read_image().unwrap(), DecodingResult::U16(v) if v == frame.samples()),
        );
        assert_eq!(
            open_rgb16_tiff_with_shading(&path).unwrap(),
            (frame.clone(), Some(shading)),
        );
        assert_eq!(open_rgb16_tiff(&path).unwrap(), frame);
    }

    #[test]
    fn ignores_an_external_tiffs_incompatible_shading_tag() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("synthetic-external-fixture.tif");
        let pixels = [12, 513, u16::MAX];
        let mut file = File::create(&path).unwrap();
        let mut writer = TiffEncoder::new(&mut file).unwrap();
        let mut image = writer.new_image::<colortype::RGB16>(1, 1).unwrap();
        image
            .encoder()
            .write_tag(SHADING_TAG, b"Other TIFF metadata".as_slice())
            .unwrap();
        image.write_data(&pixels).unwrap();
        drop(file);
        let (opened, shading) = open_rgb16_tiff_with_shading(&path).unwrap();
        assert_eq!(opened.samples(), &pixels);
        assert!(shading.is_none());
    }
}
