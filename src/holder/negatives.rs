//! Locate complete 35 mm color exposures between runs of clear orange film.
//! Never advance by an assumed frame pitch or treat empty glass as film.
use super::{
    invalid,
    slides::{Occupancy, Position},
    templates::{LANES, opening},
};
use scanner_interface::RawFrame;
use std::io;

/// Use only on the unmodified full dry-holder raster at the measured origin.
pub fn detect(frame: &RawFrame, ppi: u32) -> io::Result<Vec<Position>> {
    if frame.infrared_samples().is_some() {
        return Err(invalid("Choose an unmodified RGB16 holder overview."));
    }
    let scale = match (ppi, frame.width(), frame.height()) {
        (150, 880, 1455) => 1usize,
        (300, 1760, 2910) => 2,
        _ => return Err(invalid("Choose a full dry-holder overview.")),
    };
    let pixels = frame.samples().as_chunks::<3>().0;
    let mut frames = Vec::new();
    for [left, top, right, bottom] in LANES {
        let mut clear = Vec::new();
        let mut air = 0;
        let mut texture = Vec::new();
        let mut row = vec![0u16; (right - left - 30) as usize * scale];
        for y in top as usize * scale..bottom as usize * scale {
            let start = y * frame.width() as usize + (left as usize + 15) * scale;
            let line = &pixels[start..start + row.len()];
            let mut orange = 0;
            let mut white = 0;
            for (g, [r, green, b]) in row.iter_mut().zip(line) {
                *g = *green;
                let [r, g, b] = [*r, *green, *b].map(u32::from);
                orange += usize::from(
                    (24_000..=36_000).contains(&g)
                        && r * 10 > g * 13
                        && r * 10 < g * 20
                        && g * 10 > b * 11
                        && g * 10 < b * 18,
                );
                white += usize::from(r.min(g).min(b) > 55_000);
            }
            row.sort_unstable();
            let spread = row[row.len() * 9 / 10] - row[row.len() / 10];
            clear.push(orange * 10 >= row.len() * 9 && spread < 2600);
            texture.push(spread > 1400);
            air += usize::from(white * 10 >= row.len() * 9);
        }
        if air * 100 >= clear.len() * 98 {
            continue;
        }
        let mut boundaries = Vec::new();
        let mut i = 0;
        while i < clear.len() {
            if !clear[i] {
                i += 1;
                continue;
            }
            let start = i;
            while i < clear.len() && clear[i] {
                i += 1;
            }
            if i - start >= 4 * scale {
                boundaries.push((start, i));
            }
        }
        let mut accepted = 0;
        let ambiguous = || {
            invalid(
                "Ambiguous strip boundaries. Review the full lanes before exporting individual frames.",
            )
        };
        for pair in boundaries.windows(2) {
            let (start, end) = (pair[0].1, pair[1].0);
            if end - start <= 3 * scale {
                continue;
            }
            if !(204 * scale..=220 * scale).contains(&(end - start))
                || texture[start..end].iter().filter(|v| **v).count() * 4 < end - start
                || accepted == 6
            {
                return Err(ambiguous());
            }
            let mut position = opening(
                frames.len() as u32 + 1,
                [
                    left,
                    top + (start / scale) as u32,
                    right,
                    top + end.div_ceil(scale) as u32,
                ],
            );
            position.occupancy = Occupancy::Occupied;
            frames.push(position);
            accepted += 1;
        }
        // Do not silently drop a clipped or unbounded image at either edge.
        if accepted == 0
            || texture[..boundaries[0].0].iter().filter(|v| **v).count() > 12 * scale
            || texture[boundaries.last().unwrap().1..]
                .iter()
                .filter(|v| **v)
                .count()
                > 12 * scale
        {
            return Err(ambiguous());
        }
    }
    Ok(frames)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(scale: usize, h: usize) -> RawFrame {
        let mut data = vec![u16::MAX; 880 * 1455 * 3 * scale * scale];
        for y in 130 * scale..(130 + 2 * h + 25) * scale {
            for x in 369 * scale..516 * scale {
                let at = (y * 880 * scale + x) * 3;
                let px = if (y / scale - 130) % (h + 10) < 10 {
                    [46_000, 30_000, 21_000]
                } else {
                    [30_000, 10_000 + (x % 100) as u16 * 100, 12_000]
                };
                data[at..at + 3].copy_from_slice(&px);
            }
        }
        RawFrame::new(880 * scale as u32, 1455 * scale as u32, data).unwrap()
    }
    #[test]
    fn optical_boundaries_follow_the_leader_and_exclude_unloaded_lanes() {
        for scale in [1, 2] {
            let ppi = 150 * scale as u32;
            let result = detect(&sample(scale, 212), ppi).unwrap();
            assert_eq!(result.len(), 2);
            for (i, p) in result.iter().enumerate() {
                let rect =
                    crate::pixel_area(p.slot.area, ppi, 880 * scale as u32, 1455 * scale as u32)
                        .unwrap();
                assert_eq!(
                    (rect.x, rect.y, rect.height),
                    (362 * scale, (134 + 222 * i) * scale, 224 * scale)
                );
            }
        }
        assert!(detect(&sample(1, 105), 150).is_err());
        assert!(detect(&sample(1, 235), 150).is_err());
    }
}
