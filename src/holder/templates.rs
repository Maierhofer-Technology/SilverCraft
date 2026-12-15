//! Physical openings measured at the V850 dry-holder origin. The choice
//! describes how to split an archive and never changes acquisition settings.
use super::{
    Slot, invalid,
    slides::{Occupancy, Position},
};
use crate::ScanArea;
use serde::Serialize;
use std::io;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Layout {
    Slides,
    Strips,
    Negatives,
}

pub fn layouts() -> &'static [Layout] {
    &[Layout::Slides, Layout::Strips, Layout::Negatives]
}

impl Layout {
    pub fn label(self) -> &'static str {
        match self {
            Self::Slides => "35 mm slides · 12",
            Self::Strips => "35 mm strips · 3 full lanes",
            Self::Negatives => "35 mm color negative frames",
        }
    }

    pub fn columns(self) -> usize {
        match self {
            Self::Slides | Self::Strips | Self::Negatives => 3,
        }
    }
}

/// Half-open bounds on the 150 ppi raster, including the measured tilt.
/// Leave six pixels outside each opening for placement variability.
pub(super) const LANES: [[u32; 4]; 3] = [
    [11, 103, 160, 1440],
    [368, 101, 517, 1438],
    [722, 99, 869, 1436],
];

pub(super) fn opening(number: u32, [left, top, right, bottom]: [u32; 4]) -> Position {
    let start = |v: u32| ((v - 6) * 25_400).div_ceil(150);
    let end = |v: u32| (v + 6) * 25_400 / 150;
    let x_um = start(left);
    let y_um = start(top);
    Position {
        slot: Slot {
            number,
            area: ScanArea {
                x_um,
                y_um,
                width_um: end(right) - x_um,
                height_um: end(bottom) - y_um,
            },
        },
        occupancy: Occupancy::Review,
        // No brightness estimate is used for operator-selected windows.
        bright_percent: 0.,
    }
}

pub fn positions(layout: Layout, ppi: u32) -> io::Result<Vec<Position>> {
    if !matches!(ppi, 150 | 300) {
        return Err(invalid(
            "Choose an original 150 or 300 ppi full holder overview.",
        ));
    }
    let openings: &[[u32; 4]] = match layout {
        Layout::Slides => return Err(invalid("Inspect the slide overview for occupancy.")),
        Layout::Negatives => {
            return Err(invalid("Inspect the loaded strips for frame boundaries."));
        }
        Layout::Strips => &LANES,
    };
    Ok(openings
        .iter()
        .enumerate()
        .map(|(i, limits)| opening(i as u32 + 1, *limits))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn openings_have_room_for_all_measured_edges_and_never_use_a_center_crop() {
        for scale in [1, 2] {
            let ppi = 150 * scale;
            let slots = positions(Layout::Strips, ppi).unwrap();
            assert_eq!(slots.len(), 3);
            for (p, [left, top, right, bottom]) in slots.iter().zip(LANES) {
                assert_eq!(p.occupancy, Occupancy::Review);
                let area = crate::pixel_area(p.slot.area, ppi, 880 * scale, 1455 * scale).unwrap();
                assert_eq!(
                    [area.x, area.y, area.x + area.width, area.y + area.height],
                    [left - 6, top - 6, right + 6, bottom + 6].map(|v| (v * scale) as usize)
                );
                assert!(crate::pixel_area(p.slot.area, ppi, 416 * scale, 508 * scale).is_err());
            }
        }
        assert!(positions(Layout::Strips, 600).is_err());
        assert!(positions(Layout::Slides, 150).is_err());
    }
}
