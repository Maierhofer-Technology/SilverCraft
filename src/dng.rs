//! Uncompressed RGB16 Linear DNG handoff for raw developers.
use super::{
    GENERATED_BY, INFRARED_LINK, REPLAY_DESCRIPTION, open_rgb16_tiff, packed_plane_size,
    prepare_output_file, verify_tiff_samples,
};
use scanner_interface::{RawFrame, replay_frame};
use serde::Serialize;
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::Path,
};
use tiff::{
    ColorType,
    decoder::Decoder,
    encoder::{Rational, SRational, TiffEncoder, colortype},
    tags::{PhotometricInterpretation, Tag},
};

// Adobe Digital Negative Specification, chapter 4 (TIFF tags) and chapter 5 (DNG tags).
const LINEAR_RAW: u16 = 34_892;
const DNG_VERSION: Tag = Tag::Unknown(50_706);
const DNG_BACKWARD_VERSION: Tag = Tag::Unknown(50_707);
const UNIQUE_CAMERA_MODEL: Tag = Tag::Unknown(50_708);
const BLACK_LEVEL: Tag = Tag::Unknown(50_714);
const WHITE_LEVEL: Tag = Tag::Unknown(50_717);
const DEFAULT_CROP_ORIGIN: Tag = Tag::Unknown(50_719);
const DEFAULT_CROP_SIZE: Tag = Tag::Unknown(50_720);
const COLOR_MATRIX_1: Tag = Tag::Unknown(50_721);
const AS_SHOT_NEUTRAL: Tag = Tag::Unknown(50_728);
const CALIBRATION_ILLUMINANT_1: Tag = Tag::Unknown(50_778);
const ACTIVE_AREA: Tag = Tag::Unknown(50_829);
const DESCRIPTION: &str = "SilverCraft Linear DNG. It contains unchanged RGB16 samples. Color rendering uses an uncalibrated linear sRGB fallback.";

#[derive(Debug, Serialize)]
pub struct ExportReport {
    pub width: u32,
    pub height: u32,
    pub verified_rgb_samples: usize,
    pub infrared_in_source: bool,
}

/// Keep all RGB16 samples of an archived TIFF in an editing copy.
/// The source TIFF retains any infrared data and the original metadata.
pub fn export_tiff(source: &Path, output: &Path) -> io::Result<ExportReport> {
    let frame = open_rgb16_tiff(source)?;
    let description = Decoder::new(File::open(source)?)
        .and_then(|mut decoder| decoder.get_tag_ascii_string(Tag::ImageDescription))
        .ok()
        .filter(|text| text.lines().next() == Some(GENERATED_BY));
    write(&frame, output, description.as_deref())
}

pub fn export_replay(output: &Path) -> io::Result<ExportReport> {
    write(&replay_frame(), output, Some(REPLAY_DESCRIPTION))
}

fn write(frame: &RawFrame, output: &Path, provenance: Option<&str>) -> io::Result<ExportReport> {
    if !output
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("dng"))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Choose a .dng filename.",
        ));
    }
    let (width, height) = (frame.width(), frame.height());
    if packed_plane_size(width, height, 3).is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Choose an RGB16 frame of at most 1 GiB.",
        ));
    }
    let mut file = prepare_output_file(output)?;
    let mut description = DESCRIPTION.to_owned();
    for line in provenance.into_iter().flat_map(str::lines) {
        if line != INFRARED_LINK
            && line != crate::NATIVE_IR_LINK
            && line.is_ascii()
            && !line.contains('\0')
        {
            description.push('\n');
            description.push_str(line);
        }
    }
    if frame.infrared_samples().is_some() {
        description.push_str("\nInfrared samples are retained in the source TIFF.");
    }

    {
        let mut writer = TiffEncoder::new(file.as_file_mut()).map_err(io::Error::other)?;
        let mut image = writer
            .new_image::<colortype::RGB16>(width, height)
            .map_err(io::Error::other)?;
        let tags = image.encoder();
        tags.write_tag(Tag::PhotometricInterpretation, LINEAR_RAW)
            .map_err(io::Error::other)?;
        tags.write_tag(Tag::NewSubfileType, 0_u32)
            .map_err(io::Error::other)?;
        tags.write_tag(Tag::Orientation, 1_u16)
            .map_err(io::Error::other)?;
        tags.write_tag(
            Tag::Software,
            concat!("SilverCraft ", env!("CARGO_PKG_VERSION")),
        )
        .map_err(io::Error::other)?;
        tags.write_tag(Tag::ImageDescription, description.as_str())
            .map_err(io::Error::other)?;
        tags.write_tag(DNG_VERSION, &[1_u8, 4, 0, 0][..])
            .map_err(io::Error::other)?;
        tags.write_tag(DNG_BACKWARD_VERSION, &[1_u8, 1, 0, 0][..])
            .map_err(io::Error::other)?;
        tags.write_tag(UNIQUE_CAMERA_MODEL, "SilverCraft Uncalibrated Scanner RGB")
            .map_err(io::Error::other)?;
        tags.write_tag(BLACK_LEVEL, &[0_u16; 3][..])
            .map_err(io::Error::other)?;
        tags.write_tag(WHITE_LEVEL, &[u32::from(u16::MAX); 3][..])
            .map_err(io::Error::other)?;
        tags.write_tag(DEFAULT_CROP_ORIGIN, &[0_u32, 0][..])
            .map_err(io::Error::other)?;
        tags.write_tag(DEFAULT_CROP_SIZE, &[width, height][..])
            .map_err(io::Error::other)?;
        tags.write_tag(ACTIVE_AREA, &[0_u32, 0, height, width][..])
            .map_err(io::Error::other)?;
        tags.write_tag(CALIBRATION_ILLUMINANT_1, 21_u16)
            .map_err(io::Error::other)?; // D65
        // DNG requires XYZ-to-camera ColorMatrix1 for color. Use the inverse linear
        // sRGB matrix for an explicitly uncalibrated rendering of the stored samples.
        let xyz_to_linear_srgb = [
            32404542, -15371385, -4985314, -9692660, 18760108, 415560, 556434, -2040259, 10572252,
        ]
        .map(|n| SRational { n, d: 10_000_000 });
        tags.write_tag(COLOR_MATRIX_1, xyz_to_linear_srgb.as_slice())
            .map_err(io::Error::other)?;
        let neutral = std::array::from_fn::<_, 3, _>(|_| Rational { n: 1, d: 1 });
        tags.write_tag(AS_SHOT_NEUTRAL, neutral.as_slice())
            .map_err(io::Error::other)?;
        image
            .write_data(frame.samples())
            .map_err(io::Error::other)?;
    }
    file.as_file().sync_all()?;
    verify(&file, frame)?;
    file.persist_noclobber(output)
        .map_err(|error| error.error)?;
    Ok(ExportReport {
        width,
        height,
        verified_rgb_samples: frame.samples().len(),
        infrared_in_source: frame.infrared_samples().is_some(),
    })
}

fn verify(file: &tempfile::NamedTempFile, frame: &RawFrame) -> io::Result<()> {
    let mut decoder = Decoder::new(Readback::new(file.reopen()?)?).map_err(io::Error::other)?;
    if decoder.dimensions().map_err(io::Error::other)? != (frame.width(), frame.height())
        || decoder.colortype().map_err(io::Error::other)? != ColorType::RGB(16)
        || decoder
            .get_tag_u32_vec(DNG_VERSION)
            .map_err(io::Error::other)?
            != [1, 4, 0, 0]
        || decoder.more_images()
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "DNG readback differs from the original frame.",
        ));
    }
    verify_tiff_samples(&mut decoder, frame.samples())
}

// The TIFF decoder does not recognize DNG's LinearRaw photometric value. It
// can decode the same uncompressed strip layout as RGB16, so expose only that
// tag as ordinary RGB during verification. The file itself is never changed.
struct Readback {
    file: File,
    offset: u64,
    replacement: [u8; 2],
}

impl Readback {
    fn new(mut file: File) -> io::Result<Self> {
        let invalid = || {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "Malformed Linear DNG directory.",
            )
        };
        let mut header = [0; 8];
        file.read_exact(&mut header)?;
        let little_endian = match &header[..4] {
            b"II*\0" => true,
            b"MM\0*" => false,
            _ => return Err(invalid()),
        };
        let word = |bytes| {
            if little_endian {
                u16::from_le_bytes(bytes)
            } else {
                u16::from_be_bytes(bytes)
            }
        };
        let long = |bytes| {
            if little_endian {
                u32::from_le_bytes(bytes)
            } else {
                u32::from_be_bytes(bytes)
            }
        };
        let rgb = PhotometricInterpretation::RGB.to_u16();
        let replacement = if little_endian {
            rgb.to_le_bytes()
        } else {
            rgb.to_be_bytes()
        };
        file.seek(SeekFrom::Start(u64::from(long(
            header[4..].try_into().unwrap(),
        ))))?;
        let mut count = [0; 2];
        file.read_exact(&mut count)?;
        for _ in 0..word(count) {
            let mut entry = [0; 12];
            file.read_exact(&mut entry)?;
            if word(entry[..2].try_into().unwrap()) != Tag::PhotometricInterpretation.to_u16() {
                continue;
            }
            if word(entry[2..4].try_into().unwrap()) != 3
                || long(entry[4..8].try_into().unwrap()) != 1
                || word(entry[8..10].try_into().unwrap()) != LINEAR_RAW
            {
                return Err(invalid());
            }
            let offset = file.stream_position()? - 4;
            file.rewind()?;
            return Ok(Self {
                file,
                offset,
                replacement,
            });
        }
        Err(invalid())
    }
}

impl Read for Readback {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let start = self.file.stream_position()?;
        let count = self.file.read(buf)?;
        for (index, replacement) in self.replacement.into_iter().enumerate() {
            if let Some(position) = (self.offset + index as u64).checked_sub(start)
                && position < count as u64
            {
                buf[position as usize] = replacement;
            }
        }
        Ok(count)
    }
}

impl Seek for Readback {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.file.seek(pos)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linear_dng_preserves_rgb16_and_refuses_existing_output() {
        let tmp = tempfile::tempdir().unwrap();
        let output = tmp.path().join("transmission.dng");
        let report = export_replay(&output).unwrap();
        let expected = replay_frame();
        assert_eq!(report.verified_rgb_samples, expected.samples().len());
        let mut reader =
            Decoder::new(Readback::new(File::open(&output).unwrap()).unwrap()).unwrap();
        assert!(
            reader
                .get_tag_ascii_string(Tag::ImageDescription)
                .unwrap()
                .contains("software replay")
        );
        verify_tiff_samples(&mut reader, expected.samples()).unwrap();
        assert_eq!(
            export_replay(&output).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
    }
}
