//! Exact statistics of the original RGB16 samples, before any display or repair processing.
use scanner_interface::RawFrame;
use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
pub struct Measurements {
    pub pixels: usize,
    /// Red, green, and blue, in the order stored in the scan.
    pub channels: [Channel; 3],
}

/// Percentiles use the one-based nearest rank. For an even sample count,
/// the median is the lower of the two middle values.
#[derive(Clone, Debug, Serialize)]
pub struct Channel {
    pub min: u16,
    pub p01: u16,
    pub median: u16,
    pub p99: u16,
    pub max: u16,
    pub at_zero: usize,
    pub at_full: usize,
    pub distinct: usize,
}

/// Count each RGB sample once. The optional infrared plane is independent.
pub fn measure(frame: &RawFrame) -> Measurements {
    const LEVELS: usize = u16::MAX as usize + 1;
    let pixels = frame.samples().as_chunks::<3>().0;
    // Three full-resolution histograms use 1.5 MiB on 64-bit hosts, regardless of scan size.
    let mut bins: [Vec<usize>; 3] = std::array::from_fn(|_| vec![0; LEVELS]);
    for &[r, g, b] in pixels {
        bins[0][usize::from(r)] += 1;
        bins[1][usize::from(g)] += 1;
        bins[2][usize::from(b)] += 1;
    }
    Measurements {
        pixels: pixels.len(),
        channels: bins.map(|counts| summarize(&counts, pixels.len())),
    }
}

fn summarize(counts: &[usize], n: usize) -> Channel {
    // ceil(99 * n / 100) = n - floor(n / 100), without multiplication overflow.
    let ranks = [1, n.div_ceil(100), n.div_ceil(2), n - n / 100, n];
    let mut values = [0; 5];
    let mut next = 0;
    let mut cumulative = 0;
    let mut distinct = 0;
    for (level, &count) in counts.iter().enumerate() {
        if count == 0 {
            continue;
        }
        distinct += 1;
        cumulative += count;
        while next < ranks.len() && ranks[next] <= cumulative {
            values[next] = level as u16;
            next += 1;
        }
    }
    let [min, p01, median, p99, max] = values;
    Channel {
        min,
        p01,
        median,
        p99,
        max,
        at_zero: counts[0],
        at_full: counts[usize::from(u16::MAX)],
        distinct,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_endpoints_and_low_bits_per_channel_while_ignoring_infrared() {
        let frame = RawFrame::new(
            2,
            2,
            vec![0, 100, 65535, 20, 101, 65535, 32, 99, 65534, 0, 102, 65531],
        )
        .unwrap()
        .with_infrared(vec![65535, 0, 0, 0])
        .unwrap();
        let measurements = measure(&frame);
        assert_eq!(measurements.pixels, 4);
        let [red, green, blue] = measurements.channels;
        assert_eq!((red.min, red.median, red.max), (0, 0, 32));
        assert_eq!((red.at_zero, red.at_full, red.distinct), (2, 0, 3));
        assert_eq!((green.min, green.median, green.max), (99, 100, 102));
        assert_eq!((green.at_zero, green.at_full, green.distinct), (0, 0, 4));
        assert_eq!((blue.min, blue.median, blue.max), (65531, 65534, 65535));
        assert_eq!((blue.at_zero, blue.at_full, blue.distinct), (0, 2, 3));
    }

    #[test]
    fn nearest_ranks_cover_singletons_and_integer_percentile_boundaries() {
        for (n, expected) in [
            (1_u16, [0, 0, 0, 0, 0]),
            (100, [0, 0, 49, 98, 99]),
            (101, [0, 1, 50, 99, 100]),
        ] {
            let samples = (0..n).rev().flat_map(|value| [value; 3]).collect();
            let frame = RawFrame::new(u32::from(n), 1, samples).unwrap();
            for c in measure(&frame).channels {
                assert_eq!([c.min, c.p01, c.median, c.p99, c.max], expected);
                assert_eq!(c.distinct, usize::from(n));
            }
        }
    }
}
