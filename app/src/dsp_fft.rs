//! Fixed-size iterative radix-2 complex FFT shared by the pre-model modules.
//!
//! Twiddles and the bit-reversal permutation are built once in [`Fft::new`];
//! the transform itself allocates nothing, takes no locks, does no I/O and is
//! deterministic for identical input. Work buffers belong to the caller, which
//! keeps the audio modules allocation-free after construction.

/// In-place forward FFT of a fixed power-of-two size.
pub struct Fft<const N: usize> {
    tw_re: [f32; N],
    tw_im: [f32; N],
    bitrev: [u16; N],
}

impl<const N: usize> Default for Fft<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> Fft<N> {
    /// Build twiddle and bit-reversal tables. Construction time only.
    pub fn new() -> Self {
        assert!(
            N >= 2 && N.is_power_of_two(),
            "FFT size must be a power of two"
        );
        assert!(N <= u16::MAX as usize, "FFT size exceeds the index table");
        let mut fft = Self {
            tw_re: [0.0; N],
            tw_im: [0.0; N],
            bitrev: [0; N],
        };
        let bits = N.trailing_zeros();
        for i in 0..N {
            fft.bitrev[i] = ((i as u32).reverse_bits() >> (32 - bits)) as u16;
            let angle = -2.0 * std::f32::consts::PI * i as f32 / N as f32;
            fft.tw_re[i] = angle.cos();
            fft.tw_im[i] = angle.sin();
        }
        fft
    }

    /// Forward transform in place. `re` and `im` are the caller's buffers.
    pub fn forward(&self, re: &mut [f32; N], im: &mut [f32; N]) {
        for i in 0..N {
            let j = self.bitrev[i] as usize;
            if j > i {
                re.swap(i, j);
                im.swap(i, j);
            }
        }
        let mut len = 2;
        while len <= N {
            let half = len / 2;
            let step = N / len;
            let mut start = 0;
            while start < N {
                for k in 0..half {
                    let wr = self.tw_re[k * step];
                    let wi = self.tw_im[k * step];
                    let a = start + k;
                    let b = a + half;
                    let tr = re[b] * wr - im[b] * wi;
                    let ti = re[b] * wi + im[b] * wr;
                    re[b] = re[a] - tr;
                    im[b] = im[a] - ti;
                    re[a] += tr;
                    im[a] += ti;
                }
                start += len;
            }
            len *= 2;
        }
    }
}

/// Power spectrum `|X[k]|^2` for `k` in `0..N/2` into a caller-owned half buffer.
pub fn power_spectrum<const N: usize>(re: &[f32; N], im: &[f32; N], power: &mut [f32]) {
    let half = N / 2;
    for k in 0..half {
        power[k] = re[k] * re[k] + im[k] * im[k];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fft_n<const N: usize>() -> Fft<N> {
        Fft::<N>::new()
    }

    #[test]
    fn impulse_gives_flat_spectrum() {
        let fft = fft_n::<64>();
        let mut re = [0.0f32; 64];
        let mut im = [0.0f32; 64];
        re[0] = 1.0;
        fft.forward(&mut re, &mut im);
        for k in 0..64 {
            assert!((re[k] - 1.0).abs() < 1e-5);
            assert!(im[k].abs() < 1e-5);
        }
    }

    #[test]
    fn dc_lands_in_bin_zero() {
        let fft = fft_n::<32>();
        let mut re = [0.5f32; 32];
        let mut im = [0.0f32; 32];
        fft.forward(&mut re, &mut im);
        assert!((re[0] - 16.0).abs() < 1e-4);
        for k in 1..32 {
            assert!(re[k].abs() < 1e-4 && im[k].abs() < 1e-4);
        }
    }

    #[test]
    fn sinusoid_peaks_in_its_bin_with_half_amplitude() {
        let n = 256usize;
        let fft = fft_n::<256>();
        let mut re = [0.0f32; 256];
        let mut im = [0.0f32; 256];
        let bin = 9usize;
        for i in 0..n {
            re[i] = (2.0 * std::f32::consts::PI * bin as f32 * i as f32 / n as f32).sin();
        }
        fft.forward(&mut re, &mut im);
        let mag = (re[bin] * re[bin] + im[bin] * im[bin]).sqrt();
        assert!((mag - 128.0).abs() < 0.05, "peak magnitude {mag}");
        for k in 1..n / 2 {
            if k != bin {
                let other = (re[k] * re[k] + im[k] * im[k]).sqrt();
                assert!(other < 0.01, "leak at bin {k}: {other}");
            }
        }
    }

    #[test]
    fn parseval_holds() {
        let fft = fft_n::<128>();
        let mut re = [0.0f32; 128];
        let mut im = [0.0f32; 128];
        let mut time_energy = 0.0f64;
        for i in 0..128 {
            let v = (i as f32 * 0.37).sin() * 0.4 + 0.1;
            re[i] = v;
            time_energy += (v as f64) * (v as f64);
        }
        fft.forward(&mut re, &mut im);
        let mut freq_energy = 0.0f64;
        for k in 0..128 {
            freq_energy += (re[k] as f64) * (re[k] as f64) + (im[k] as f64) * (im[k] as f64);
        }
        let ratio = freq_energy / (128.0 * time_energy);
        assert!((ratio - 1.0).abs() < 1e-4, "Parseval ratio {ratio}");
    }

    #[test]
    fn power_spectrum_matches_magnitudes() {
        let fft = fft_n::<64>();
        let mut re = [0.0f32; 64];
        let mut im = [0.0f32; 64];
        re[3] = 2.0;
        fft.forward(&mut re, &mut im);
        let mut power = [0.0f32; 32];
        power_spectrum(&re, &im, &mut power);
        for k in 0..32 {
            assert!((power[k] - (re[k] * re[k] + im[k] * im[k])).abs() < 1e-6);
        }
    }
}
