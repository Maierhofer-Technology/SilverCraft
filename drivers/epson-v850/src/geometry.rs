//! Capture geometry shared by the host and the scanner worker.
use crate::{PixelRect, controls::Profile};
use serde::{Deserialize, Serialize};
use std::io;

/// A measured capture field selected by operation, source and resolution.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HolderField {
    #[default]
    Standard,
    #[serde(rename = "center_35mm")]
    Center35mm,
    ReflectivePrint,
    Overview,
}

impl HolderField {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Standard => "Standard holder area (70.44 × 86.02 mm)",
            Self::Center35mm => "Center crop (36.58 × 24.38 mm)",
            Self::ReflectivePrint => "Print on glass (113.79 × 165.27 mm)",
            Self::Overview => "Holder overview (149.01 × 246.38 mm)",
        }
    }

    /// Time allowed for FS G and all raster blocks, excluding setup and output.
    pub const fn scan_timeout_secs(self) -> u64 {
        match self {
            Self::Standard | Self::ReflectivePrint | Self::Overview => 300,
            Self::Center35mm => 600,
        }
    }
}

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

/// Preview coordinates relative to the 300 ppi image, before application cropping.
pub const CENTER_35MM_ON_300PPI: PixelRect = PixelRect {
    x: 201,
    y: 365,
    width: 432,
    height: 288,
};

pub const STANDARD_HOLDER_RESOLUTIONS: &[u32] = &[300, 150, 600, 1200, 2400];

/// The first entry is the default. New modes require a separately checked
/// holder geometry, scan header and acquisition on the identified device.
pub const HOLDER_RESOLUTIONS: &[u32] = &[300, 150, 600, 1200, 2400, 3200, 4800, 6400];

// A separate operation keeps standard capture and preview coordinates unchanged.
pub(crate) const OVERVIEW_PROFILES: &[Profile] = &[
    Profile {
        field: HolderField::Overview,
        resolution_ppi: 150,
        geometry: PixelRect {
            x: 0,
            y: 0,
            width: 880,
            height: 1455,
        },
        rows_per_block: 12,
    },
    Profile {
        field: HolderField::Overview,
        resolution_ppi: 300,
        geometry: PixelRect {
            x: 0,
            y: 0,
            width: 1760,
            height: 2910,
        },
        rows_per_block: 6,
    },
];

/// Measured reflective print field at the scanner's origin.
pub const REFLECTIVE_300PPI: PixelRect = PixelRect {
    x: 0,
    y: 0,
    width: 1344,
    height: 1952,
};
pub const REFLECTIVE_RESOLUTIONS: &[u32] = &[300];
pub(crate) const REFLECTIVE_PROFILE: Profile = Profile {
    field: HolderField::ReflectivePrint,
    resolution_ppi: REFLECTIVE_RESOLUTIONS[0],
    geometry: REFLECTIVE_300PPI,
    rows_per_block: 8,
};

const fn scaled(scale: u32, rows_per_block: u8) -> Profile {
    Profile {
        field: HolderField::Standard,
        resolution_ppi: 300 * scale,
        geometry: PixelRect {
            x: HOLDER_300PPI.x * scale,
            y: HOLDER_300PPI.y * scale,
            width: HOLDER_300PPI.width * scale,
            height: HOLDER_300PPI.height * scale,
        },
        rows_per_block,
    }
}

// All four coordinates in the 300 ppi device grid are divisible by 3.
// Scale directly to the scanner's requested resolution without resampling.
const fn center_crop(ppi: u32, rows_per_block: u8) -> Profile {
    let crop = CENTER_35MM_ON_300PPI;
    Profile {
        resolution_ppi: ppi,
        field: HolderField::Center35mm,
        geometry: PixelRect {
            x: (HOLDER_300PPI.x + crop.x) * ppi / 300,
            y: (HOLDER_300PPI.y + crop.y) * ppi / 300,
            width: crop.width * ppi / 300,
            height: crop.height * ppi / 300,
        },
        rows_per_block,
    }
}

pub(crate) const PROFILES: [Profile; HOLDER_RESOLUTIONS.len()] = [
    scaled(1, 13),
    Profile {
        resolution_ppi: 150,
        field: HolderField::Standard,
        geometry: HOLDER_150PPI,
        rows_per_block: 26,
    },
    scaled(2, 6),
    scaled(4, 3),
    scaled(8, 1),
    center_crop(3200, 2),
    center_crop(4800, 1),
    center_crop(6400, 1),
];

pub(crate) fn profile(ppi: u32) -> io::Result<Profile> {
    PROFILES
        .iter()
        .copied()
        .find(|p| p.resolution_ppi == ppi)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "No verified Epson holder profile at this resolution.",
            )
        })
}

/// Return the acquired raster before any application crop. No USB access.
pub fn holder_geometry(ppi: u32) -> io::Result<PixelRect> {
    Ok(profile(ppi)?.geometry)
}

/// Resolve the physical holder field offline before selecting a preview crop.
pub fn holder_field(ppi: u32) -> io::Result<HolderField> {
    Ok(profile(ppi)?.field)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_listed_profiles_have_geometry() {
        for (ppi, width, height) in [
            (150, 416, 508),
            (300, 832, 1016),
            (600, 1664, 2032),
            (1200, 3328, 4064),
            (2400, 6656, 8128),
            (3200, 4608, 3072),
            (4800, 6912, 4608),
            (6400, 9216, 6144),
        ] {
            let rect = holder_geometry(ppi).unwrap();
            assert_eq!((rect.width, rect.height), (width, height));
        }
        assert_eq!(
            holder_geometry(601).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
        assert!(holder_field(9600).is_err());
    }

    #[test]
    fn center_crop_has_one_exact_preview_mapping() {
        let c = CENTER_35MM_ON_300PPI;
        assert_eq!((c.x, c.y, c.width, c.height), (201, 365, 432, 288));
        for &ppi in HOLDER_RESOLUTIONS {
            if STANDARD_HOLDER_RESOLUTIONS.contains(&ppi) {
                assert_eq!(holder_field(ppi).unwrap(), HolderField::Standard);
                continue;
            }
            assert_eq!(holder_field(ppi).unwrap(), HolderField::Center35mm);
            let g = holder_geometry(ppi).unwrap();
            assert_eq!((g.x * 300, g.y * 300), (744 * ppi, 1629 * ppi));
            assert_eq!((g.width * 300, g.height * 300), (432 * ppi, 288 * ppi));
            assert_eq!(g.width % 8, 0);
        }
    }
}
