use std::io;

const WIDTH: usize = 1775;
const HEIGHT: usize = 1196;
const TILE: usize = 280;
const SEARCH: usize = 8;
const SIDE: usize = TILE + 2 * SEARCH;
const GRID: usize = 2 * SEARCH + 1;

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// Check a native full-gate RPS 10M pair at 1,250 ppi. Use the result only
/// to detect defects. Keep the unaltered IR plane for storage and provenance.
/// A spatial match cannot establish the source or spectral response.
pub(crate) fn for_mask(width: u32, height: u32, rgb: &[u16], ir: &[u16]) -> io::Result<Vec<u16>> {
    if (width, height) != (WIDTH as u32, HEIGHT as u32)
        || rgb.len() != WIDTH * HEIGHT * 3
        || ir.len() != WIDTH * HEIGHT
    {
        return Err(invalid(
            "IR registration requires matching full-size 1,775 × 1,196 RGB16 and IR16 planes.",
        ));
    }

    // Exclude the gate border. Each tile must independently support the
    // same small translation, even when other parts of the frame are sharp.
    let mut dx = [0.0; 24];
    let mut dy = [0.0; 24];
    for tile in 0..24 {
        let x = (WIDTH - 6 * TILE) / 2 + tile % 6 * TILE;
        let y = (HEIGHT - 4 * TILE) / 2 + tile / 6 * TILE;
        let visible = details(x, y, |i| {
            i32::from(rgb[3 * i]) + 2 * i32::from(rgb[3 * i + 1]) + i32::from(rgb[3 * i + 2])
        });
        let infrared = details(x, y, |i| 4 * i32::from(ir[i]));
        (dx[tile], dy[tile]) = offset(&visible, &infrared)?;
    }
    let (x, y) = (consensus(dx)?, consensus(dy)?);
    if (x, y) == (0.0, 0.0) {
        return Ok(ir.to_vec());
    }
    Ok(resample(ir, x, y))
}

// Remove broad gradients shared by unrelated exposures. Subtract an 11 × 11
// box mean from a 3 × 3 binomial blur. Inputs are in quarter-code units.
fn details(x: usize, y: usize, sample: impl Fn(usize) -> i32) -> Vec<f32> {
    const PAD: usize = SIDE + 10;
    let start = (y - SEARCH - 5) * WIDTH + x - SEARCH - 5;
    let mut pixels = vec![0; PAD * PAD];
    let mut columns = [0; PAD];
    let mut result = Vec::with_capacity(SIDE * SIDE);
    for row in 0..PAD {
        for (col, column) in columns.iter_mut().enumerate() {
            let i = row * PAD + col;
            pixels[i] = sample(start + row * WIDTH + col);
            *column += pixels[i];
            if row >= 11 {
                *column -= pixels[i - 11 * PAD];
            }
        }
        if row < 10 {
            continue;
        }
        let mut sum: i32 = columns[..10].iter().sum();
        let blur = |i: usize| pixels[i - 1] + 2 * pixels[i] + pixels[i + 1];
        for col in 0..SIDE {
            sum += columns[col + 10];
            let i = (row - 5) * PAD + col + 5;
            let near = blur(i - PAD) + 2 * blur(i) + blur(i + PAD);
            result.push((121 * near - 16 * sum) as f32 / (4 * 16 * 121) as f32);
            sum -= columns[col];
        }
    }
    result
}

// Search integer displacements using zero-mean normalized cross-correlation.
// The same visible samples participate at every offset. Stagger the samples
// by row so a repeated scanner column cannot dominate a whole tile.
fn offset(visible: &[f32], infrared: &[f32]) -> io::Result<(f64, f64)> {
    let mut points = Vec::with_capacity(TILE * TILE / 9 + TILE);
    for y in (0..TILE).step_by(3) {
        for x in ((y / 3 % 3)..TILE).step_by(3) {
            let i = y * SIDE + x;
            points.push((i, f64::from(visible[i + SEARCH * (SIDE + 1)])));
        }
    }
    let n = points.len() as f64;
    let mean = points.iter().map(|p| p.1).sum::<f64>() / n;
    let mut energy = 0.0;
    for (_, value) in &mut points {
        *value -= mean;
        energy += *value * *value;
    }
    // Conservative quality gates for this profile, in original 16-bit codes.
    let minimum = n * 48.0_f64.powi(2);
    if energy < minimum {
        return Err(invalid("Too little RGB detail to verify IR alignment."));
    }
    let mut scores = [[-1.0; GRID]; GRID];
    let (mut bx, mut by, mut peak) = (0, 0, -1.0);
    for (y, row) in scores.iter_mut().enumerate() {
        for (x, score) in row.iter_mut().enumerate() {
            let base = y * SIDE + x;
            let (mut sum, mut squares, mut dot) = (0.0, 0.0, 0.0);
            for &(i, a) in &points {
                let b = f64::from(infrared[base + i]);
                sum += b;
                squares += b * b;
                dot += a * b;
            }
            let variance = squares - sum * sum / n;
            if variance >= minimum {
                *score = dot / (variance * energy).sqrt();
                if *score > peak {
                    (bx, by, peak) = (x, y, *score);
                }
            }
        }
    }
    if peak < 0.16 || bx.abs_diff(SEARCH) > 2 || by.abs_diff(SEARCH) > 2 {
        return Err(invalid(
            "RGB and IR do not match closely enough for automatic repair.",
        ));
    }
    // Visible and IR contrast can differ markedly. Demand a distinct
    // peak compared with the spread of off-peak correlations in each tile.
    let (mut total, mut second, mut count) = (0.0, 0.0, 0.0);
    for (y, row) in scores.iter().enumerate() {
        for (x, &candidate) in row.iter().enumerate() {
            let distance = x.abs_diff(bx).max(y.abs_diff(by));
            if distance > 2 {
                total += candidate;
                second += candidate * candidate;
                count += 1.0;
            }
            if (distance > 2 && peak - candidate < 0.10)
                || (distance == 2 && peak - candidate < 0.02)
            {
                return Err(invalid(
                    "Several IR positions match this image. Check the original scan.",
                ));
            }
        }
    }
    let mean = total / count;
    let sigma = (second / count - mean * mean).max(0.0).sqrt();
    if peak - mean < 6.0 * sigma {
        return Err(invalid(
            "Too many competing IR matches. Check the original scan.",
        ));
    }
    // A three-point parabola refines a sharp peak on each axis. A ridge
    // cannot determine a two-dimensional shift.
    let refine = |pos: usize, left: f64, right: f64| {
        let curvature = 2.0 * peak - left - right;
        if curvature < 0.15 * peak || left == -1.0 || right == -1.0 {
            return Err(invalid(
                "IR alignment is ambiguous. Check the original scan.",
            ));
        }
        Ok(pos as f64 - SEARCH as f64 + (right - left) / (2.0 * curvature))
    };
    Ok((
        refine(bx, scores[by][bx - 1], scores[by][bx + 1])?,
        refine(by, scores[by - 1][bx], scores[by + 1][bx])?,
    ))
}

fn consensus(mut values: [f64; 24]) -> io::Result<f64> {
    values.sort_unstable_by(f64::total_cmp);
    let median = (values[11] + values[12]) * 0.5;
    // Suppress needless interpolation at an essentially integer shift.
    let shift = if (median - median.round()).abs() < 0.01 {
        median.round()
    } else {
        median
    };
    if shift.abs() > 2.0 || values.iter().any(|v| (v - shift).abs() > 0.35) {
        return Err(invalid(
            "IR alignment varies across the frame or exceeds two pixels.",
        ));
    }
    Ok(shift)
}

// An RGB detail at (x, y) matches IR at (x + dx, y + dy). Bilinear
// interpolation stays within sample bounds and extends the nearest edge.
fn resample(ir: &[u16], dx: f64, dy: f64) -> Vec<u16> {
    let axis = |at: usize, delta: f64, length: usize| {
        let p = (at as f64 + delta).clamp(0.0, (length - 1) as f64);
        (p as usize, (p as usize + 1).min(length - 1), p.fract())
    };
    let columns: Vec<_> = (0..WIDTH).map(|x| axis(x, dx, WIDTH)).collect();
    let mut output = Vec::with_capacity(ir.len());
    for y in 0..HEIGHT {
        let (top, bottom, fy) = axis(y, dy, HEIGHT);
        for &(left, right, fx) in &columns {
            let row = |r| {
                let a = f64::from(ir[r * WIDTH + left]);
                a + fx * (f64::from(ir[r * WIDTH + right]) - a)
            };
            let a = row(top);
            output.push((a + fy * (row(bottom) - a)).round() as u16);
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texture(seed: u32) -> Vec<u16> {
        let mut state = seed;
        (0..WIDTH * HEIGHT)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                3000 + (state >> 18) as u16
            })
            .collect()
    }

    fn align(gray: &[u16], ir: &[u16]) -> io::Result<Vec<u16>> {
        let rgb: Vec<_> = gray.iter().flat_map(|&v| [v, v * 2, v]).collect();
        for_mask(WIDTH as u32, HEIGHT as u32, &rgb, ir)
    }

    #[test]
    fn dimensions_and_both_plane_lengths_are_checked_before_sampling() {
        for (w, h) in [(0, 0), (u32::MAX, u32::MAX), (1775, 1196)] {
            assert!(for_mask(w, h, &[0; 3], &[0]).is_err());
        }
        let rgb = vec![0; WIDTH * HEIGHT * 3];
        let ir = vec![0; WIDTH * HEIGHT];
        assert!(for_mask(1775, 1196, &rgb, &ir[..ir.len() - 1]).is_err());
        assert!(for_mask(1775, 1196, &rgb[1..], &ir).is_err());
        assert!(for_mask(1196, 1775, &rgb, &ir).is_err());
    }

    #[test]
    fn preserves_aligned_codes_and_corrects_integer_offset_without_wrapping() {
        let a = texture(27);
        assert_eq!(align(&a, &a).unwrap(), a);
        // A feature at (x, y) in the visible image is at (x + 1, y - 1) in IR.
        let mut ir = vec![0; a.len()];
        for y in 1..HEIGHT {
            for x in 0..WIDTH - 1 {
                ir[(y - 1) * WIDTH + x + 1] = a[y * WIDTH + x] + 123;
            }
        }
        let mask = align(&a, &ir).unwrap();
        for (i, &sample) in mask.iter().enumerate() {
            let x = (i % WIDTH).min(WIDTH - 2);
            let y = (i / WIDTH).max(1);
            assert_eq!(sample, a[y * WIDTH + x] + 123);
        }
    }

    #[test]
    fn compensates_a_half_row_with_fractional_sampling() {
        let a = texture(7);
        let mut ir = a.clone();
        for i in WIDTH..ir.len() {
            ir[i] = (a[i] + a[i - WIDTH]) / 2;
        }
        let output = align(&a, &ir).unwrap();
        let mut error = 0u64;
        for i in 0..ir.len() - WIDTH {
            let expected = (ir[i] + ir[i + WIDTH]) / 2;
            error += u64::from(output[i].abs_diff(expected));
        }
        // An integer-only fit misses the midpoint by thousands of codes.
        assert!(error < 50 * ir.len() as u64);
    }

    #[test]
    fn rejects_flat_weak_independent_and_large_displacements() {
        let a = texture(41);
        assert!(align(&a, &vec![4000; a.len()]).is_err());
        let faint: Vec<_> = a.iter().map(|v| v / 1000).collect();
        assert!(align(&faint, &faint).is_err());
        assert!(align(&a, &texture(19)).is_err());
        let mut shifted = a.clone();
        shifted.rotate_left(4);
        assert!(align(&a, &shifted).is_err());
    }

    #[test]
    fn rejects_repeating_features_and_a_single_conflicting_region() {
        let pattern: Vec<_> = (0..WIDTH * HEIGHT)
            .map(|i| {
                if ((i % WIDTH) / 3 + (i / WIDTH) / 3).is_multiple_of(2) {
                    2000
                } else {
                    18000
                }
            })
            .collect();
        assert!(align(&pattern, &pattern).is_err());
        let a = texture(23);
        let mut ir = a.clone();
        for y in 0..HEIGHT / 4 + 16 {
            let start = y * WIDTH;
            ir[start..start + WIDTH / 6 + 32].rotate_left(1);
        }
        assert!(align(&a, &ir).is_err());
    }

    #[test]
    fn requires_an_isolated_peak_even_for_a_perfect_central_match() {
        // Dissimilar visible and IR contrast, with one unique shared signal.
        let visible: Vec<_> = texture(19)[..SIDE * SIDE]
            .iter()
            .map(|&v| f32::from(v) / 8.0 - 1400.0)
            .collect();
        let mixed: Vec<_> = texture(42)
            .into_iter()
            .zip(&visible)
            .map(|(noise, &signal)| signal + f32::from(noise) / 2.0)
            .collect();
        let (x, y) = offset(&visible, &mixed).unwrap();
        assert!(x.abs() < 0.1 && y.abs() < 0.1);

        // Independent local texture on a much stronger periodic background.
        let stripes: Vec<_> = visible
            .iter()
            .enumerate()
            .map(|(i, v)| v + if i % SIDE % 8 < 4 { 1000.0 } else { -1000.0 })
            .collect();
        let error = offset(&stripes, &stripes).unwrap_err();
        assert!(error.to_string().contains("competing IR matches"));
    }
}
