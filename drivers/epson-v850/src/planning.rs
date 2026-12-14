use std::fmt;

const MICROMETERS_PER_INCH: u64 = 25_400;
const BED_WIDTH_UM: u32 = 215_900;
const BED_HEIGHT_UM: u32 = 297_180;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScanSource {
    Reflective,
    Transparency {
        mount: FilmMount,
        polarity: FilmPolarity,
    },
}

/// How the operator places the film. The holder does not snap the requested crop.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FilmMount {
    Holder35MmStrip,
    Holder35MmSlide,
    Holder120,
    Holder4x5,
    FilmAreaGuide,
    FluidMount,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FilmPolarity {
    Positive,
    Negative,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScanChannels {
    Rgb16,
    RgbIr16,
}

/// Crop in micrometers on an upper-left-origin bed view, X right and Y down.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BedRect {
    pub x_um: u32,
    pub y_um: u32,
    pub width_um: u32,
    pub height_um: u32,
}

/// Crop on the requested output grid, covering the whole physical rectangle.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct PixelRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScanRequest {
    pub source: ScanSource,
    pub crop: BedRect,
    pub resolution_ppi: u32,
    pub channels: ScanChannels,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlanError {
    EmptyCrop,
    CropOutsideBed,
    CropExceedsSourceAperture,
    ResolutionOutOfRange,
    InfraredSourceUnverified,
}

impl fmt::Display for PlanError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::EmptyCrop => "The crop must have a positive width and height.",
            Self::CropOutsideBed => "The crop lies outside the Epson scan bed.",
            Self::CropExceedsSourceAperture => {
                "The crop is larger than the selected source's optical aperture."
            }
            Self::ResolutionOutOfRange => {
                "The requested resolution must be between 25 and 12,800 ppi."
            }
            Self::InfraredSourceUnverified => {
                "Raw infrared acquisition is unverified for the selected source."
            }
        })
    }
}

impl std::error::Error for PlanError {}

/// Evidence still needed before the requested native scan can be attempted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CaptureAvailability {
    NativeTransportUnverified,
    NativeTransportAndInfraredUnverified,
}

impl fmt::Display for CaptureAvailability {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::NativeTransportUnverified => "Epson V850 native capture is not verified for this draft.",
            Self::NativeTransportAndInfraredUnverified => {
                "Native capture for this plan and registered infrared acquisition remain unverified."
            }
        })
    }
}

/// An offline plan. Source limits cover size only. Aperture placement and the
/// mapping to hardware coordinates require an observed source-specific origin.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScanPlan {
    request: ScanRequest,
    pixel_crop: PixelRect,
}

impl ScanPlan {
    pub fn new(request: ScanRequest) -> Result<Self, PlanError> {
        if !(25..=12_800).contains(&request.resolution_ppi) {
            return Err(PlanError::ResolutionOutOfRange);
        }
        let crop = request.crop;
        if crop.width_um == 0 || crop.height_um == 0 {
            return Err(PlanError::EmptyCrop);
        }
        let right = crop
            .x_um
            .checked_add(crop.width_um)
            .filter(|&edge| edge <= BED_WIDTH_UM)
            .ok_or(PlanError::CropOutsideBed)?;
        let bottom = crop
            .y_um
            .checked_add(crop.height_um)
            .filter(|&edge| edge <= BED_HEIGHT_UM)
            .ok_or(PlanError::CropOutsideBed)?;

        let (width, height) = match request.source {
            ScanSource::Reflective => (BED_WIDTH_UM, BED_HEIGHT_UM),
            ScanSource::Transparency {
                mount: FilmMount::FilmAreaGuide,
                ..
            } => (203_200, 254_000),
            ScanSource::Transparency { .. } => (149_860, 247_396),
        };
        if crop.width_um > width || crop.height_um > height {
            return Err(PlanError::CropExceedsSourceAperture);
        }
        if request.channels == ScanChannels::RgbIr16
            && matches!(
                request.source,
                ScanSource::Reflective
                    | ScanSource::Transparency {
                        mount: FilmMount::FilmAreaGuide,
                        ..
                    }
            )
        {
            return Err(PlanError::InfraredSourceUnverified);
        }

        let scaled = |distance| u64::from(distance) * u64::from(request.resolution_ppi);
        // The bed size and resolution bounds keep every axis below 150,000 pixels.
        let x = (scaled(crop.x_um) / MICROMETERS_PER_INCH) as u32;
        let y = (scaled(crop.y_um) / MICROMETERS_PER_INCH) as u32;
        let right = scaled(right).div_ceil(MICROMETERS_PER_INCH) as u32;
        let bottom = scaled(bottom).div_ceil(MICROMETERS_PER_INCH) as u32;
        Ok(Self {
            request,
            pixel_crop: PixelRect {
                x,
                y,
                width: right - x,
                height: bottom - y,
            },
        })
    }

    pub fn request(&self) -> ScanRequest {
        self.request
    }

    pub fn pixel_crop(&self) -> PixelRect {
        self.pixel_crop
    }

    /// Unpacked sample bytes before TIFF overhead. Planning allocates no image data.
    pub fn byte_count(&self) -> u64 {
        let samples_per_pixel = match self.request.channels {
            ScanChannels::Rgb16 => 3,
            ScanChannels::RgbIr16 => 4,
        };
        u64::from(self.pixel_crop.width) * u64::from(self.pixel_crop.height) * samples_per_pixel * 2
    }

    pub fn capture_availability(&self) -> CaptureAvailability {
        match self.request.channels {
            ScanChannels::Rgb16 => CaptureAvailability::NativeTransportUnverified,
            ScanChannels::RgbIr16 => CaptureAvailability::NativeTransportAndInfraredUnverified,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(source: ScanSource) -> ScanRequest {
        ScanRequest {
            source,
            crop: BedRect {
                x_um: 1_003,
                y_um: 2_033,
                width_um: 13_421,
                height_um: 9_081,
            },
            resolution_ppi: 254,
            channels: ScanChannels::Rgb16,
        }
    }

    fn transparency(mount: FilmMount) -> ScanSource {
        ScanSource::Transparency {
            mount,
            polarity: FilmPolarity::Negative,
        }
    }

    #[test]
    fn every_mount_preserves_the_arbitrary_bed_crop_and_polarity() {
        for mount in [
            FilmMount::Holder35MmStrip,
            FilmMount::Holder35MmSlide,
            FilmMount::Holder120,
            FilmMount::Holder4x5,
            FilmMount::FilmAreaGuide,
            FilmMount::FluidMount,
        ] {
            let request = request(transparency(mount));
            let plan = ScanPlan::new(request).unwrap();
            assert_eq!(plan.request(), request);
            assert_eq!(
                plan.pixel_crop(),
                PixelRect {
                    x: 10,
                    y: 20,
                    width: 135,
                    height: 92
                }
            );
            assert_eq!(plan.byte_count(), 135 * 92 * 6);
            assert_eq!(
                plan.capture_availability(),
                CaptureAvailability::NativeTransportUnverified
            );
        }
    }

    #[test]
    fn checks_bed_edges_overflow_optical_width_and_resolution() {
        let mut request = request(ScanSource::Reflective);
        request.crop = BedRect {
            x_um: BED_WIDTH_UM - 1,
            y_um: BED_HEIGHT_UM - 1,
            width_um: 1,
            height_um: 1,
        };
        assert!(ScanPlan::new(request).is_ok());
        request.crop.x_um += 1;
        assert_eq!(ScanPlan::new(request), Err(PlanError::CropOutsideBed));
        request.crop.x_um = u32::MAX;
        assert_eq!(ScanPlan::new(request), Err(PlanError::CropOutsideBed));
        request.crop = BedRect {
            x_um: 0,
            y_um: 0,
            width_um: 203_200,
            height_um: 254_000,
        };
        request.source = transparency(FilmMount::FilmAreaGuide);
        assert!(ScanPlan::new(request).is_ok());
        request.source = transparency(FilmMount::Holder120);
        assert_eq!(
            ScanPlan::new(request),
            Err(PlanError::CropExceedsSourceAperture)
        );
        request.crop.width_um = 0;
        assert_eq!(ScanPlan::new(request), Err(PlanError::EmptyCrop));
        request.resolution_ppi = 12_801;
        assert_eq!(ScanPlan::new(request), Err(PlanError::ResolutionOutOfRange));
    }

    #[test]
    fn infrared_intent_has_explicit_source_and_transport_boundaries() {
        let mut request = request(ScanSource::Reflective);
        request.channels = ScanChannels::RgbIr16;
        assert_eq!(
            ScanPlan::new(request),
            Err(PlanError::InfraredSourceUnverified)
        );
        request.source = transparency(FilmMount::FilmAreaGuide);
        assert_eq!(
            ScanPlan::new(request),
            Err(PlanError::InfraredSourceUnverified)
        );
        for mount in [FilmMount::Holder35MmStrip, FilmMount::FluidMount] {
            request.source = transparency(mount);
            let plan = ScanPlan::new(request).unwrap();
            assert_eq!(plan.byte_count(), 135 * 92 * 8);
            assert_eq!(
                plan.capture_availability(),
                CaptureAvailability::NativeTransportAndInfraredUnverified
            );
        }
    }
}
