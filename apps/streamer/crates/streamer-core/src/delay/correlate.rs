//! Cross-correlation by FFT.

use realfft::RealFftPlanner;

/// `out[k] = sum over n of signal[lag_start + k + n] * kernel[n]`, for `k` in `0..lag_count`.
/// The signal reads as 0 outside its bounds, so `lag_start` may be negative.
pub fn correlate(signal: &[f32], kernel: &[f32], lag_start: i64, lag_count: usize) -> Vec<f64> {
    if lag_count == 0 || kernel.is_empty() {
        return vec![0.0; lag_count];
    }
    let size = (lag_count + kernel.len()).next_power_of_two();
    let mut planner = RealFftPlanner::<f64>::new();
    let forward = planner.plan_fft_forward(size);
    let inverse = planner.plan_fft_inverse(size);

    // The signal segment that the lags touch: lag_start .. lag_start + lag_count + kernel.len() - 1.
    let mut seg = vec![0.0f64; size];
    let seg_len = (lag_count + kernel.len() - 1) as i64;
    let from = lag_start.max(0);
    let to = (lag_start + seg_len).min(signal.len() as i64);
    for i in from..to {
        seg[(i - lag_start) as usize] = f64::from(signal[i as usize]);
    }
    let mut ker = vec![0.0f64; size];
    for (dst, &v) in ker.iter_mut().zip(kernel) {
        *dst = f64::from(v);
    }

    let mut seg_spec = forward.make_output_vec();
    let mut ker_spec = forward.make_output_vec();
    forward
        .process(&mut seg, &mut seg_spec)
        .expect("FFT buffer sizes match");
    forward
        .process(&mut ker, &mut ker_spec)
        .expect("FFT buffer sizes match");

    // The segment spectrum times the conjugate of the kernel spectrum.
    for (a, b) in seg_spec.iter_mut().zip(&ker_spec) {
        *a *= b.conj();
    }
    // The inverse needs a real DC and Nyquist bin.
    seg_spec[0].im = 0.0;
    if let Some(last) = seg_spec.last_mut() {
        last.im = 0.0;
    }
    let mut out = inverse.make_output_vec();
    inverse
        .process(&mut seg_spec, &mut out)
        .expect("FFT buffer sizes match");
    let scale = 1.0 / size as f64;
    out.iter().take(lag_count).map(|v| v * scale).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::delay::params::Band;
    use crate::delay::sweep::make_sweep;

    /// A small deterministic PRNG, uniform in [-1, 1).
    fn noise(len: usize, mut state: u64) -> Vec<f32> {
        (0..len)
            .map(|_| {
                state = state
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                ((state >> 33) as f64 / (1u64 << 31) as f64 * 2.0 - 1.0) as f32
            })
            .collect()
    }

    #[test]
    fn matches_a_direct_correlation() {
        let signal = noise(5000, 1);
        let kernel = noise(300, 2);
        let (lag_start, lag_count) = (-50i64, 4900usize);
        let got = correlate(&signal, &kernel, lag_start, lag_count);
        assert_eq!(got.len(), lag_count);
        for (k, g) in got.iter().enumerate() {
            let mut want = 0.0f64;
            for (n, &kv) in kernel.iter().enumerate() {
                let idx = lag_start + k as i64 + n as i64;
                if idx >= 0 && (idx as usize) < signal.len() {
                    want += signal[idx as usize] as f64 * kv as f64;
                }
            }
            assert!((g - want).abs() < 1e-6, "lag {k}: {g} vs {want}");
        }
    }

    #[test]
    fn a_delayed_sweep_peaks_at_its_delay() {
        let sweep = make_sweep(Band::Audible);
        let mut signal = vec![0.0f32; 20000];
        for (i, v) in sweep.iter().enumerate() {
            signal[3000 + i] = *v;
        }
        let out = correlate(&signal, &sweep, 2000, 2000);
        let peak = out
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
            .unwrap()
            .0;
        assert_eq!(peak, 1000);
    }

    #[test]
    fn empty_inputs_give_zeros() {
        assert!(correlate(&[1.0], &[], 0, 3).iter().all(|&v| v == 0.0));
        assert!(correlate(&[1.0], &[1.0], 0, 0).is_empty());
    }
}
