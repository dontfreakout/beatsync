//! The round detector: finds when each sweep of a round arrived in the microphone
//! recording. Port of `apps/client/src/lib/delayMeasurement/detect.ts` (both apply ruling
//! R4: a fine window that reaches past the recording is not found). The only differences:
//! the lower end of the delay range is [`MIN_DELAY_MS`] (−20 ms; the web passes 0), and the
//! rate is a fixed 48 kHz.

use super::correlate::correlate;
use super::params::{
    Band, MAX_DELAY_MS, MAX_SPREAD_MS, MIN_DELAY_MS, MIN_FOUND, NOISE_HALF_MS, PEAK_TO_NOISE_MIN,
    SEARCH_HALF_MS,
};
use super::sweep::{make_sweep, make_sweep_quadrature};

pub struct RoundInput<'a> {
    pub recording: &'a [f32],
    pub start_ns: i64,
    pub band: Band,
    pub play_ns: [i64; 8],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rejection {
    NotFound,
    Spread,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RoundResult {
    Accepted {
        delay_ms: f64,
        spread_ms: f64,
        found: usize,
        delays_ms: Vec<f64>,
    },
    Rejected {
        reason: Rejection,
        found: usize,
    },
}

const SAMPLES_PER_NS: f64 = 48e-6;

fn ms_to_samples(ms: f64) -> i64 {
    (ms * 48.0).round() as i64
}

fn median(values: &[f64]) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let middle = sorted.len() / 2;
    if sorted.len() % 2 == 1 {
        sorted[middle]
    } else {
        (sorted[middle - 1] + sorted[middle]) / 2.0
    }
}

fn absolute(values: &[f64]) -> Vec<f64> {
    values.iter().map(|v| v.abs()).collect()
}

/// Coarse step: correlates the recording with the whole 8-sweep pattern over the allowed
/// delay range. Returns the delay in samples, or `None` when the peak does not stand out.
fn coarse_delay(input: &RoundInput, sweep: &[f32], play_index: &[f64; 8]) -> Option<i64> {
    let first = play_index[0];
    let offsets: Vec<usize> = play_index
        .iter()
        .map(|p| (p - first).round() as usize)
        .collect();
    let mut reference = vec![0.0f32; offsets[7] + sweep.len()];
    for &offset in &offsets {
        for (n, &v) in sweep.iter().enumerate() {
            reference[offset + n] += v;
        }
    }
    let min_lag = ms_to_samples(MIN_DELAY_MS);
    let max_lag = ms_to_samples(MAX_DELAY_MS);
    let magnitudes = absolute(&correlate(
        input.recording,
        &reference,
        first.round() as i64 + min_lag,
        (max_lag - min_lag + 1) as usize,
    ));
    let mut best = 0;
    for (k, m) in magnitudes.iter().enumerate() {
        if *m > magnitudes[best] {
            best = k;
        }
    }
    let ratio = magnitudes[best] / median(&magnitudes);
    (ratio >= PEAK_TO_NOISE_MIN).then_some(min_lag + best as i64)
}

/// Vertex offset, clamped to [-0.5, 0.5], of the parabola through three samples around a maximum.
fn parabola_offset(before: f64, peak: f64, after: f64) -> f64 {
    let curvature = before - 2.0 * peak + after;
    if curvature >= 0.0 || curvature.is_nan() {
        return 0.0;
    }
    (0.5 * (before - after) / curvature).clamp(-0.5, 0.5)
}

/// Fine step for one sweep, in the noise window around `center` (a recording index).
/// Returns the arrival as a fractional recording index, or `None` when the peak does not
/// stand out of the noise window or the window reaches past the recording (ruling R4).
fn arrival_index(
    recording: &[f32],
    sweep: &[f32],
    quadrature: &[f32],
    center: i64,
    search_half: i64,
    noise_half: i64,
) -> Option<f64> {
    let lag_start = center - noise_half;
    if lag_start < 0 || center + noise_half + sweep.len() as i64 > recording.len() as i64 {
        return None;
    }
    let lag_count = (2 * noise_half + 1) as usize;
    let in_phase = correlate(recording, sweep, lag_start, lag_count);
    let in_quadrature = correlate(recording, quadrature, lag_start, lag_count);

    let (lo, hi) = (
        (noise_half - search_half) as usize,
        (noise_half + search_half) as usize,
    );
    let peak = in_phase[lo..=hi].iter().fold(0.0f64, |m, v| m.max(v.abs()));
    // A NaN ratio (a silent window) is not found.
    let ratio = peak / median(&absolute(&in_phase));
    if ratio.is_nan() || ratio < PEAK_TO_NOISE_MIN {
        return None;
    }

    // The envelope does not oscillate at the carrier, so its maximum cannot jump to a
    // neighboring carrier lobe.
    let envelope = |k: usize| in_phase[k].hypot(in_quadrature[k]);
    let mut best = lo;
    for k in lo + 1..=hi {
        if envelope(k) > envelope(best) {
            best = k;
        }
    }
    Some(
        (lag_start + best as i64) as f64
            + parabola_offset(envelope(best - 1), envelope(best), envelope(best + 1)),
    )
}

/// Finds when each sweep of a round arrived and decides whether the round is trustworthy.
/// Delays are relative to each sweep's own play time.
pub fn detect_round(input: &RoundInput) -> RoundResult {
    let index_of = |t_ns: i64| (t_ns - input.start_ns) as f64 * SAMPLES_PER_NS;
    let play_index: [f64; 8] = std::array::from_fn(|i| index_of(input.play_ns[i]));
    let sweep = make_sweep(input.band);
    let Some(coarse) = coarse_delay(input, &sweep, &play_index) else {
        return RoundResult::Rejected {
            reason: Rejection::NotFound,
            found: 0,
        };
    };

    let quadrature = make_sweep_quadrature(input.band);
    let search_half = ms_to_samples(SEARCH_HALF_MS);
    let noise_half = ms_to_samples(NOISE_HALF_MS);
    let mut delays_ms = Vec::new();
    for &play in &play_index {
        let center = play.round() as i64 + coarse;
        if let Some(index) = arrival_index(
            input.recording,
            &sweep,
            &quadrature,
            center,
            search_half,
            noise_half,
        ) {
            delays_ms.push((index - play) / 48.0);
        }
    }

    let found = delays_ms.len();
    if found < MIN_FOUND {
        return RoundResult::Rejected {
            reason: Rejection::NotFound,
            found,
        };
    }
    let max = delays_ms.iter().copied().fold(f64::MIN, f64::max);
    let min = delays_ms.iter().copied().fold(f64::MAX, f64::min);
    let spread_ms = max - min;
    if spread_ms > MAX_SPREAD_MS {
        return RoundResult::Rejected {
            reason: Rejection::Spread,
            found,
        };
    }
    RoundResult::Accepted {
        delay_ms: median(&delays_ms),
        spread_ms,
        found,
        delays_ms,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::delay::params::LEAD_MS;
    use crate::delay::sweep::{make_gaps_ms, play_offsets_ms, round_duration_ms};
    use crate::delay::synth::{Extra, SweepTrain, mulberry32, render_round};
    use std::time::Instant;

    const START_NS: i64 = 123_456_789_012;
    const RATE: f64 = 48_000.0;

    struct Layout {
        band: Band,
        play_ns: [i64; 8],
        play_index: Vec<f64>,
        length: usize,
    }

    fn layout(band: Band) -> Layout {
        let gaps = make_gaps_ms(&mut mulberry32(1));
        let round_start = 321.0;
        let play_index: Vec<f64> = play_offsets_ms(&gaps)
            .iter()
            .map(|ms| round_start + ((LEAD_MS + ms) * RATE / 1000.0).round())
            .collect();
        let play_ns = std::array::from_fn(|i| START_NS + (play_index[i] / 48e-6).round() as i64);
        let length = 321 + (round_duration_ms(&gaps) * RATE / 1000.0).round() as usize;
        Layout {
            band,
            play_ns,
            play_index,
            length,
        }
    }

    fn train(l: &Layout, delay_ms: Vec<Option<f64>>) -> SweepTrain {
        SweepTrain {
            band: l.band,
            play_index: l.play_index.clone(),
            delay_ms,
            level: f64::from(l.band.level()),
        }
    }

    fn detect(l: &Layout, recording: &[f32]) -> RoundResult {
        detect_round(&RoundInput {
            recording,
            start_ns: START_NS,
            band: l.band,
            play_ns: l.play_ns,
        })
    }

    fn run(l: &Layout, delays: Vec<Option<f64>>, noise_rms: f64, extra: &[Extra]) -> RoundResult {
        let rec = render_round(l.length, &train(l, delays), noise_rms, extra);
        detect(l, &rec)
    }

    fn noise_of(l: &Layout) -> f64 {
        0.1 * f64::from(l.band.level())
    }

    fn all(d: f64) -> Vec<Option<f64>> {
        vec![Some(d); 8]
    }

    fn accepted(r: &RoundResult, delay: f64, tol: f64) -> (f64, usize, Vec<f64>) {
        match r {
            RoundResult::Accepted {
                delay_ms,
                spread_ms,
                found,
                delays_ms,
            } => {
                assert!(
                    (delay_ms - delay).abs() < tol,
                    "delay {delay_ms} vs {delay}"
                );
                (*spread_ms, *found, delays_ms.clone())
            }
            other => panic!("rejected: {other:?}"),
        }
    }

    #[test]
    fn finds_a_fractional_delay_of_the_near_ultrasonic_sweeps() {
        let l = layout(Band::NearUltrasonic);
        let r = run(&l, all(123.4567), noise_of(&l), &[]);
        let (spread, found, delays) = accepted(&r, 123.4567, 0.1);
        assert_eq!(found, 8);
        assert!(spread < 0.2);
        assert_eq!(delays.len(), 8);
        for d in delays {
            assert!((d - 123.4567).abs() < 0.1);
        }
    }

    #[test]
    fn finds_the_delay_of_the_audible_sweeps() {
        let l = layout(Band::Audible);
        accepted(&run(&l, all(250.0), noise_of(&l), &[]), 250.0, 0.1);
    }

    #[test]
    fn finds_delays_near_both_ends_of_the_range() {
        let l = layout(Band::NearUltrasonic);
        accepted(&run(&l, all(0.5), noise_of(&l), &[]), 0.5, 0.1);
        accepted(&run(&l, all(990.0), noise_of(&l), &[]), 990.0, 0.1);
    }

    #[test]
    fn a_negative_delay_is_found() {
        let l = layout(Band::NearUltrasonic);
        accepted(&run(&l, all(-15.0), noise_of(&l), &[]), -15.0, 0.1);
    }

    #[test]
    fn finds_the_delay_at_low_snr() {
        let l = layout(Band::NearUltrasonic);
        let noise = f64::from(l.band.level()) * 10f64.sqrt();
        accepted(&run(&l, all(210.3), noise, &[]), 210.3, 0.2);
    }

    #[test]
    fn is_not_disturbed_by_loud_music_below_the_sweep_band() {
        let l = layout(Band::NearUltrasonic);
        let extra: Vec<Extra> = [220.0, 440.0, 1000.0, 3000.0]
            .iter()
            .map(|&hz| Extra::Sine {
                hz,
                amplitude: 3.0 * 0.3,
            })
            .collect();
        accepted(&run(&l, all(345.67), noise_of(&l), &extra), 345.67, 0.1);
    }

    #[test]
    fn noise_only_is_not_found() {
        let l = layout(Band::NearUltrasonic);
        let r = run(&l, vec![None; 8], noise_of(&l), &[]);
        assert!(matches!(
            r,
            RoundResult::Rejected {
                reason: Rejection::NotFound,
                ..
            }
        ));
    }

    #[test]
    fn only_5_of_8_sweeps_is_not_found() {
        let l = layout(Band::NearUltrasonic);
        let d = [
            Some(150.0),
            None,
            Some(150.0),
            Some(150.0),
            None,
            Some(150.0),
            None,
            Some(150.0),
        ];
        let r = run(&l, d.to_vec(), noise_of(&l), &[]);
        assert_eq!(
            r,
            RoundResult::Rejected {
                reason: Rejection::NotFound,
                found: 5
            }
        );
    }

    #[test]
    fn sweeps_more_than_3_ms_apart_are_spread() {
        let l = layout(Band::NearUltrasonic);
        let d: Vec<Option<f64>> = [200.0, 200.0, 200.0, 200.0, 204.0, 204.0, 204.0, 204.0]
            .iter()
            .map(|&v| Some(v))
            .collect();
        let r = run(&l, d, noise_of(&l), &[]);
        assert_eq!(
            r,
            RoundResult::Rejected {
                reason: Rejection::Spread,
                found: 8
            }
        );
    }

    #[test]
    fn foreign_sweeps_with_other_gaps_are_never_taken_for_this_round() {
        let l = layout(Band::NearUltrasonic);
        let delay = 300.0;
        let mut ok = 0;
        for seed in 2..=21 {
            let foreign_start = l.play_index[0] + (delay + 137.0) * RATE / 1000.0;
            let gaps = make_gaps_ms(&mut mulberry32(seed));
            let play_index: Vec<f64> = play_offsets_ms(&gaps)
                .iter()
                .map(|ms| foreign_start + ms * RATE / 1000.0)
                .collect();
            let foreign = Extra::Sweeps(SweepTrain {
                band: l.band,
                play_index,
                delay_ms: vec![Some(0.0); 8],
                level: 0.3,
            });
            let r = run(&l, all(delay), noise_of(&l), &[foreign]);
            if let RoundResult::Accepted { delay_ms, .. } = r {
                ok += 1;
                assert!((delay_ms - delay).abs() < 0.1, "seed {seed}: {delay_ms}");
            }
        }
        eprintln!("foreign sweeps: {ok} of 20 accepted");
        assert!(ok >= 15, "{ok}");
    }

    #[test]
    fn a_sweep_cut_by_the_recording_end_is_not_found() {
        let l = layout(Band::NearUltrasonic);
        let delay = 150.0;
        let full = render_round(l.length, &train(&l, all(delay)), noise_of(&l), &[]);
        let arrival = l.play_index[7] + delay * RATE / 1000.0;
        let cut = (arrival + 3.0 * RATE / 1000.0).round() as usize;
        assert!(cut < full.len());
        match detect(&l, &full[..cut]) {
            RoundResult::Accepted {
                delay_ms,
                found,
                delays_ms,
                ..
            } => {
                assert_eq!(found, 7);
                assert_eq!(delays_ms.len(), 7);
                assert!((delay_ms - delay).abs() < 0.1);
            }
            other => panic!("rejected: {other:?}"),
        }
    }

    #[test]
    fn the_envelope_locates_fractional_delays_within_10_us() {
        let l = layout(Band::NearUltrasonic);
        let started = Instant::now();
        let mut worst: f64 = 0.0;
        for k in 0..12 {
            let d = 100.0 + f64::from(k) * 0.37;
            let r = run(&l, all(d), noise_of(&l), &[]);
            let (_, _, delays) = accepted(&r, d, 0.01);
            for v in delays {
                worst = worst.max((v - d).abs());
            }
        }
        eprintln!(
            "worst fractional error {worst:.5} ms, {:?}",
            started.elapsed()
        );
        assert!(worst < 0.01);
    }
}
