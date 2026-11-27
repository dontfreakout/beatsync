//! The measurement sweep.

use super::params::{
    Band, FADE_MS, GAP_MAX_MS, GAP_MIN_MS, LEAD_MS, MAX_DELAY_MS, SWEEP_COUNT, SWEEP_MS, TAIL_MS,
};
use crate::frame::SAMPLE_RATE;

/// Raised-cosine fade envelope times `wave` of the chirp phase. 0 outside [0, SWEEP_MS).
fn chirp(band: Band, t_sec: f64, wave: fn(f64) -> f64) -> f64 {
    let duration = SWEEP_MS / 1000.0;
    if !(0.0..duration).contains(&t_sec) {
        return 0.0;
    }
    let fade = FADE_MS / 1000.0;
    let (f0, f1) = (band.start_hz(), band.end_hz());
    let phase =
        2.0 * std::f64::consts::PI * (f0 * t_sec + (f1 - f0) * t_sec * t_sec / (2.0 * duration));
    let envelope = if t_sec < fade {
        0.5 * (1.0 - (std::f64::consts::PI * t_sec / fade).cos())
    } else if t_sec > duration - fade {
        0.5 * (1.0 - (std::f64::consts::PI * (duration - t_sec) / fade).cos())
    } else {
        1.0
    };
    envelope * wave(phase)
}

fn sample(band: Band, wave: fn(f64) -> f64) -> Vec<f32> {
    let rate = f64::from(SAMPLE_RATE);
    let len = (SWEEP_MS * rate / 1000.0).round() as usize;
    (0..len)
        .map(|i| chirp(band, i as f64 / rate, wave) as f32)
        .collect()
}

/// Unit-amplitude linear chirp with raised-cosine fades. 0 outside [0, 50 ms).
pub fn sweep_value(band: Band, t_sec: f64) -> f64 {
    chirp(band, t_sec, f64::sin)
}

/// The quadrature of the sweep: the same envelope with cos instead of sin of the phase.
pub fn sweep_quadrature_value(band: Band, t_sec: f64) -> f64 {
    chirp(band, t_sec, f64::cos)
}

/// The sweep at 48 kHz, unit amplitude (2400 samples).
pub fn make_sweep(band: Band) -> Vec<f32> {
    sample(band, f64::sin)
}

/// The quadrature sweep at 48 kHz, unit amplitude (2400 samples).
pub fn make_sweep_quadrature(band: Band) -> Vec<f32> {
    sample(band, f64::cos)
}

/// The gaps between sweep starts: one fewer than the sweeps. Calls `random` once per gap.
pub fn make_gaps_ms(random: &mut impl FnMut() -> f64) -> [f64; SWEEP_COUNT - 1] {
    std::array::from_fn(|_| GAP_MIN_MS + (GAP_MAX_MS - GAP_MIN_MS) * random())
}

/// Start time of each sweep, relative to the first sweep.
pub fn play_offsets_ms(gaps: &[f64; SWEEP_COUNT - 1]) -> [f64; SWEEP_COUNT] {
    let mut offsets = [0.0; SWEEP_COUNT];
    for (i, gap) in gaps.iter().enumerate() {
        offsets[i + 1] = offsets[i] + gap;
    }
    offsets
}

/// Capture length of one round: lead, all gaps, one sweep, the longest delay and the tail.
pub fn round_duration_ms(gaps: &[f64; SWEEP_COUNT - 1]) -> f64 {
    LEAD_MS + gaps.iter().sum::<f64>() + SWEEP_MS + MAX_DELAY_MS + TAIL_MS
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::delay::params::Band;

    fn max_abs(band: Band, from_ms: f64, to_ms: f64) -> f64 {
        (0..2400)
            .map(|i| (i as f64 / 48000.0, i as f64 / 48000.0 * 1000.0))
            .filter(|&(_, ms)| ms >= from_ms && ms < to_ms)
            .map(|(t, _)| sweep_value(band, t).abs())
            .fold(0.0, f64::max)
    }

    fn zero_crossings(samples: &[f32], from_ms: f64, to_ms: f64) -> i64 {
        let from = (from_ms * 48.0).round() as usize;
        let to = (to_ms * 48.0).round() as usize;
        (from + 1..to)
            .filter(|&i| (samples[i - 1] < 0.0) != (samples[i] < 0.0))
            .count() as i64
    }

    #[test]
    fn sweep_is_silent_outside_its_50_ms_and_starts_at_0() {
        for t in [-0.001, 0.05, 0.051] {
            assert_eq!(sweep_value(Band::NearUltrasonic, t), 0.0);
            assert_eq!(sweep_quadrature_value(Band::NearUltrasonic, t), 0.0);
        }
        assert_eq!(sweep_value(Band::NearUltrasonic, 0.0), 0.0);
        assert!(make_sweep(Band::NearUltrasonic)[0].abs() < 1e-9);
    }

    #[test]
    fn sweep_has_2400_samples() {
        assert_eq!(make_sweep(Band::Audible).len(), 2400);
        assert_eq!(make_sweep_quadrature(Band::Audible).len(), 2400);
    }

    #[test]
    fn quadrature_has_the_same_envelope_and_the_cos_phase() {
        let t = 0.02;
        for band in [Band::NearUltrasonic, Band::Audible] {
            let s = sweep_value(band, t);
            let c = sweep_quadrature_value(band, t);
            assert!((s * s + c * c - 1.0).abs() < 1e-9);
        }
        let fade_at_1_ms = 0.5 * (1.0 - (std::f64::consts::PI * 0.2).cos());
        let s = sweep_value(Band::Audible, 0.001);
        let c = sweep_quadrature_value(Band::Audible, 0.001);
        assert!((s * s + c * c - fade_at_1_ms * fade_at_1_ms).abs() < 1e-9);
        let phase = 2.0 * std::f64::consts::PI * (17000.0 * t + 3000.0 * t * t / (2.0 * 0.05));
        assert!((sweep_quadrature_value(Band::NearUltrasonic, t) - phase.cos()).abs() < 1e-9);
        assert!(
            (make_sweep_quadrature(Band::NearUltrasonic)[960] as f64 - phase.cos()).abs() < 1e-6
        );
    }

    #[test]
    fn sweep_fades_in_over_5_ms() {
        assert!(max_abs(Band::NearUltrasonic, 0.0, 1.0) < 0.1);
        assert!(max_abs(Band::NearUltrasonic, 10.0, 20.0) > 0.99);
    }

    #[test]
    fn sweep_rises_through_its_band() {
        let near = zero_crossings(&make_sweep(Band::NearUltrasonic), 10.0, 20.0);
        assert!((near - 358).abs() <= 3, "near {near}");
        let audible = zero_crossings(&make_sweep(Band::Audible), 10.0, 20.0);
        assert!((audible - 62).abs() <= 3, "audible {audible}");
    }

    #[test]
    fn gaps_are_7_values_in_350_to_550_ms() {
        let mut calls = 0;
        let gaps = make_gaps_ms(&mut || {
            calls += 1;
            0.0
        });
        assert_eq!(calls, 7);
        assert_eq!(gaps, [350.0; 7]);
        for gap in make_gaps_ms(&mut || 0.999999) {
            assert!(gap < 550.0 && gap > 549.9);
        }
    }

    #[test]
    fn offsets_start_at_0_and_add_the_gaps() {
        assert_eq!(
            play_offsets_ms(&[350.0, 400.0, 450.0, 500.0, 550.0, 350.0, 400.0]),
            [0.0, 350.0, 750.0, 1200.0, 1700.0, 2250.0, 2600.0, 3000.0]
        );
    }

    #[test]
    fn round_duration_sums_the_parts() {
        assert_eq!(
            round_duration_ms(&[350.0, 400.0, 450.0, 500.0, 550.0, 350.0, 400.0]),
            300.0 + 3000.0 + 50.0 + 1000.0 + 100.0
        );
    }
}
