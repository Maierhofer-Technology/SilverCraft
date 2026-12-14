//! Explicit infrared pairing and export of derived copies. All paths
//! publish through the same no-overwrite, sample-verified TIFF writer.
use super::{
    EPSON_DESCRIPTION, EXTERNAL_DESCRIPTION, EXTERNAL_RGBI_DESCRIPTION, ExportReport, FrameOrigin,
    GENERATED_BY, RPS_DESCRIPTION, append_carrier, has_mounted_slide_marker, image_description,
    open_rgb16_tiff_with_shading, packed_plane_size, repair::Recipe, top_left_contiguous,
    write_verified_tiff,
};
use std::{
    fs::{self, File},
    io,
    path::Path,
};
use tiff::{
    ColorType,
    decoder::{Decoder, DecodingResult, Limits, ifd::Value},
    tags::{PhotometricInterpretation, Tag},
};

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

fn decoder(path: &Path) -> io::Result<Decoder<File>> {
    if !fs::metadata(path)?.is_file() {
        return Err(invalid("Choose a regular TIFF file."));
    }
    Decoder::new(File::open(path)?).map_err(io::Error::other)
}

// The writer supports square pixels at an integer number of pixels per inch.
// Only retain an exact, explicitly dimensioned resolution.
fn resolution(reader: &mut Decoder<File>) -> Option<u32> {
    let (num, den) = match reader.get_tag_unsigned::<u16>(Tag::ResolutionUnit).ok()? {
        2 => (1, 1),
        3 => (254, 100),
        _ => return None,
    };
    let mut axis = |tag| {
        let Value::Rational(n, d) = reader.get_tag(tag).ok()? else {
            return None;
        };
        let (n, d) = (u64::from(n) * num, u64::from(d) * den);
        if n == 0 || d == 0 || !n.is_multiple_of(d) {
            return None;
        }
        u32::try_from(n / d).ok()
    };
    let x = axis(Tag::XResolution)?;
    (x == axis(Tag::YResolution)?).then_some(x)
}

// Never copy arbitrary TIFF text, filenames or scanner identifiers to outputs.
const SYNTHETIC: &str = "Synthetic source";
const EXTERNAL: &str = "External TIFF with unknown acquisition history";
const REPAIR_HEADER: &str = "Derived RGB16 dust and scratch repair.";
const REPAIRED: &str = "SilverCraft repaired RGB16 derivative";

fn provenance(text: &str) -> (&'static str, bool) {
    let synthetic = text.to_ascii_lowercase().contains("synthetic");
    let generated = text.lines().next() == Some(GENERATED_BY);
    // A prior repair takes precedence over any nested acquisition history.
    if generated
        && text.lines().any(|line| {
            line.starts_with(REPAIR_HEADER) || line.strip_prefix("RGB source: ") == Some(REPAIRED)
        })
    {
        return (REPAIRED, synthetic);
    }
    if synthetic {
        return (SYNTHETIC, true);
    }
    if generated {
        for (marker, label) in [
            (RPS_DESCRIPTION, "SilverCraft reflecta RPS 10M USB capture"),
            (
                crate::RPS_SLIDE_DESCRIPTION,
                "SilverCraft reflecta RPS 10M USB capture",
            ),
            (EPSON_DESCRIPTION, "SilverCraft Epson V850 USB capture"),
            (
                crate::EPSON_PAPER_DESCRIPTION,
                "SilverCraft Epson reflective USB capture",
            ),
            (EXTERNAL_DESCRIPTION, "Externally supplied RGB16LE plane"),
            (
                EXTERNAL_RGBI_DESCRIPTION,
                "Externally supplied RGB16LE and infrared16LE planes",
            ),
        ] {
            if text.lines().any(|line| {
                line.starts_with(marker) || line.strip_prefix("RGB source: ") == Some(label)
            }) {
                return (label, false);
            }
        }
    }
    (EXTERNAL, false)
}

/// Pair a user-confirmed, registered infrared image with untouched RGB16.
/// Passing the same path twice selects the second image directory explicitly.
pub fn pair_infrared(source: &Path, infrared: &Path, output: &Path) -> io::Result<ExportReport> {
    pair(source, infrared, output, None)
}

/// Pair only if the source still contains the original frame shown on screen.
pub fn pair_infrared_checked(
    source: &Path,
    infrared: &Path,
    output: &Path,
    displayed: &crate::RawFrame,
) -> io::Result<ExportReport> {
    pair(source, infrared, output, Some(displayed))
}

fn pair(
    source: &Path,
    infrared: &Path,
    output: &Path,
    displayed: Option<&crate::RawFrame>,
) -> io::Result<ExportReport> {
    let mut primary = decoder(source)?;
    let dimensions @ (width, height) = primary.dimensions().map_err(io::Error::other)?;
    let total = packed_plane_size(width, height, 4)
        .ok_or_else(|| invalid("Choose RGB16 and infrared planes totaling at most 1 GiB."))?;
    let dpi = resolution(&mut primary);
    let original = image_description(&mut primary).unwrap_or_default();
    let (rgb_source, synthetic_rgb) = provenance(&original);
    let embedded = source == infrared;
    if primary.more_images() != embedded {
        return Err(invalid(
            "Choose one RGB16 image and one infrared image, or select the same two-image TIFF twice.",
        ));
    }
    let mut ir = if embedded {
        primary.next_image().map_err(io::Error::other)?;
        primary
    } else {
        decoder(infrared)?
    };
    let color = ir.colortype().map_err(io::Error::other)?;
    if ir.more_images()
        || ir.dimensions().map_err(io::Error::other)? != dimensions
        || !matches!(color, ColorType::Gray(8 | 16))
        || ir
            .get_tag_unsigned::<u16>(Tag::PhotometricInterpretation)
            .map_err(io::Error::other)?
            != PhotometricInterpretation::BlackIsZero.to_u16()
        || !top_left_contiguous(&mut ir)?
    {
        return Err(invalid(
            "Infrared must be one top-left BlackIsZero Gray8 or Gray16 image matching the RGB dimensions.",
        ));
    }
    let synthetic =
        synthetic_rgb || image_description(&mut ir).is_some_and(|text| provenance(&text).1);
    let (frame, shading) = open_rgb16_tiff_with_shading(source)?;
    if (frame.width(), frame.height()) != dimensions {
        return Err(invalid(
            "The RGB dimensions changed during pairing. Reopen the frame.",
        ));
    }
    if displayed.is_some_and(|original| original != &frame) {
        return Err(invalid(
            "The RGB source changed. Reopen the frame before pairing infrared.",
        ));
    }
    if frame.infrared_samples().is_some() {
        return Err(invalid(
            "This TIFF already contains a registered infrared plane.",
        ));
    }
    let mut limits = Limits::default();
    limits.decoding_buffer_size = limits.decoding_buffer_size.max((total / 4) as usize);
    let (samples, encoding) = match ir
        .with_limits(limits)
        .read_image()
        .map_err(io::Error::other)?
    {
        DecodingResult::U8(data) if color == ColorType::Gray(8) => (
            data.into_iter()
                .map(|value| u16::from(value) * 257)
                .collect(),
            "Gray8 infrared samples scaled reversibly to Gray16 by multiplying by 257.",
        ),
        DecodingResult::U16(data) if color == ColorType::Gray(16) => {
            (data, "Gray16 infrared samples preserved unchanged.")
        }
        _ => return Err(invalid("Infrared samples must be unsigned integers.")),
    };
    let frame = frame.with_registered_infrared(samples)?;
    let location = if embedded {
        "the second TIFF image"
    } else {
        "a separate TIFF"
    };
    let label = if synthetic { "Synthetic " } else { "" };
    let mut description = format!(
        "{label}RGB16 and infrared pair. Original RGB16 samples preserved. The user identified {location} as registered infrared. {encoding}\nRGB source: {rgb_source}"
    );
    append_carrier(&mut description, has_mounted_slide_marker(&original));
    if let Some(request) = crate::recipes::parse_request(&original) {
        // A newly paired image can be a derivative of a native RGBI capture.
        // Its new IR plane is user-registered, independent of the source request.
        if request.native_infrared() {
            description.push_str("\nParent ");
            description.push_str(&serde_json::to_string(&request).map_err(io::Error::other)?);
        } else {
            crate::recipes::append_request(&mut description, &request)?;
        }
    }
    write_verified_tiff(
        &frame,
        output,
        FrameOrigin::Derived {
            kind: if synthetic {
                "synthetic-paired-rgbi16"
            } else {
                "paired-rgbi16"
            },
            description: &description,
            dpi,
            shading: shading.as_ref(),
        },
    )
}

/// Render the recipe saved alongside the original TIFF.
pub fn export_repaired(source: &Path, output: &Path) -> io::Result<ExportReport> {
    export(source, output, Edits::Saved)
}

/// Render only if the saved file still matches the frame and edits on screen.
pub fn export_checked(
    source: &Path,
    output: &Path,
    displayed: &Recipe,
) -> io::Result<ExportReport> {
    export(source, output, Edits::Displayed(displayed))
}

/// Use only the tagged infrared plane. Ignore and preserve any manual edits.
pub fn export_auto(source: &Path, output: &Path, sensitivity: u8) -> io::Result<ExportReport> {
    export(source, output, Edits::Automatic(sensitivity))
}

enum Edits<'a> {
    Saved,
    Displayed(&'a Recipe),
    Automatic(u8),
}

fn export(source: &Path, output: &Path, edits: Edits<'_>) -> io::Result<ExportReport> {
    let mut primary = decoder(source)?;
    let dpi = resolution(&mut primary);
    let original = image_description(&mut primary).unwrap_or_default();
    let (rgb_source, synthetic) = provenance(&original);
    let (frame, shading) = open_rgb16_tiff_with_shading(source)?;
    let recipe = match edits {
        Edits::Saved => Recipe::load(source, &frame)?,
        Edits::Displayed(displayed) => displayed.load_displayed(source, &frame)?,
        Edits::Automatic(sensitivity) => {
            let mut recipe = Recipe::default();
            recipe.set_infrared(Some(sensitivity))?;
            recipe
        }
    };
    if recipe.is_empty() {
        return Err(invalid("Save a dust or scratch repair before exporting."));
    }
    let rendered = recipe.render(&frame)?;
    if rendered.count == 0 || rendered.frame.samples() == frame.samples() {
        return Err(invalid(
            "The current repair does not change any RGB samples.",
        ));
    }
    drop(frame);
    let mode = match recipe.infrared() {
        Some(sensitivity) => format!("Infrared sensitivity {sensitivity} of 100."),
        None => "Manual brush only.".to_owned(),
    };
    let label = if synthetic && rgb_source != SYNTHETIC {
        "Synthetic source. "
    } else {
        ""
    };
    let mut description = format!(
        "{REPAIR_HEADER} {label}Masked pixels: {}. {mode} The source TIFF retains the original samples.\nRGB source: {rgb_source}",
        rendered.count
    );
    append_carrier(&mut description, has_mounted_slide_marker(&original));
    if let Some(request) = crate::recipes::parse_request(&original) {
        crate::recipes::append_request(&mut description, &request)?;
    }
    write_verified_tiff(
        &rendered.frame,
        output,
        FrameOrigin::Derived {
            kind: if synthetic {
                "synthetic-repaired-rgb16"
            } else {
                "repaired-rgb16"
            },
            description: &description,
            dpi,
            shading: shading.as_ref(),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ShadingCalibration, is_mounted_slide_tiff, open_rgb16_tiff,
        repair::{Brush, sidecar_path},
    };
    use tiff::encoder::{TiffEncoder, colortype};

    fn synthetic(path: &Path, second_page: bool) {
        let mut writer = TiffEncoder::new(File::create(path).unwrap()).unwrap();
        let mut primary = writer.new_image::<colortype::RGB16>(7, 7).unwrap();
        let mut rgb = [12345, 65432, 257].repeat(49);
        rgb[72..75].fill(0);
        let shading = ShadingCalibration::from_means([3., 5., 8.], vec![[2., 2., 1.]; 7]).unwrap();
        let tags = primary.encoder();
        tags.write_tag(
            Tag::ImageDescription,
            "Synthetic fixture from private-name.tiff",
        )
        .unwrap();
        tags.write_tag(
            crate::SHADING_TAG,
            crate::encode_shading_tag(&shading).as_slice(),
        )
        .unwrap();
        crate::write_geometry(tags, 2, 1250).unwrap();
        primary.write_data(&rgb).unwrap();
        if second_page {
            let mut ir = [42_123; 49];
            ir[24] = 50;
            writer.write_image::<colortype::Gray16>(7, 7, &ir).unwrap();
        }
    }

    fn description(path: &Path) -> String {
        decoder(path)
            .unwrap()
            .get_tag_ascii_string(Tag::ImageDescription)
            .unwrap()
    }

    #[test]
    fn checked_export_uses_only_the_displayed_saved_revision_and_samples() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("two-tabs.tiff");
        let output = dir.path().join("checked.tiff");
        synthetic(&original, false);
        let frame = open_rgb16_tiff(&original).unwrap();
        let mut first = Recipe::default();
        first.stroke(Brush::Heal, 1, vec![[3, 3]]).unwrap();
        first.save(&original, &frame).unwrap();
        let mut second = Recipe::load(&original, &frame).unwrap();
        second.stroke(Brush::Heal, 2, vec![[3, 3]]).unwrap();
        assert!(export_checked(&original, &output, &second).is_err());
        second.save(&original, &frame).unwrap();
        assert!(export_checked(&original, &output, &first).is_err());
        assert!(!output.exists());

        let before = fs::read(&original).unwrap();
        let mut replacement = [42; 147];
        replacement[72..75].fill(0);
        TiffEncoder::new(File::create(&original).unwrap())
            .unwrap()
            .write_image::<colortype::RGB16>(7, 7, &replacement)
            .unwrap();
        assert!(export_checked(&original, &output, &second).is_err());
        assert!(!output.exists());
        fs::write(&original, before).unwrap();
        export_checked(&original, &output, &second).unwrap();
        assert_eq!(
            open_rgb16_tiff(&output).unwrap(),
            second.render(&frame).unwrap().frame
        );

        let rejected = dir.path().join("empty.tiff");
        second.clear();
        second.save(&original, &frame).unwrap();
        assert!(export_checked(&original, &rejected, &second).is_err());
        fs::remove_file(sidecar_path(&original)).unwrap();
        assert!(export_checked(&original, &rejected, &first).is_err());
        assert!(!rejected.exists());
    }

    #[test]
    fn mounted_slide_survives_date_rename_pairing_and_repair() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("synthetic-slide.tiff");
        let renamed = dir.path().join("synthetic-renamed.tiff");
        let infrared = dir.path().join("synthetic-ir.tiff");
        let paired = dir.path().join("synthetic-pair.tiff");
        let repaired = dir.path().join("synthetic-repair.tiff");
        let mut pixels = [12345, 65432, 257].repeat(49);
        pixels[72..75].fill(0);
        let frame = crate::RawFrame::new(7, 7, pixels).unwrap();
        let report = write_verified_tiff(
            &frame,
            &original,
            FrameOrigin::NativeRps {
                dpi: 1250,
                mounted_slide: true,
                recipe: None,
                shading: None,
                focus: None,
            },
        )
        .unwrap();
        assert_eq!(report.source, "reflecta-rps10m-usb");
        assert_eq!(report.provenance, Some(RPS_DESCRIPTION));
        assert_eq!(
            description(&original),
            format!("{GENERATED_BY}\n{RPS_DESCRIPTION}\nSilverCraft carrier: mounted-slide")
        );
        assert!(is_mounted_slide_tiff(&original));
        let date = crate::metadata::AnalogDate::parse("1988-09", "").unwrap();
        crate::metadata::edit_archive_frame(&original, &renamed, Some(date)).unwrap();
        assert!(is_mounted_slide_tiff(&renamed));
        assert_eq!(open_rgb16_tiff(&renamed).unwrap(), frame);
        let mut ir = [42_123; 49];
        ir[24] = 50;
        TiffEncoder::new(File::create(&infrared).unwrap())
            .unwrap()
            .write_image::<colortype::Gray16>(7, 7, &ir)
            .unwrap();
        pair_infrared(&renamed, &infrared, &paired).unwrap();
        export_auto(&paired, &repaired, 50).unwrap();
        for derived in [&paired, &repaired] {
            assert!(is_mounted_slide_tiff(derived));
            assert!(
                description(derived)
                    .contains("RGB source: SilverCraft reflecta RPS 10M USB capture")
            );
        }
    }

    #[test]
    fn pairing_a_repaired_copy_preserves_derivative_and_synthetic_labels() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("original.tiff");
        let repaired = dir.path().join("repaired.tiff");
        let ir = dir.path().join("infrared.tiff");
        let paired = dir.path().join("paired.tiff");
        synthetic(&original, false);
        let frame = open_rgb16_tiff(&original).unwrap();
        let mut recipe = Recipe::default();
        recipe.stroke(Brush::Heal, 1, vec![[3, 3]]).unwrap();
        recipe.save(&original, &frame).unwrap();
        export_checked(&original, &repaired, &recipe).unwrap();
        // A carrier marker only on the separate infrared input cannot label the RGB source.
        let mut writer = TiffEncoder::new(File::create(&ir).unwrap()).unwrap();
        let mut gray = writer.new_image::<colortype::Gray16>(7, 7).unwrap();
        let text = format!(
            "{GENERATED_BY}\nSynthetic fixture.\n{}",
            crate::MOUNTED_SLIDE
        );
        gray.encoder()
            .write_tag(Tag::ImageDescription, text.as_str())
            .unwrap();
        gray.write_data(&[42; 49]).unwrap();
        drop(writer);
        let report = pair_infrared(&repaired, &ir, &paired).unwrap();
        assert_eq!(report.source, "synthetic-paired-rgbi16");
        assert!(!is_mounted_slide_tiff(&paired));
        let text = description(&paired);
        assert!(text.contains("RGB source: SilverCraft repaired RGB16 derivative"));
        assert!(text.contains("Synthetic"));
        assert_eq!(provenance(&text), (REPAIRED, true));
    }

    #[test]
    fn checked_pairing_rejects_a_same_size_replacement_before_writing() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("rgb.tiff");
        let infrared = dir.path().join("ir.tiff");
        let output = dir.path().join("paired.tiff");
        synthetic(&original, false);
        let displayed = open_rgb16_tiff(&original).unwrap();
        let mut replacement = displayed.samples().to_vec();
        replacement[0] ^= 1;
        TiffEncoder::new(File::create(&original).unwrap())
            .unwrap()
            .write_image::<colortype::RGB16>(7, 7, &replacement)
            .unwrap();
        TiffEncoder::new(File::create(&infrared).unwrap())
            .unwrap()
            .write_image::<colortype::Gray16>(7, 7, &[42; 49])
            .unwrap();

        assert!(pair_infrared_checked(&original, &infrared, &output, &displayed).is_err());
        assert!(!output.exists());
        let reopened = open_rgb16_tiff(&original).unwrap();
        pair_infrared_checked(&original, &infrared, &output, &reopened).unwrap();
        let paired = open_rgb16_tiff(&output).unwrap();
        assert_eq!(paired.samples(), replacement);
        assert_eq!(paired.infrared_samples().unwrap(), &[42; 49]);
    }

    #[test]
    fn explicit_second_page_pairing_preserves_precision_and_auto_ignores_saved_edits() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("two-page.tiff");
        let paired = dir.path().join("paired.tiff");
        let repaired = dir.path().join("auto.tiff");
        synthetic(&original, true);
        let before = fs::read(&original).unwrap();
        let (rgb, shading) = open_rgb16_tiff_with_shading(&original).unwrap();
        assert!(rgb.infrared_samples().is_none());
        assert!(export_auto(&original, &repaired, 50).is_err());
        let report = pair_infrared(&original, &original, &paired).unwrap();
        assert_eq!(report.verified_ir_samples, Some(49));
        assert_eq!(report.physical_size.unwrap().resolution_ppi, 1250);
        let (frame, copied_shading) = open_rgb16_tiff_with_shading(&paired).unwrap();
        assert_eq!(frame.samples(), rgb.samples());
        assert_eq!(frame.infrared_samples().unwrap()[24], 50);
        assert_eq!(frame.infrared_samples().unwrap()[0], 42_123);
        assert!(shading.is_some());
        assert_eq!(shading, copied_shading);
        assert!(!description(&paired).contains("private-name"));
        let archive = fs::read(&paired).unwrap();
        let mut recipe = Recipe::default();
        recipe.stroke(Brush::Erase, 1, vec![[3, 3]]).unwrap();
        recipe.save(&paired, &frame).unwrap();
        let edits = fs::read(sidecar_path(&paired)).unwrap();
        assert!(export_repaired(&paired, &repaired).is_err());
        let auto = export_auto(&paired, &repaired, 50).unwrap();
        assert_eq!(auto.source, "synthetic-repaired-rgb16");
        assert_eq!(auto.physical_size.unwrap().resolution_ppi, 1250);
        assert_eq!(auto.verified_rgb_samples, 147);
        assert_eq!(auto.verified_ir_samples, None);
        let (clean, new_shading) = open_rgb16_tiff_with_shading(&repaired).unwrap();
        assert_eq!(shading, new_shading);
        assert_eq!(clean.samples(), [12345, 65432, 257].repeat(49));
        assert!(clean.infrared_samples().is_none());
        assert!(description(&repaired).contains("Derived RGB16"));
        assert!(description(&repaired).contains("Synthetic"));
        assert_eq!(fs::read(sidecar_path(&paired)).unwrap(), edits);
        assert_eq!(fs::read(&original).unwrap(), before);
        assert_eq!(fs::read(&paired).unwrap(), archive);
    }

    #[test]
    fn separate_gray8_is_reversible_and_manual_repair_works_without_ir() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("rgb.tiff");
        let infrared = dir.path().join("ir.tiff");
        let output = dir.path().join("paired.tiff");
        let repaired = dir.path().join("manual.tiff");
        synthetic(&original, false);
        let mut ir = [255; 49];
        ir[0] = 97;
        ir[24] = 0;
        TiffEncoder::new(File::create(&infrared).unwrap())
            .unwrap()
            .write_image::<colortype::Gray8>(7, 7, &ir)
            .unwrap();
        pair_infrared(&original, &infrared, &output).unwrap();
        let paired = open_rgb16_tiff(&output).unwrap();
        assert_eq!(
            paired.infrared_samples().unwrap(),
            ir.map(|v| u16::from(v) * 257)
        );
        assert!(description(&output).contains("257"));
        assert!(export_repaired(&original, &repaired).is_err());
        let frame = open_rgb16_tiff(&original).unwrap();
        let mut recipe = Recipe::default();
        recipe.stroke(Brush::Heal, 1, vec![[3, 3]]).unwrap();
        recipe.save(&original, &frame).unwrap();
        export_repaired(&original, &repaired).unwrap();
        assert_eq!(
            recipe.render(&frame).unwrap().frame,
            open_rgb16_tiff(&repaired).unwrap()
        );
        assert!(description(&repaired).contains("Manual brush only"));
        assert!(export_repaired(&original, &original).is_err());
        assert_eq!(open_rgb16_tiff(&original).unwrap(), frame);
        assert!(pair_infrared(&original, &infrared, &output).is_err());
        assert_eq!(open_rgb16_tiff(&output).unwrap(), paired);
    }

    #[test]
    fn rejects_wrong_geometry_polarity_orientation_and_extra_pages() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("rgb.tiff");
        let infrared = dir.path().join("invalid.tiff");
        let output = dir.path().join("must-not-exist.tiff");
        synthetic(&original, false);
        for (height, polarity, orientation, extra) in [
            (6, 1_u16, 1_u16, false),
            (7, 0, 1, false),
            (7, 1, 4, false),
            (7, 1, 1, true),
        ] {
            let mut writer = TiffEncoder::new(File::create(&infrared).unwrap()).unwrap();
            let mut gray = writer.new_image::<colortype::Gray16>(7, height).unwrap();
            gray.encoder()
                .write_tag(Tag::PhotometricInterpretation, polarity)
                .unwrap();
            gray.encoder()
                .write_tag(Tag::Orientation, orientation)
                .unwrap();
            gray.write_data(&vec![500; height as usize * 7]).unwrap();
            if extra {
                writer.write_image::<colortype::Gray16>(1, 1, &[1]).unwrap();
            }
            drop(writer);
            assert!(pair_infrared(&original, &infrared, &output).is_err());
            assert!(!output.exists());
        }
    }
}
