//! Suggestions for one measured Epson V850 twelve-slide holder.
//! Coordinates refer to the unmodified RGB16 raster, before any display transform.

use super::Slot;
use crate::ScanArea;
use scanner_interface::RawFrame;
use serde::Serialize;
use std::io;

// Both full fields share the same origin. Keep physical edges on the 150 ppi
// reference grid and measure every sample in the corresponding interior.
const BASE_PPI: u32 = 150;
const WIDTH: usize = 880;
const HEIGHT: usize = 1455;
const COLUMNS: [usize; 3] = [124, 440, 756];
const ROWS: [usize; 4] = [302, 645, 999, 1341];

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Occupancy {
    Occupied,
    Empty,
    /// Insufficient evidence for either suggestion. Require manual selection.
    Review,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Position {
    pub slot: Slot,
    pub occupancy: Occupancy,
    /// Percent of central pixels with all three original channels above 55,000.
    pub bright_percent: f32,
}

/// Inspect the full holder field at source origin (0, 0). The caller verifies
/// the capture recipe and holder type. No files are selected or written here.
pub fn detect(frame: &RawFrame, ppi: u32) -> io::Result<Vec<Position>> {
    let scale = match ppi {
        BASE_PPI => 1,
        300 => 2,
        _ => return Err(unsupported_field()),
    };
    if (frame.width() as usize, frame.height() as usize) != (WIDTH * scale, HEIGHT * scale)
        || frame.infrared_samples().is_some()
    {
        return Err(unsupported_field());
    }

    let mut positions = Vec::with_capacity(COLUMNS.len() * ROWS.len());
    for row in ROWS {
        // The middle column is the reference. The left opening is two pixels
        // lower and the right opening is two pixels higher in each row.
        for (x, y) in COLUMNS.into_iter().zip([row + 2, row, row - 2]) {
            let (occupancy, bright_percent) = inspect(frame, x * scale, y * scale, scale);
            positions.push(Position {
                slot: Slot {
                    number: positions.len() as u32 + 1,
                    area: opening(x as u32, y as u32),
                },
                occupancy,
                bright_percent,
            });
        }
    }
    Ok(positions)
}

fn unsupported_field() -> io::Error {
    super::invalid(
        "Choose the original RGB16 slide holder scan at 150 ppi (880 × 1455) or 300 ppi (1760 × 2910).",
    )
}

fn opening(x: u32, y: u32) -> ScanArea {
    // Keep four pixels around the measured 216 × 214 opening in either
    // orientation. Round the two physical boundaries inward independently
    // so pixel_area's outward rounding returns exactly 224 × 222 pixels at
    // 150 ppi and 448 × 444 pixels at 300 ppi.
    let start = |px: u32| (px * 25_400).div_ceil(BASE_PPI);
    let end = |px: u32| px * 25_400 / BASE_PPI;
    let x_um = start(x - 112);
    let y_um = start(y - 111);
    ScanArea {
        x_um,
        y_um,
        width_um: end(x + 112) - x_um,
        height_um: end(y + 111) - y_um,
    }
}

fn inspect(frame: &RawFrame, x: usize, y: usize, scale: usize) -> (Occupancy, f32) {
    let (dx, dy) = (90 * scale, 58 * scale);
    let count = 4 * dx * dy;
    let mut bright = 0usize;
    let mut midtones = 0usize;
    let mut channels: [Vec<u16>; 3] = std::array::from_fn(|_| Vec::with_capacity(count));
    let pixels = frame.samples().as_chunks::<3>().0;
    for row in y - dy..y + dy {
        let center = row * frame.width() as usize + x;
        for rgb in &pixels[center - dx..center + dx] {
            bright += usize::from(rgb.iter().all(|&value| value > 55_000));
            let [r, g, b] = rgb.map(u32::from);
            let level = (r + 2 * g + b) / 4;
            midtones += usize::from((2_048..=48_000).contains(&level));
            for (channel, &value) in channels.iter_mut().zip(rgb) {
                channel.push(value);
            }
        }
    }

    // The measured empty openings were uniformly bright. Isolated dust
    // should not decide a slot, nor should a dark or featureless obstruction.
    // Check contrast separately in each channel to retain color-only detail.
    for values in &mut channels {
        values.sort_unstable();
    }
    let spread = |trim: usize| {
        channels
            .iter()
            .map(|c| c[count - 1 - trim] - c[trim])
            .max()
            .unwrap_or_default()
    };
    let occupancy = if bright * 200 > count * 199 && spread(count / 100) <= 4_096 {
        Occupancy::Empty
    } else if bright * 10 < count && midtones * 2 > count && spread(count / 10) >= 2_048 {
        Occupancy::Occupied
    } else {
        Occupancy::Review
    };
    (occupancy, bright as f32 * 100.0 / count as f32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pixel_area;

    fn synthetic(scale: usize) -> RawFrame {
        let (width, height) = (WIDTH * scale, HEIGHT * scale);
        let mut pixels = vec![0; width * height * 3];
        let rgb = pixels.as_chunks_mut::<3>().0;
        // Independent, row-major origins of the 180 × 116 measurement regions.
        for (i, (x, y)) in [
            (34, 246),
            (350, 244),
            (666, 242),
            (34, 589),
            (350, 587),
            (666, 585),
            (34, 943),
            (350, 941),
            (666, 939),
            (34, 1285),
            (350, 1283),
            (666, 1281),
        ]
        .into_iter()
        .enumerate()
        {
            for n in 0..180 * 116 {
                let column = n % 180;
                let level = 9_550 + 110 * column as u16;
                let pixel = match i + 1 {
                    1 => [u16::MAX; 3],
                    2 if n < 42 => [u16::MAX; 3],
                    2 => [level; 3],
                    3 => [55_000, 61_000, 61_000],
                    4 => [0; 3],
                    5 => [18_000; 3],
                    6 => [if column < 90 { 55_500 } else { 65_000 }; 3],
                    7 if n < 2_088 => [62_000; 3],
                    8 if n < 2_087 => [62_000; 3],
                    7 | 8 => [level; 3],
                    9 if n < 104 => [0; 3],
                    10 if n < 105 => [0; 3],
                    9 | 10 => [60_000; 3],
                    11 => [level, 25_000, 40_000 - level],
                    // A portrait image with dark mount edges on the sides.
                    12 if (25..155).contains(&column) => [level; 3],
                    _ => [0; 3],
                };
                for dy in 0..scale {
                    let start = ((y + n / 180) * scale + dy) * width + (x + column) * scale;
                    rgb[start..start + scale].fill(pixel);
                }
            }
        }
        RawFrame::new(width as u32, height as u32, pixels).unwrap()
    }

    #[test]
    fn synthetic_openings_round_trip_to_exact_half_open_raster_bounds() {
        let positions = detect(&synthetic(1), 150).unwrap();
        let doubled = detect(&synthetic(2), 300).unwrap();
        assert_eq!(positions.len(), 12);
        assert_eq!(doubled, positions);
        for (i, position) in positions.iter().enumerate() {
            assert_eq!(position.slot.number, i as u32 + 1);
            let a = pixel_area(position.slot.area, 150, 880, 1455).unwrap();
            assert_eq!(a.x, [12, 328, 644][i % 3]);
            assert_eq!(
                a.y,
                [
                    193, 191, 189, 536, 534, 532, 890, 888, 886, 1232, 1230, 1228
                ][i]
            );
            assert_eq!((a.width, a.height), (224, 222));
            let b = pixel_area(position.slot.area, 300, 1760, 2910).unwrap();
            assert_eq!((b.x, b.y), (a.x * 2, a.y * 2));
            assert_eq!((b.width, b.height), (448, 444));
        }
    }

    #[test]
    fn synthetic_openings_keep_uncertain_slots_available_for_review() {
        use Occupancy::{Empty, Occupied, Review};
        let positions = detect(&synthetic(1), 150).unwrap();
        let expected = [
            Empty, Occupied, Review, Review, Review, Review, Review, Occupied, Empty, Review,
            Occupied, Occupied,
        ];
        for (position, state) in positions.iter().zip(expected) {
            assert_eq!(position.occupancy, state, "slot {}", position.slot.number);
        }
        assert_eq!(positions[0].bright_percent, 100.0);
        assert_eq!(positions[2].bright_percent, 0.0);
        assert_eq!(positions[6].bright_percent, 10.0);
        assert_eq!(
            serde_json::to_value(positions[4]).unwrap()["occupancy"],
            "review"
        );
    }

    #[test]
    fn different_rasters_and_extra_planes_require_separate_measurements() {
        let small = RawFrame::new(1, 1, vec![0; 3]).unwrap();
        assert!(detect(&small, 150).is_err());
        let frame = synthetic(1);
        assert!(detect(&frame, 300).is_err());
        assert!(detect(&frame, 600).is_err());
        assert!(detect(&synthetic(2), 150).is_err());
        let with_ir = frame.with_infrared(vec![0; WIDTH * HEIGHT]).unwrap();
        assert!(detect(&with_ir, 150).is_err());
    }
}
