//! Export operator-confirmed rectangles from one archived Epson holder scan.
//! The rectangles describe output crops only. They never configure a scanner.
pub mod negatives;
pub mod slides;
pub mod templates;
use crate::{
    Carrier, EPSON_DESCRIPTION, ExportReport, FrameOrigin, GENERATED_BY, PixelArea, SHADING_TAG,
    ScanArea, SourceCrop, crop_frame, image_description, naming, packed_plane_size, pixel_area,
    prepare_output,
    recipes::{self, DeviceSettings, Recipe},
    top_left_contiguous, verify_geometry, write_staged_tiff,
};
use scanner_interface::RawFrame;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};
use tiff::{
    ColorType,
    decoder::{Decoder, DecodingResult, Limits},
};

const SYNTHETIC: &str = "Synthetic Epson holder fixture. No scanner was used.";
const SLOT_TAG: &str = "SilverCraft holder slot in micrometers: ";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Slot {
    /// One-based position in the holder, independent of the filename sequence.
    pub number: u32,
    /// Include the desired border. Coordinates start at the acquired raster's top left.
    pub area: ScanArea,
}

#[derive(Debug, Serialize)]
pub struct Saved {
    pub slot: u32,
    /// Actual filename number after skipping existing TIFFs and repair files.
    pub number: u32,
    pub path: PathBuf,
    pub report: ExportReport,
}

#[derive(Debug, Default, Serialize)]
pub struct Outcome {
    pub saved: Vec<Saved>,
    /// Some if a later slot failed after one or more files were published.
    pub stop: Option<String>,
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

fn unsupported() -> io::Error {
    invalid(
        "Choose an uncropped SilverCraft Epson dry-holder RGB16 archive with a verified capture request.",
    )
}

struct Source {
    frame: RawFrame,
    request: Recipe,
    history: String,
    synthetic: bool,
}

fn check_slots(request: &Recipe, slots: &[Slot]) -> io::Result<Vec<PixelArea>> {
    let mut numbers = HashSet::new();
    let mut areas = Vec::with_capacity(slots.len());
    for slot in slots {
        if slot.number == 0 || !numbers.insert(slot.number) {
            return Err(invalid(format!(
                "Each holder slot needs a unique positive number. Check slot {}.",
                slot.number
            )));
        }
        areas.push(
            pixel_area(
                slot.area,
                request.resolution_ppi,
                request.width,
                request.height,
            )
            .map_err(|error| invalid(format!("Holder slot {}. {error}", slot.number)))?,
        );
    }
    Ok(areas)
}

impl Source {
    fn read(
        path: &Path,
        slots: &[Slot],
        expected: Option<&[u8; 32]>,
    ) -> io::Result<(Self, Vec<PixelArea>)> {
        let metadata = fs::symlink_metadata(path)?;
        if !metadata.is_file() {
            return Err(unsupported());
        }
        // Inspect and decode the same open image. A derived TIFF may carry a
        // copy of the original request, so the request alone is insufficient.
        let mut file = File::open(path)?;
        // Check the opened file before consuming any bytes, even if a link
        // replaced the name between directory inspection and open.
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let actual = file.metadata()?;
            if (metadata.dev(), metadata.ino()) != (actual.dev(), actual.ino()) {
                return Err(invalid(
                    "The holder archive changed. Open the overview again.",
                ));
            }
        }
        if let Some(expected) = expected {
            use sha2::{Digest, Sha256};
            use std::io::{Read, Seek};
            let mut hash = Sha256::new();
            let mut chunk = [0; 16384];
            loop {
                let n = file.read(&mut chunk)?;
                if n == 0 {
                    break;
                }
                hash.update(&chunk[..n]);
            }
            if &<[u8; 32]>::from(hash.finalize()) != expected {
                return Err(invalid(
                    "The holder archive changed. Open the overview again before exporting.",
                ));
            }
            file.rewind()?;
        }
        let mut reader = Decoder::new(file).map_err(io::Error::other)?;
        let text = image_description(&mut reader).ok_or_else(unsupported)?;
        let request = recipes::parse_request(&text).ok_or_else(unsupported)?;
        let history = text
            .strip_prefix(GENERATED_BY)
            .and_then(|s| s.strip_prefix('\n'))
            .ok_or_else(unsupported)?;
        let mut lines = history.lines();
        let synthetic = match lines.next() {
            Some(EPSON_DESCRIPTION) => false,
            Some(SYNTHETIC) => true,
            _ => return Err(unsupported()),
        };
        // The archive editor can append an approximate analog date. Never
        // inherit an unrecognized crop, repair, carrier or auxiliary image.
        if !lines
            .next()
            .is_some_and(|s| s.starts_with("SilverCraft capture request: "))
        {
            return Err(unsupported());
        }
        if let Some(line) = lines.next() {
            let date = line
                .strip_prefix("Analog capture date (approximate): ")
                .ok_or_else(unsupported)?;
            let (day, time) = date.split_once(' ').unwrap_or((date, ""));
            if crate::metadata::AnalogDate::parse(day, time)?.label() != date
                || lines.next().is_some()
            {
                return Err(unsupported());
            }
        }

        let profile = match request.device {
            Some(DeviceSettings::Epson(settings))
                if settings == Carrier::EpsonHolder.epson_settings(request.resolution_ppi)? =>
            {
                settings.profile()?
            }
            Some(DeviceSettings::EpsonOverview(profile))
                if profile.resolution_ppi == request.resolution_ppi
                    && epson_v850::controls::holder_overview_profiles().contains(&profile) =>
            {
                profile
            }
            _ => return Err(unsupported()),
        };
        let size = (profile.geometry.width, profile.geometry.height);
        if request.carrier != Carrier::EpsonHolder
            || request.firmware != "1.11"
            || request.strip_focus.is_some()
            || request.crop_um.is_some()
            || (request.width, request.height) != size
            || reader.dimensions().map_err(io::Error::other)? != size
            || reader.colortype().map_err(io::Error::other)? != ColorType::RGB(16)
            || !top_left_contiguous(&mut reader)?
            || reader.more_images()
            || reader.image_ifd().find_entry(SHADING_TAG).is_some()
        {
            return Err(unsupported());
        }
        verify_geometry(&mut reader, 2, request.resolution_ppi).map_err(|_| unsupported())?;
        // Check the entire selection before allocating the full RGB16 raster.
        let areas = check_slots(&request, slots)?;
        let bytes = packed_plane_size(size.0, size.1, 3).ok_or_else(unsupported)?;
        let mut limits = Limits::default();
        limits.decoding_buffer_size = limits.decoding_buffer_size.max(bytes as usize);
        let DecodingResult::U16(samples) = reader
            .with_limits(limits)
            .read_image()
            .map_err(io::Error::other)?
        else {
            return Err(unsupported());
        };
        let source = Self {
            frame: RawFrame::new(size.0, size.1, samples)?,
            request,
            history: history.to_owned(),
            synthetic,
        };
        Ok((source, areas))
    }

    fn save(
        &self,
        folder: &Path,
        prefix: &str,
        next: u32,
        slot: Slot,
        area: PixelArea,
    ) -> io::Result<Saved> {
        let (reserved, number) = naming::CapturePath::reserve(folder, prefix, next)?;
        let output = prepare_output(&reserved.0)?;
        let crop = crop_frame(&self.frame, &area)?;
        let (kind, provenance) = if self.synthetic {
            (
                "synthetic-epson-holder-crop",
                "Synthetic Epson holder crop. No scanner was used.",
            )
        } else {
            (
                "epson-holder-crop",
                "Derived from a SilverCraft Epson V850 dry-holder TIFF.",
            )
        };
        // Keep the original acquisition request intact, independently of
        // the requested slot, actual filename number and rounded pixel crop.
        let description = format!(
            "{provenance} Original RGB16 samples preserved. File number {number}.\n{SLOT_TAG}{}\nSource: {}",
            serde_json::to_string(&slot).map_err(io::Error::other)?,
            self.history,
        );
        let mut report = write_staged_tiff(
            &crop,
            &reserved.0,
            FrameOrigin::Derived {
                kind,
                description: &description,
                dpi: Some(self.request.resolution_ppi),
                shading: None,
            },
            Some(SourceCrop::new(area, &self.frame)),
            output,
        )?;
        report.provenance = Some(provenance);
        report.recipe = Some(self.request.clone());
        Ok(Saved {
            slot: slot.number,
            number,
            path: reserved.0.clone(),
            report,
        })
    }
}

/// Inspect the measured twelve-slide layout in a full-field dry-holder archive.
pub fn inspect_slides(source: &Path) -> io::Result<Vec<slides::Position>> {
    let (source, _) = Source::read(source, &[], None)?;
    if !matches!(
        source.request.device,
        Some(DeviceSettings::EpsonOverview(_))
    ) {
        return Err(invalid("Select the original full holder overview."));
    }
    slides::detect(&source.frame, source.request.resolution_ppi)
}

pub fn inspect_negatives(source: &Path) -> io::Result<Vec<slides::Position>> {
    let (source, _) = Source::read(source, &[], None)?;
    if !matches!(
        source.request.device,
        Some(DeviceSettings::EpsonOverview(_))
    ) {
        return Err(invalid("Select the original full holder overview."));
    }
    negatives::detect(&source.frame, source.request.resolution_ppi)
}

/// An omitted list requests only the confidently occupied slots. Explicit
/// numbers are operator choices in filename order, including review slots.
pub fn export_slides(
    source: &Path,
    folder: &Path,
    prefix: &str,
    first_number: u32,
    selection: Option<&[u32]>,
) -> io::Result<Outcome> {
    export_layout(
        source,
        folder,
        prefix,
        first_number,
        templates::Layout::Slides,
        selection,
    )
}

pub fn export_layout(
    source: &Path,
    folder: &Path,
    prefix: &str,
    first_number: u32,
    layout: templates::Layout,
    selection: Option<&[u32]>,
) -> io::Result<Outcome> {
    let (source, _) = Source::read(source, &[], None)?;
    if !matches!(
        source.request.device,
        Some(DeviceSettings::EpsonOverview(_))
    ) {
        return Err(invalid("Select the original full holder overview."));
    }
    let positions = match layout {
        templates::Layout::Slides => slides::detect(&source.frame, source.request.resolution_ppi)?,
        templates::Layout::Negatives => {
            negatives::detect(&source.frame, source.request.resolution_ppi)?
        }
        other => templates::positions(other, source.request.resolution_ppi)?,
    };
    let slots = match selection {
        Some(numbers) => numbers
            .iter()
            .map(|number| {
                positions
                    .iter()
                    .find(|p| p.slot.number == *number)
                    .map(|p| p.slot)
                    .ok_or_else(|| invalid("Choose a position from the inspected holder."))
            })
            .collect::<io::Result<Vec<_>>>()?,
        None => {
            if positions
                .iter()
                .any(|p| p.occupancy == slides::Occupancy::Review)
            {
                return Err(invalid(
                    "Review uncertain positions and supply an explicit selection.",
                ));
            }
            positions
                .into_iter()
                .filter(|p| p.occupancy == slides::Occupancy::Occupied)
                .map(|p| p.slot)
                .collect()
        }
    };
    if slots.is_empty() || !fs::metadata(folder)?.is_dir() {
        return Err(invalid("Choose an existing folder and at least one frame."));
    }
    naming::filename(prefix, first_number)?;
    let areas = check_slots(&source.request, &slots)?;
    publish(&source, folder, prefix, first_number, &slots, areas)
}

/// Validate the entire selection, then export one lossless crop at a time in
/// the supplied order. An error before the first publication returns Err.
/// Check `stop` for a partial run. Previously verified files are kept.
pub fn export_slots(
    source: &Path,
    folder: &Path,
    prefix: &str,
    first_number: u32,
    slots: &[Slot],
) -> io::Result<Outcome> {
    export(source, folder, prefix, first_number, slots, None)
}

/// Confirm the SHA-256 digest of the overview the operator actually inspected.
pub fn export_slots_checked(
    source: &Path,
    folder: &Path,
    prefix: &str,
    first_number: u32,
    slots: &[Slot],
    expected: &[u8; 32],
) -> io::Result<Outcome> {
    export(source, folder, prefix, first_number, slots, Some(expected))
}

fn export(
    source: &Path,
    folder: &Path,
    prefix: &str,
    first_number: u32,
    slots: &[Slot],
    expected: Option<&[u8; 32]>,
) -> io::Result<Outcome> {
    if slots.is_empty() {
        return Err(invalid("Select at least one holder slot."));
    }
    naming::filename(prefix, first_number)?;
    if !fs::metadata(folder)?.is_dir() {
        return Err(invalid("Choose an existing output folder."));
    }
    let (source, areas) = Source::read(source, slots, expected)?;
    publish(&source, folder, prefix, first_number, slots, areas)
}

fn publish(
    source: &Source,
    folder: &Path,
    prefix: &str,
    first_number: u32,
    slots: &[Slot],
    areas: Vec<PixelArea>,
) -> io::Result<Outcome> {
    let mut outcome = Outcome::default();
    let mut next = Some(first_number);
    for (&slot, area) in slots.iter().zip(areas) {
        let saved = next
            .ok_or_else(|| invalid("No sequence number remains."))
            .and_then(|n| source.save(folder, prefix, n, slot, area));
        match saved {
            Ok(saved) => {
                next = saved.number.checked_add(1);
                outcome.saved.push(saved);
            }
            Err(error) => {
                let message = format!("Could not export holder slot {}. {error}", slot.number);
                if outcome.saved.is_empty() {
                    return Err(io::Error::new(error.kind(), message));
                }
                outcome.stop = Some(message);
                break;
            }
        }
    }
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{is_synthetic_tiff, metadata, open_rgb16_tiff, repair::sidecar_path};
    use tiff::{
        encoder::{TiffEncoder, colortype},
        tags::Tag,
    };

    fn request() -> Recipe {
        let settings = Carrier::EpsonHolder.epson_settings(150).unwrap();
        let geometry = settings.profile().unwrap().geometry;
        Recipe {
            driver_version: "0.2.1".into(),
            firmware: "1.11".into(),
            carrier: Carrier::EpsonHolder,
            resolution_ppi: settings.resolution_ppi,
            width: geometry.width,
            height: geometry.height,
            strip_focus: None,
            crop_um: None,
            device: Some(DeviceSettings::Epson(settings)),
        }
    }

    fn slot(number: u32) -> Slot {
        Slot {
            number,
            area: ScanArea {
                x_um: 1_000,
                y_um: 2_000,
                width_um: 3_000,
                height_um: 5_000,
            },
        }
    }

    // Keep x and y distinguishable in the low bits and exercise the high bit.
    fn pixel(x: u32, y: u32) -> [u16; 3] {
        [x as u16, y as u16, u16::MAX - (x + y) as u16]
    }

    fn fixture(path: &Path) {
        let recipe = request();
        let samples = (0..recipe.height)
            .flat_map(|y| (0..recipe.width).flat_map(move |x| pixel(x, y)))
            .collect();
        let mut description = SYNTHETIC.to_owned();
        recipes::append_request(&mut description, &recipe).unwrap();
        crate::write_verified_tiff(
            &RawFrame::new(recipe.width, recipe.height, samples).unwrap(),
            path,
            FrameOrigin::Derived {
                kind: "synthetic-holder",
                description: &description,
                dpi: Some(recipe.resolution_ppi),
                shading: None,
            },
        )
        .unwrap();
    }

    #[test]
    fn exact_samples_and_slot_history_follow_selected_order_and_skip_occupied_names() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        let source = folder.join("Roll - 010.tiff");
        fixture(&source);
        let date = metadata::AnalogDate::parse("1985-09", "").unwrap();
        metadata::edit_archive_frame(&source, &source, Some(date)).unwrap();
        let original = fs::read(&source).unwrap();
        let occupied = folder.join("Roll - 011.tiff");
        fs::write(&occupied, b"existing").unwrap();
        let orphan = sidecar_path(&folder.join("Roll - 012.tiff"));
        fs::write(&orphan, b"existing edits").unwrap();
        let mut slots = [slot(7), slot(2)];
        slots[1].area.x_um += 25_400;
        let result = export_slots(&source, folder, "Roll", 10, &slots).unwrap();
        assert!(result.stop.is_none());
        assert_eq!(result.saved.len(), 2);
        for (i, saved) in result.saved.iter().enumerate() {
            assert_eq!(saved.slot, slots[i].number);
            assert_eq!(saved.number, 13 + i as u32);
            assert_eq!(
                saved.path,
                folder.join(format!("Roll - {:03}.tiff", saved.number))
            );
            assert_eq!(saved.report.verified_rgb_samples, 19 * 31 * 3);
            assert_eq!(saved.report.physical_size.unwrap().resolution_ppi, 150);
            assert!(is_synthetic_tiff(&saved.path));
            let crop = open_rgb16_tiff(&saved.path).unwrap();
            // Exact outward rounding at 150 ppi gives [5,24) × [11,42).
            let x = 5 + i as u32 * 150;
            let expected: Vec<_> = (11..42)
                .flat_map(|y| (x..x + 19).flat_map(move |x| pixel(x, y)))
                .collect();
            assert_eq!((crop.width(), crop.height()), (19, 31));
            assert_eq!(crop.samples(), expected.as_slice());
            assert_eq!(
                metadata::analog_date(&saved.path).as_deref(),
                Some("1985-09")
            );
            let mut reader = Decoder::new(File::open(&saved.path).unwrap()).unwrap();
            let text = image_description(&mut reader).unwrap();
            let encoded = text.lines().find_map(|s| s.strip_prefix(SLOT_TAG)).unwrap();
            assert_eq!(serde_json::from_str::<Slot>(encoded).unwrap(), slots[i]);
            assert!(text.contains(&format!(
                "Source crop in pixels at X {x}, Y 11, width 19, height 31."
            )));
            assert!(text.contains(&format!("File number {}.", saved.number)));
            assert!(!text.contains("Roll"));
            assert_eq!(
                serde_json::to_value(recipes::parse_request(&text).unwrap()).unwrap(),
                serde_json::to_value(request()).unwrap()
            );
            assert!(export_slots(&saved.path, folder, "Nested", 1, &slots).is_err());
        }
        assert_eq!(fs::read(source).unwrap(), original);
        assert_eq!(fs::read(occupied).unwrap(), b"existing");
        assert_eq!(fs::read(orphan).unwrap(), b"existing edits");
    }

    #[test]
    fn invalid_selection_never_publishes_the_first_slot() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        let source = folder.join("synthetic.tiff");
        fixture(&source);
        assert!(export_slots(&source, folder, "Frame", 1, &[]).is_err());
        assert!(export_slots(&source, folder, "../outside", 1, &[slot(1)]).is_err());
        let mut outside = slot(2);
        outside.area.x_um = u32::MAX;
        let mut empty = slot(2);
        empty.area.height_um = 0;
        for invalid in [slot(0), slot(1), outside, empty] {
            let result = export_slots(&source, folder, "Frame", 1, &[slot(1), invalid]);
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidInput);
        }
        assert_eq!(folder.read_dir().unwrap().count(), 1);
    }

    #[test]
    fn a_border_that_extends_past_the_last_pixel_is_rejected_without_clamping() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        let source = folder.join("synthetic.tiff");
        fixture(&source);
        // 416 × 508 pixels at 150 ppi end at 70,442.67 × 86,021.33 µm.
        let mut last = Slot {
            number: 1,
            area: ScanArea {
                x_um: 70_441,
                y_um: 86_020,
                width_um: 1,
                height_um: 1,
            },
        };
        let result = export_slots(&source, folder, "Edge", 1, &[last]).unwrap();
        let crop = open_rgb16_tiff(&result.saved[0].path).unwrap();
        assert_eq!((crop.width(), crop.height()), (1, 1));
        assert_eq!(crop.samples(), pixel(415, 507));
        last.area.width_um += 1;
        assert!(export_slots(&source, folder, "Edge", 2, &[last]).is_err());
        assert_eq!(folder.read_dir().unwrap().count(), 2);
    }

    #[test]
    fn sequence_exhaustion_preserves_verified_files_and_reports_the_failed_slot() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        let source = folder.join("synthetic.tiff");
        fixture(&source);
        let occupied = folder.join(naming::filename("Film", u32::MAX).unwrap());
        fs::write(&occupied, b"occupied").unwrap();
        let result =
            export_slots(&source, folder, "Film", u32::MAX - 1, &[slot(3), slot(4)]).unwrap();
        assert_eq!(result.saved.len(), 1);
        assert_eq!(result.saved[0].number, u32::MAX - 1);
        assert!(is_synthetic_tiff(&result.saved[0].path));
        assert!(result.stop.unwrap().contains("holder slot 4"));
        assert!(export_slots(&source, folder, "Film", u32::MAX, &[slot(4)]).is_err());
        assert_eq!(fs::read(occupied).unwrap(), b"occupied");
        assert_eq!(folder.read_dir().unwrap().count(), 3);
    }

    #[test]
    fn unrelated_cropped_or_conflicting_sources_are_rejected_without_writing() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        let source = folder.join("synthetic.tiff");
        let export = || export_slots(&source, folder, "Frame", 1, &[slot(1)]);
        crate::export_replay(&source).unwrap();
        assert!(export().is_err());
        for conflict in [
            "carrier", "firmware", "focus", "profile", "dpi", "crop", "size", "shading", "ir",
            "derived",
        ] {
            let mut recipe = request();
            let mut dpi = recipe.resolution_ppi;
            match conflict {
                "carrier" => recipe.carrier = Carrier::EpsonReflective,
                "firmware" => recipe.firmware = "1.00".into(),
                "focus" => recipe.strip_focus = Some(1),
                "profile" => recipe.device = None,
                "dpi" => dpi = 300,
                "crop" => recipe.crop_um = Some(slot(1).area),
                "size" => recipe.width -= 1,
                _ => {}
            }
            let mut text = format!("{GENERATED_BY}\n{SYNTHETIC}");
            recipes::append_request(&mut text, &recipe).unwrap();
            if conflict == "derived" {
                text.push_str("\nSource crop in pixels at X 0, Y 0.");
            }
            {
                let mut writer = TiffEncoder::new(File::create(&source).unwrap()).unwrap();
                let mut image = writer.new_image::<colortype::RGB16>(416, 508).unwrap();
                let tags = image.encoder();
                tags.write_tag(Tag::ImageDescription, text.as_str())
                    .unwrap();
                crate::write_geometry(tags, 2, dpi).unwrap();
                if conflict == "shading" {
                    tags.write_tag(SHADING_TAG, &[0u8; 3][..]).unwrap();
                }
                image.write_data(&vec![0u16; 416 * 508 * 3]).unwrap();
                if conflict == "ir" {
                    writer
                        .write_image::<colortype::Gray16>(416, 508, &vec![0u16; 416 * 508])
                        .unwrap();
                }
            }
            assert!(export().is_err(), "{conflict}");
        }
        assert_eq!(folder.read_dir().unwrap().count(), 1);
    }
}
