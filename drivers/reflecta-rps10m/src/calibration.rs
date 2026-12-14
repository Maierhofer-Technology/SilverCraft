//! Per-scan shading for display proofs of the measured RPS 10M profile.

/// Full detector width in the measured calibration exchange.
pub const SENSOR_COLUMNS: usize = 7_185;
#[cfg(feature = "device")]
pub(crate) const CALIBRATION_ROWS: u8 = 140;
#[cfg(feature = "device")]
pub(crate) const CALIBRATION_ROW_BYTES: usize = 2 + 2 * SENSOR_COLUMNS;
#[cfg(feature = "device")]
const ROWS_PER_CHANNEL: usize = CALIBRATION_ROWS as usize / 4;

/// RGB means from the full sensor and the selected columns of one acquisition.
/// These values transform a display proof without modifying its source frame.
#[derive(Clone, Debug, PartialEq)]
pub struct ShadingCalibration {
    targets: [f64; 3],
    columns: Vec<[f64; 3]>,
}

impl ShadingCalibration {
    /// Validate stored calibration values before using them on a proof.
    pub fn from_means(targets: [f64; 3], columns: Vec<[f64; 3]>) -> Option<Self> {
        if columns.is_empty()
            || columns.len() > SENSOR_COLUMNS
            || !targets
                .iter()
                .chain(columns.iter().flatten())
                .all(|&value| value > 0.0 && value <= f64::from(u16::MAX))
        {
            return None;
        }
        Some(Self { targets, columns })
    }

    pub fn targets(&self) -> &[f64; 3] {
        &self.targets
    }

    pub fn columns(&self) -> &[[f64; 3]] {
        &self.columns
    }

    /// Apply the measured per-channel correction at one original image column.
    /// An out-of-range column leaves the supplied display pixel intact.
    pub fn correct_pixel(&self, x: usize, pixel: [u16; 3]) -> [u16; 3] {
        let Some(means) = self.columns.get(x) else {
            return pixel;
        };
        std::array::from_fn(|channel| {
            (f64::from(pixel[channel]) * self.targets[channel] / means[channel])
                .round_ties_even()
                .clamp(0.0, f64::from(u16::MAX)) as u16
        })
    }
}

#[cfg(feature = "device")]
pub(crate) fn decode_shading(wire: &[u8], mask: &[u8], width: u16) -> Option<ShadingCalibration> {
    if wire.len() != CALIBRATION_ROW_BYTES * usize::from(CALIBRATION_ROWS)
        || mask.len() != SENSOR_COLUMNS
        || !mask.iter().all(|&byte| matches!(byte, 0x00 | 0x70))
        || mask.iter().filter(|&&byte| byte == 0).count() != usize::from(width)
    {
        return None;
    }

    let mut counts = [0; 4];
    let mut sums = vec![[0_u32; 3]; SENSOR_COLUMNS];
    for row in wire.as_chunks::<CALIBRATION_ROW_BYTES>().0 {
        let channel = match &row[..2] {
            b"RR" => 0,
            b"GG" => 1,
            b"BB" => 2,
            b"II" => 3,
            _ => return None,
        };
        counts[channel] += 1;
        if channel < 3 {
            for (column, &word) in sums.iter_mut().zip(row[2..].as_chunks::<2>().0) {
                column[channel] += u32::from(u16::from_le_bytes(word));
            }
        }
    }
    if counts != [ROWS_PER_CHANNEL; 4] {
        return None;
    }

    let mut totals = [0_u64; 3];
    let mut columns = Vec::with_capacity(usize::from(width));
    for (column, &selector) in sums.into_iter().zip(mask) {
        for (total, sum) in totals.iter_mut().zip(column) {
            *total += u64::from(sum);
        }
        if selector == 0 {
            columns.push(column.map(|sum| f64::from(sum) / ROWS_PER_CHANNEL as f64));
        }
    }
    let targets = totals.map(|sum| sum as f64 / (ROWS_PER_CHANNEL * SENSOR_COLUMNS) as f64);
    ShadingCalibration::from_means(targets, columns)
}

#[cfg(all(test, feature = "device"))]
mod tests {
    use super::*;

    #[test]
    fn uses_selected_columns_and_normalizes_each_color_over_the_full_sensor() {
        let mut wire = Vec::with_capacity(CALIBRATION_ROW_BYTES * usize::from(CALIBRATION_ROWS));
        for _ in 0..ROWS_PER_CHANNEL {
            for (tag, base, first, last) in [
                (b"BB", 2000_u16, 4000_u16, 1000_u16),
                (b"RR", 1000, 500, 3000),
                (b"II", 7000, 50, 900),
                (b"GG", 3000, 9000, 1500),
            ] {
                wire.extend(tag);
                for x in 0..SENSOR_COLUMNS {
                    let value = match x {
                        3 => first,
                        7101 => last,
                        _ => base,
                    };
                    wire.extend(value.to_le_bytes());
                }
            }
        }
        let mut mask = vec![0x70; SENSOR_COLUMNS];
        mask[3] = 0;
        mask[7101] = 0;
        let shading = decode_shading(&wire, &mask, 2).unwrap();
        assert_eq!(
            shading.columns(),
            &[[500., 9000., 4000.], [3000., 1500., 1000.]]
        );
        let expected = [
            1000. + 1500. / 7185.,
            3000. + 4500. / 7185.,
            2000. + 1000. / 7185.,
        ];
        for (target, expected) in shading.targets().iter().zip(expected) {
            assert!((target - expected).abs() < 1e-10);
        }
        assert_eq!(
            shading.correct_pixel(0, [10000, 30000, 50000]),
            [20004, 10002, 25002]
        );
        assert_eq!(
            shading.correct_pixel(1, [30000, 10000, 50000]),
            [10002, 20004, 65535]
        );
        assert!(decode_shading(&wire, &mask, 3).is_none());
        mask[0] = 0x71;
        assert!(decode_shading(&wire, &mask, 2).is_none());
        mask[0] = 0x70;
        wire[..2].copy_from_slice(b"RG");
        assert!(decode_shading(&wire, &mask, 2).is_none());
    }

    #[test]
    fn rounds_to_even_clips_and_rejects_invalid_means() {
        let shading = ShadingCalibration::from_means([3., 5., 8.], vec![[2., 2., 1.]]).unwrap();
        assert_eq!(shading.correct_pixel(0, [3, 5, 12000]), [4, 12, 65535]);
        assert_eq!(shading.correct_pixel(1, [3, 5, 12000]), [3, 5, 12000]);
        assert!(ShadingCalibration::from_means([0., 1., 1.], vec![[1.; 3]]).is_none());
        assert!(ShadingCalibration::from_means([1.; 3], vec![[f64::NAN, 1., 1.]]).is_none());
    }
}
