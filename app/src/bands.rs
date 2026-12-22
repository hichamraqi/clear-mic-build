//! Shared 64-band log grid, 40 Hz to 8 kHz. Modules A and B must use these edges, not their own.
pub const BAND_COUNT: usize = 64;
pub const LOW_HZ: f32 = 40.0;
pub const HIGH_HZ: f32 = 8000.0;
pub const SAMPLE_RATE: f32 = 48_000.0;

/// Lower edge of band `index`; band `index` spans `edge_hz(index)..edge_hz(index + 1)`.
pub fn edge_hz(index: usize) -> f32 {
    LOW_HZ * (HIGH_HZ / LOW_HZ).powf(index as f32 / BAND_COUNT as f32)
}

pub fn centre_hz(band: usize) -> f32 {
    (edge_hz(band) * edge_hz(band + 1)).sqrt()
}

/// Nearest band centre to a frequency: A maps each notch to this band.
pub fn band_of_hz(hz: f32) -> usize {
    let mut best = 0;
    let mut distance = f32::MAX;
    for band in 0..BAND_COUNT {
        let d = (centre_hz(band) - hz).abs();
        if d < distance {
            distance = d;
            best = band;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edges_are_ordered_and_cover_the_grid() {
        assert!((edge_hz(0) - LOW_HZ).abs() < 1e-3);
        assert!((edge_hz(BAND_COUNT) - HIGH_HZ).abs() < 0.01);
        for band in 0..BAND_COUNT {
            assert!(edge_hz(band + 1) > edge_hz(band));
            assert!(centre_hz(band) > edge_hz(band) && centre_hz(band) < edge_hz(band + 1));
        }
    }

    #[test]
    fn band_of_hz_picks_the_nearest_centre() {
        assert_eq!(band_of_hz(46.9), 1);
        assert_eq!(band_of_hz(8000.0), BAND_COUNT - 1);
        assert!(centre_hz(band_of_hz(1000.0)) > 900.0 && centre_hz(band_of_hz(1000.0)) < 1100.0);
    }
}
