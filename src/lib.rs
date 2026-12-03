//! Scanner discovery and lossless exports shared by the desktop, CLI, and MCP.
use std::{io, path::Path};

use scanner_interface::{RawFrame, list_usb_devices};
use serde::Serialize;
use tiff::{
    ColorType,
    decoder::{Decoder, DecodingResult},
    encoder::{TiffEncoder, colortype},
    tags::Tag,
};

pub mod mcp;

pub const REPLAY_DESCRIPTION: &str = "SilverCraft synthetic negative fixture. Source: software replay. Samples: uncorrected 16-bit RGB, interleaved, top-down. No scanner, exposure, profile, or optical resolution is implied.";

#[derive(Debug, Serialize)]
pub struct ScannerCandidate {
    pub family: &'static str,
    pub usb_id: String,
    pub product_name: Option<String>,
    pub location: String,
    pub capture_available: bool,
}

pub fn scanner_candidates() -> io::Result<Vec<ScannerCandidate>> {
    let mut candidates = Vec::new();
    for device in list_usb_devices()? {
        let family = if reflecta_rps10m::matches(&device) {
            "Reflecta RPS family"
        } else if epson_v850::matches(&device) {
            "Epson V800/V850 family"
        } else {
            continue;
        };
        candidates.push(ScannerCandidate {
            family,
            usb_id: format!("{:04x}:{:04x}", device.vendor_id, device.product_id),
            product_name: device.product_name,
            location: device.location,
            capture_available: false,
        });
    }
    candidates.sort_by(|a, b| a.location.cmp(&b.location));
    Ok(candidates)
}

#[derive(Debug, Serialize)]
pub struct ExportReport {
    pub source: &'static str,
    pub width: u32,
    pub height: u32,
    pub bits_per_channel: u8,
    pub verified_rgb_samples: usize,
}

pub fn export_replay(path: &Path) -> io::Result<ExportReport> {
    export_replay_frame(&scanner_interface::replay_frame(), path)
}

/// Save the selected software replay exactly as acquired. Persist only after the
/// dimensions, provenance tag, and every decoded sample have been checked.
pub fn export_replay_frame(frame: &RawFrame, path: &Path) -> io::Result<ExportReport> {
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
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    {
        let mut writer = TiffEncoder::new(file.as_file_mut()).map_err(io::Error::other)?;
        let mut image = writer
            .new_image::<colortype::RGB16>(frame.width(), frame.height())
            .map_err(io::Error::other)?;
        let tags = image.encoder();
        tags.write_tag(Tag::ImageDescription, REPLAY_DESCRIPTION)
            .map_err(io::Error::other)?;
        tags.write_tag(
            Tag::Software,
            concat!("SilverCraft ", env!("CARGO_PKG_VERSION")),
        )
        .map_err(io::Error::other)?;
        tags.write_tag(Tag::Orientation, 1_u16)
            .map_err(io::Error::other)?;
        // TIFF encoders may assign a default resolution. Unitless 1:1 explicitly
        // describes square pixels without assigning an optical DPI to the fixture.
        tags.write_tag(Tag::ResolutionUnit, 1_u16)
            .map_err(io::Error::other)?;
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
    let description = decoder
        .get_tag_ascii_string(Tag::ImageDescription)
        .map_err(io::Error::other)?;
    if dimensions != (frame.width(), frame.height())
        || color != ColorType::RGB(16)
        || description != REPLAY_DESCRIPTION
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
        source: "synthetic-replay",
        width: frame.width(),
        height: frame.height(),
        bits_per_channel: 16,
        verified_rgb_samples: frame.samples().len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_precision_pixels_provenance_and_no_clobber() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("negative.tif");
        let pixels = vec![0, 1, 255, 256, 511, u16::MAX];
        let frame = RawFrame::new(2, 1, pixels.clone()).unwrap();
        let report = export_replay_frame(&frame, &path).unwrap();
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
}
