//! Optical gate checks for the measured 1,250 ppi full-frame color-negative profile.
//! Work on unmodified samples before any display transform, crop or file publication.
const WIDTH: usize = 1775;
const HEIGHT: usize = 1196;
const BANDS: usize = 21;
const TOLERANCE: usize = 18;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    ClearBase,
    Start(usize),
    Framed {
        left: Option<usize>,
        right: Option<usize>,
    },
    Uncertain,
}

struct Column {
    bands: [u32; BANDS],
    level: u32,
    rgb: [u32; 3],
    orange: bool,
    base: bool,
    detail: bool,
}

// Sample the central 75% of the film height, clear of the long edges and sprockets.
// Median levels across bands reject scratches, isolated dust and local subject edges.
fn column(samples: &[u16], x: usize) -> Column {
    let mut rgb = [0u32; 3];
    let mut clipped = false;
    let bands = std::array::from_fn(|i| {
        let y = HEIGHT / 8 + (2 * i + 1) * (HEIGHT * 3 / 4) / (2 * BANDS);
        let mut sum = 0;
        for row in (y - 8..y + 8).step_by(2) {
            let at = (row * WIDTH + x) * 3;
            for c in 0..3 {
                let v = u32::from(samples[at + c]);
                clipped |= v == u32::from(u16::MAX);
                rgb[c] += v;
                sum += v;
            }
        }
        sum / 24
    });
    let mut sorted = bands;
    sorted.sort_unstable();
    let level = sorted[BANDS / 2];
    let spread = sorted[BANDS - 3] - sorted[2];
    let [red, green, blue] = rgb;
    // Restrict automatic leader steps to the bright, uniform orange base seen
    // on the bench. Empty air, a dense leader and neutral blank film are ambiguous.
    let orange = !clipped
        && red > green * 17 / 10
        && red < green * 32 / 10
        && green > blue * 13 / 10
        && green < blue * 26 / 10;
    Column {
        bands,
        level,
        orange,
        rgb: rgb.map(|sum| sum / (8 * BANDS as u32)),
        base: orange && (9000..=21000).contains(&level) && spread * 10 < level,
        detail: level > 200 && spread * 5 > level,
    }
}

fn base_count(columns: &[Column]) -> usize {
    columns.iter().filter(|c| c.base).count()
}

fn detailed(columns: &[Column]) -> bool {
    columns.iter().filter(|c| c.detail).count() * 3 > columns.len()
}

fn clear_base(columns: &[Column]) -> bool {
    let mid = &columns[WIDTH / 3..WIDTH * 2 / 3];
    let (low, high) = mid.iter().fold((u32::MAX, 0), |(lo, hi), c| {
        (lo.min(c.level), hi.max(c.level))
    });
    if base_count(columns) * 100 < WIDTH * 98
        || columns.iter().filter(|c| c.detail).count() >= 6
        || low <= 13000
        || high * 100 >= low * 115
        || columns.windows(4).any(|run| run.iter().all(|c| !c.base))
        || columns
            .windows(2)
            .any(|w| w[0].level.abs_diff(w[1].level) * 8 >= w[0].level)
        || columns
            .windows(9)
            .any(|w| w[0].level.abs_diff(w[8].level) * 8 >= w[0].level)
    {
        return false;
    }
    // A flat luminance profile can still contain full-height stripes of
    // different colors. Compare channel ratios across the central 96% of
    // observations so gradual achromatic illumination falloff is tolerated.
    for channel in 0..2 {
        let mut values: Vec<_> = columns
            .iter()
            .map(|column| (column.rgb[channel] * 256) / column.rgb[channel + 1].max(1))
            .collect();
        values.sort_unstable();
        let trim = WIDTH / 50;
        if values[WIDTH - 1 - trim] * 100 >= values[trim] * 115 {
            return false;
        }
    }
    true
}

// Require a drop across most of the sampled film height, even for an
// incomplete gap where the film base falls outside the measured window.
fn coherent(bright: &Column, dark: &Column) -> bool {
    bright
        .bands
        .iter()
        .zip(dark.bands)
        .filter(|(high, low)| **high * 5 > *low * 6)
        .count()
        >= 16
}

fn rising_edge(columns: &[Column], x: usize, dark: &Column) -> bool {
    let stop = (x + 24).min(WIDTH);
    let base = &columns[x + 2..stop];
    if base_count(base) * 2 < base.len() && x < WIDTH - 9 {
        return false;
    }
    // A single bright detector column or a clipped border cannot establish
    // an edge. Require two adjacent columns on the rising, orange side.
    let bright = &columns[x + 4];
    bright.orange
        && [columns.get(x + 3), columns.get(x + 5)]
            .into_iter()
            .flatten()
            .any(|c| c.orange && coherent(c, dark))
        && detailed(&columns[x.saturating_sub(100)..x - 4])
}

#[derive(Default)]
struct Edge {
    first: Option<usize>,
    position: Option<usize>,
    strength: u32,
}

impl Edge {
    fn record(&mut self, columns: &[Column], x: usize, strength: u32, falling: bool) -> bool {
        // Several overlapping eight-column comparisons see the same step.
        // Reject a separate edge even if the first one was stronger.
        if x.abs_diff(*self.first.get_or_insert(x)) > 24 {
            return false;
        }
        if strength > self.strength {
            self.strength = strength;
            // Locate the half-height crossing inside the comparison window.
            // Taking the first maximum would bias sharp steps by four columns.
            let midpoint = columns[x - 4].level + columns[x + 4].level;
            self.position = (x - 3..=x + 4).find(|&i| {
                let value = 2 * columns[i].level;
                if falling {
                    value <= midpoint
                } else {
                    value >= midpoint
                }
            });
        }
        true
    }
}

pub fn assess(width: u32, height: u32, rgb: &[u16]) -> Gate {
    if (width, height) != (WIDTH as u32, HEIGHT as u32) || rgb.len() != WIDTH * HEIGHT * 3 {
        return Gate::Uncertain;
    }
    let columns: Vec<_> = (0..WIDTH).map(|x| column(rgb, x)).collect();
    if clear_base(&columns) {
        return Gate::ClearBase;
    }
    let mut left = Edge::default();
    let mut right = Edge::default();
    for x in 4..WIDTH - 4 {
        let a = &columns[x - 4];
        let b = &columns[x + 4];
        let (brighter, darker, falling) = if a.level > b.level {
            (a, b, true)
        } else {
            (b, a, false)
        };
        let strength = brighter.level - darker.level;
        if strength * 5 < brighter.level || brighter.level < 7500 || !coherent(brighter, darker) {
            continue;
        }
        if falling {
            let base = &columns[x.saturating_sub(24)..x - 2];
            if base_count(base) * 2 >= base.len()
                && detailed(&columns[x + 4..(x + 100).min(WIDTH)])
                && !left.record(&columns, x, strength, true)
            {
                return Gate::Uncertain;
            }
        } else if rising_edge(&columns, x, darker) && !right.record(&columns, x, strength, false) {
            return Gate::Uncertain;
        }
    }
    let (left, right) = (left.position, right.position);
    if let Some(x) = left
        && x > TOLERANCE
    {
        if right.is_some()
            || x + 60 >= WIDTH
            || base_count(&columns[..x - 3]) * 10 < (x - 3) * 9
            || !detailed(&columns[x + 4..])
            || columns[x + 4..]
                .windows(10)
                .any(|gap| gap.iter().all(|c| c.base))
        {
            return Gate::Uncertain;
        }
        return Gate::Start(x);
    }
    if right.is_some_and(|x| x < WIDTH - TOLERANCE)
        || (left.is_none() && right.is_none())
        || base_count(&columns[TOLERANCE..WIDTH - TOLERANCE]) > 10
        || !detailed(&columns[30..WIDTH - 30])
    {
        return Gate::Uncertain;
    }
    Gate::Framed { left, right }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn gate(start: usize, end: usize) -> Vec<u16> {
        let mut pixels = [26_000, 11_000, 6_000].repeat(WIDTH * HEIGHT);
        for y in 0..HEIGHT {
            let row = &mut pixels[y * WIDTH * 3..(y + 1) * WIDTH * 3];
            for px in row[start * 3..end * 3].as_chunks_mut::<3>().0 {
                px.copy_from_slice(&[8000 + (y % 100) as u16 * 100, 3000, 2100]);
            }
        }
        pixels
    }
    fn detect(rgb: &[u16]) -> Gate {
        assess(WIDTH as u32, HEIGHT as u32, rgb)
    }

    fn set_columns(pixels: &mut [u16], start: usize, end: usize, color: [u16; 3]) {
        for row in pixels.as_chunks_mut::<{ WIDTH * 3 }>().0 {
            for px in row[start * 3..end * 3].as_chunks_mut::<3>().0 {
                px.copy_from_slice(&color);
            }
        }
    }

    #[test]
    fn rejects_full_height_color_and_brightness_changes_on_clear_film() {
        let mut pixels = gate(WIDTH, WIDTH);
        assert_eq!(detect(&pixels), Gate::ClearBase);
        set_columns(&mut pixels, 110, 500, [18000, 8000, 4000]);
        assert_eq!(detect(&pixels), Gate::Uncertain);
        // Same total RGB at every pixel. A change in film color alone is
        // evidence against an unexposed leader.
        set_columns(&mut pixels, 0, WIDTH / 2, [28700, 9300, 5000]);
        set_columns(&mut pixels, WIDTH / 2, WIDTH, [22000, 12900, 8100]);
        assert_eq!(detect(&pixels), Gate::Uncertain);
        // A periodic change is invisible to comparisons eight columns apart.
        for (i, pixel) in pixels.as_chunks_mut::<3>().0.iter_mut().enumerate() {
            pixel.copy_from_slice(if (i % WIDTH) % 8 < 4 {
                &[25500, 10500, 6000]
            } else {
                &[29100, 12000, 6900]
            });
        }
        assert_eq!(detect(&pixels), Gate::Uncertain);
        // A short, smooth border with no vertical detail can be an exposure.
        let mut pixels = gate(WIDTH, WIDTH);
        set_columns(&mut pixels, WIDTH - 20, WIDTH, [8000, 3000, 2100]);
        assert_eq!(detect(&pixels), Gate::Uncertain);
    }

    #[test]
    fn locates_the_midpoint_of_a_step_and_rejects_multiple_frames() {
        for x in [70, 313, 838, 1212] {
            assert_eq!(detect(&gate(x, WIDTH)), Gate::Start(x));
        }
        assert_eq!(
            detect(&gate(8, WIDTH - 8)),
            Gate::Framed {
                left: Some(8),
                right: Some(WIDTH - 8)
            }
        );
        assert_eq!(detect(&gate(80, 1400)), Gate::Uncertain);
        // An equally strong second step after a flat subject region has
        // no matching detailed rising edge. It is still a competing start.
        let mut two_starts = gate(700, WIDTH);
        set_columns(&mut two_starts, 950, 1100, [6000, 3000, 1900]);
        set_columns(&mut two_starts, 1100, 1140, [26000, 11000, 6000]);
        assert_eq!(detect(&two_starts), Gate::Uncertain);
        assert_eq!(detect(&gate(0, WIDTH)), Gate::Uncertain);
    }

    #[test]
    fn a_terminal_rise_requires_multiple_unclipped_color_columns() {
        let mut pixels = gate(0, WIDTH);
        set_columns(&mut pixels, WIDTH - 1, WIDTH, [26000, 11000, 6000]);
        assert_eq!(detect(&pixels), Gate::Uncertain);
        set_columns(&mut pixels, WIDTH - 2, WIDTH, [26000, 11000, 6000]);
        assert_eq!(
            detect(&pixels),
            Gate::Framed {
                left: None,
                right: Some(WIDTH - 2)
            }
        );
        for color in [[65535; 3], [65535, 30000, 16000], [22000; 3]] {
            set_columns(&mut pixels, WIDTH - 3, WIDTH, color);
            assert_eq!(detect(&pixels), Gate::Uncertain);
        }
    }

    #[test]
    fn rejects_unsupported_film_and_invalid_sample_counts() {
        for level in [65535, 65000, 0] {
            assert_eq!(detect(&vec![level; WIDTH * HEIGHT * 3]), Gate::Uncertain);
        }
        assert_eq!(detect(&[]), Gate::Uncertain);
        assert_eq!(assess(1, 1, &[1, 2, 3]), Gate::Uncertain);
    }
}
