//! The round detector: finds when each sweep of a round first arrived in the microphone
//! recording.
//!
//! It differs from the web client's detector (`apps/client/src/lib/delayMeasurement/detect.ts`),
//! which takes the strongest arrival near a carrier-coherent match of the whole round. A real
//! room and a Bluetooth speaker break both assumptions (device test, 2026-12-10): the sweeps
//! of a round arrive up to 1 ms apart, so they do not add up coherently, and the direct sound
//! is followed within 10 ms by reflections that can be stronger. This detector uses only the
//! envelope of the matched filter, and it takes the first arrival:
//!
//! 1. Profile: the envelope of each sweep, blurred by [`EDGE_BLUR_MS`] and aligned on the play
//!    times; the median over the sweeps keeps only what repeats with this round's gaps.
//! 2. The first lag where the profile reaches [`EDGE_LEVEL`] of its maximum is the coarse
//!    first arrival; the profile must stand out of its own median ([`PROFILE_TO_NOISE_MIN`]).
//! 3. Per sweep: the first envelope peak after that lag, if it stands out of the noise just
//!    before the arrival ([`PEAK_TO_NOISE_MIN`]), where no echo of the sweep itself is, and is
//!    not much weaker than the profile there ([`PEAK_TO_PROFILE_MIN`]).

use super::correlate::correlate;
use super::params::{Band, MAX_DELAY_MS, MAX_SPREAD_MS, MIN_DELAY_MS, MIN_FOUND, SWEEP_COUNT};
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

/// Half width of the blur of the profile: sweeps that arrive this far apart still add up.
const EDGE_BLUR_MS: f64 = 2.0;
/// The first arrival is where the profile first reaches this part of its maximum. Lower than
/// a direct sound that is weaker than its reflections, higher than the sidelobes of a sweep.
const EDGE_LEVEL: f64 = 0.3;
/// Smallest ratio of the profile's maximum to its median.
const PROFILE_TO_NOISE_MIN: f64 = 3.0;
/// Smallest ratio of a sweep's peak to the noise before its arrival. The largest value of
/// noise alone in the arrival window is 2 to 4.5 times its median.
const PEAK_TO_NOISE_MIN: f64 = 5.0;
/// Smallest ratio of a sweep's peak to the profile at the first arrival: a sweep can fade to
/// half of the usual level, and a noise peak in the window of a lost sweep stays below it.
const PEAK_TO_PROFILE_MIN: f64 = 0.5;
/// Length of the noise window that ends at the coarse first arrival.
const NOISE_BEFORE_MS: f64 = 20.0;
/// A sweep's own first arrival is where its envelope first reaches this part of its maximum
/// in the arrival window.
const SWEEP_EDGE_LEVEL: f64 = 0.5;
/// Envelope lags before [`MIN_DELAY_MS`]: room for the blur and the noise window.
const LEAD_IN_MS: f64 = 30.0;
/// Envelope lags after [`MAX_DELAY_MS`]: room for the arrival window.
const LEAD_OUT_MS: f64 = 30.0;

const SAMPLES_PER_NS: f64 = 48e-6;

fn ms_to_samples(ms: f64) -> i64 {
    (ms * 48.0).round() as i64
}

fn median(values: &mut [f64]) -> f64 {
    values.sort_by(f64::total_cmp);
    let middle = values.len() / 2;
    if values.len() % 2 == 1 {
        values[middle]
    } else {
        (values[middle - 1] + values[middle]) / 2.0
    }
}

/// Vertex offset, clamped to [-0.5, 0.5], of the parabola through three samples around a maximum.
fn parabola_offset(before: f64, peak: f64, after: f64) -> f64 {
    let curvature = before - 2.0 * peak + after;
    if curvature >= 0.0 || curvature.is_nan() {
        return 0.0;
    }
    (0.5 * (before - after) / curvature).clamp(-0.5, 0.5)
}

/// `out[i]` is the maximum of `values[i - half ..= i + half]` (shorter at the ends).
fn sliding_max(values: &[f64], half: usize) -> Vec<f64> {
    let mut out = Vec::with_capacity(values.len());
    // Indices of a decreasing run of values; the front is the maximum of the window.
    let mut run: std::collections::VecDeque<usize> = std::collections::VecDeque::new();
    let mut next = 0;
    for i in 0..values.len() {
        let end = (i + half + 1).min(values.len());
        while next < end {
            while run.back().is_some_and(|&b| values[b] <= values[next]) {
                run.pop_back();
            }
            run.push_back(next);
            next += 1;
        }
        while run.front().is_some_and(|&f| f + half < i) {
            run.pop_front();
        }
        out.push(run.front().map_or(0.0, |&f| values[f]));
    }
    out
}

/// The envelopes of the sweeps on a common lag grid: lag index `j` of sweep `k` is the
/// recording index `origin[k] + j`.
struct Envelopes {
    /// Envelope of the matched filter from the first sweep's first lag on.
    all: Vec<f64>,
    /// Index into `all` of lag index 0, per sweep.
    start: [usize; SWEEP_COUNT],
    /// Recording index of lag index 0, per sweep.
    origin: [i64; SWEEP_COUNT],
    /// Lag indices `0..valid[k]` read only recorded samples (ruling R4: zero padding after
    /// the recording is not noise).
    valid: [usize; SWEEP_COUNT],
    lags: usize,
}

impl Envelopes {
    fn new(input: &RoundInput, play_index: &[f64; SWEEP_COUNT]) -> Self {
        let sweep = make_sweep(input.band);
        let quadrature = make_sweep_quadrature(input.band);
        let first_lag = ms_to_samples(MIN_DELAY_MS - LEAD_IN_MS);
        let lags = (ms_to_samples(MAX_DELAY_MS + LEAD_OUT_MS) - first_lag) as usize;
        let origin: [i64; SWEEP_COUNT] =
            std::array::from_fn(|k| play_index[k].round() as i64 + first_lag);
        let base = origin.iter().copied().min().unwrap_or(0);
        let span = (origin.iter().copied().max().unwrap_or(0) - base) as usize + lags;
        let in_phase = correlate(input.recording, &sweep, base, span);
        let in_quadrature = correlate(input.recording, &quadrature, base, span);
        let all = in_phase
            .iter()
            .zip(&in_quadrature)
            .map(|(i, q)| i.hypot(*q))
            .collect();
        let last_full = input.recording.len() as i64 - sweep.len() as i64;
        Self {
            all,
            start: std::array::from_fn(|k| (origin[k] - base) as usize),
            origin,
            valid: std::array::from_fn(|k| {
                if origin[k] < 0 {
                    0
                } else {
                    (last_full - origin[k] + 1).clamp(0, lags as i64) as usize
                }
            }),
            lags,
        }
    }

    fn of(&self, k: usize) -> &[f64] {
        &self.all[self.start[k]..self.start[k] + self.lags]
    }
}

/// The blurred envelopes' median over the sweeps, per lag index; 0 where fewer than
/// [`MIN_FOUND`] sweeps have recorded samples.
fn profile(envelopes: &Envelopes, blur: usize) -> Vec<f64> {
    let blurred: Vec<Vec<f64>> = (0..SWEEP_COUNT)
        .map(|k| sliding_max(envelopes.of(k), blur))
        .collect();
    let mut values = [0.0f64; SWEEP_COUNT];
    (0..envelopes.lags)
        .map(|j| {
            let mut n = 0;
            for k in 0..SWEEP_COUNT {
                if j + blur < envelopes.valid[k] {
                    values[n] = blurred[k][j];
                    n += 1;
                }
            }
            if n < MIN_FOUND {
                0.0
            } else {
                median(&mut values[..n])
            }
        })
        .collect()
}

/// The first arrival of one sweep in `window` (lag indices), as a fractional lag index; `None`
/// when its peak is below `least`, does not stand out of the noise in `noise`, or the windows
/// are not recorded.
fn sweep_arrival(
    envelope: &[f64],
    valid: usize,
    noise: std::ops::Range<usize>,
    window: std::ops::Range<usize>,
    least: f64,
) -> Option<f64> {
    if window.end + 1 >= valid || window.start == 0 {
        return None;
    }
    let peak = envelope[window.clone()]
        .iter()
        .copied()
        .fold(0.0f64, f64::max);
    let mut before = envelope[noise].to_vec();
    let ratio = peak / median(&mut before);
    // A NaN ratio (a silent window) is not found.
    if ratio.is_nan() || ratio < PEAK_TO_NOISE_MIN || peak < least {
        return None;
    }
    let mut at = window
        .clone()
        .find(|&j| envelope[j] >= SWEEP_EDGE_LEVEL * peak)?;
    while at + 1 < window.end && envelope[at + 1] > envelope[at] {
        at += 1;
    }
    Some(at as f64 + parabola_offset(envelope[at - 1], envelope[at], envelope[at + 1]))
}

/// Finds when each sweep of a round first arrived and decides whether the round is
/// trustworthy. Delays are relative to each sweep's own play time.
pub fn detect_round(input: &RoundInput) -> RoundResult {
    let not_found = |found| RoundResult::Rejected {
        reason: Rejection::NotFound,
        found,
    };
    let index_of = |t_ns: i64| (t_ns - input.start_ns) as f64 * SAMPLES_PER_NS;
    let play_index: [f64; SWEEP_COUNT] = std::array::from_fn(|i| index_of(input.play_ns[i]));
    let envelopes = Envelopes::new(input, &play_index);
    let blur = ms_to_samples(EDGE_BLUR_MS) as usize;
    let profile = profile(&envelopes, blur);

    // The blur moves an arrival's edge `blur` lags earlier, so the search starts that much
    // before the lowest delay.
    let search = ms_to_samples(LEAD_IN_MS) as usize - blur
        ..(ms_to_samples(MAX_DELAY_MS - MIN_DELAY_MS + LEAD_IN_MS) as usize + 1).min(profile.len());
    let mut sorted: Vec<f64> = profile.iter().copied().filter(|v| *v > 0.0).collect();
    if sorted.is_empty() {
        return not_found(0);
    }
    let noise = median(&mut sorted);
    let top = profile[search.clone()]
        .iter()
        .copied()
        .fold(0.0f64, f64::max);
    if top < PROFILE_TO_NOISE_MIN * noise {
        return not_found(0);
    }
    let level = (EDGE_LEVEL * top).max(PROFILE_TO_NOISE_MIN * noise);
    let Some(edge) = search.clone().find(|&j| profile[j] >= level) else {
        return not_found(0);
    };
    // A profile that is already high at the first lag belongs to an arrival before the range.
    if edge == search.start {
        return not_found(0);
    }

    // The first arrival is about `blur` after the edge; sweeps up to the largest spread apart
    // must still be inside the window, so that a round of two groups is "spread", not "found".
    let window = edge..edge + 2 * blur + ms_to_samples(MAX_SPREAD_MS + 1.0) as usize;
    let noise_window = edge - ms_to_samples(NOISE_BEFORE_MS) as usize..edge;
    let at_arrival = profile[edge..=edge + 2 * blur]
        .iter()
        .copied()
        .fold(0.0f64, f64::max);
    let mut delays_ms = Vec::new();
    for k in 0..SWEEP_COUNT {
        if let Some(index) = sweep_arrival(
            envelopes.of(k),
            envelopes.valid[k],
            noise_window.clone(),
            window.clone(),
            PEAK_TO_PROFILE_MIN * at_arrival,
        ) {
            delays_ms.push((envelopes.origin[k] as f64 + index - play_index[k]) / 48.0);
        }
    }

    let found = delays_ms.len();
    if found < MIN_FOUND {
        return not_found(found);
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
    let mut sorted = delays_ms.clone();
    RoundResult::Accepted {
        delay_ms: median(&mut sorted),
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

    /// A copy of the round's own sweeps at another delay and level: a reflection, or the
    /// direct sound when the round itself is the reflection.
    fn copy_at(l: &Layout, delay_ms: f64, level: f64) -> Extra {
        Extra::Sweeps(SweepTrain {
            band: l.band,
            play_index: l.play_index.clone(),
            delay_ms: vec![Some(delay_ms); 8],
            level,
        })
    }

    // Device test 2026-12-10 (Bluetooth speaker in an office): the direct sound came 9.7 ms
    // before a reflection that was 1.6 times stronger, and more reflections followed.
    #[test]
    fn the_first_arrival_is_taken_when_reflections_are_stronger() {
        for band in [Band::NearUltrasonic, Band::Audible] {
            let l = layout(band);
            let level = f64::from(band.level());
            let echoes = [
                copy_at(&l, 141.6, 0.6 * level),
                copy_at(&l, 149.7, 1.6 * level),
                copy_at(&l, 154.2, level),
                copy_at(&l, 163.0, 0.7 * level),
            ];
            let r = run(&l, all(140.0), noise_of(&l), &echoes);
            let (spread, found, _) = accepted(&r, 140.0, 0.1);
            assert_eq!(found, 8, "{band:?}");
            assert!(spread < 0.3, "{band:?}: {spread}");
        }
    }

    // The same test: the sweeps of a round arrived up to 1 ms apart, far more than one cycle
    // of the carrier, so the round does not add up coherently.
    #[test]
    fn sweeps_that_arrive_a_millisecond_apart_are_found() {
        let l = layout(Band::NearUltrasonic);
        let jitter = [0.0, 0.43, -0.31, 0.52, -0.47, 0.18, -0.09, 0.37];
        let delays: Vec<Option<f64>> = jitter.iter().map(|j| Some(75.0 + j)).collect();
        let r = run(&l, delays, noise_of(&l), &[copy_at(&l, 84.7, 0.48)]);
        let (spread, found, delays) = accepted(&r, 75.1, 0.25);
        assert_eq!(found, 8);
        assert!((spread - 0.99).abs() < 0.05, "{spread}");
        for (d, j) in delays.iter().zip(jitter) {
            assert!((d - (75.0 + j)).abs() < 0.05, "{d} vs {}", 75.0 + j);
        }
    }

    #[test]
    fn an_arrival_before_the_range_is_not_found() {
        let l = layout(Band::NearUltrasonic);
        let r = run(&l, all(MIN_DELAY_MS - 1.0), noise_of(&l), &[]);
        assert!(
            matches!(
                r,
                RoundResult::Rejected {
                    reason: Rejection::NotFound,
                    ..
                }
            ),
            "{r:?}"
        );
        accepted(
            &run(&l, all(MIN_DELAY_MS + 1.0), noise_of(&l), &[]),
            MIN_DELAY_MS + 1.0,
            0.1,
        );
    }

    #[test]
    fn a_sweep_cut_by_the_recording_end_is_not_found() {
        let l = layout(Band::NearUltrasonic);
        let delay = 150.0;
        let full = render_round(l.length, &train(&l, all(delay)), noise_of(&l), &[]);
        let arrival = l.play_index[7] + delay * RATE / 1000.0;
        // 45 of the sweep's 50 ms are recorded: its peak is nearly full, so only the rule
        // "a window that reaches past the recording is not found" rejects it.
        let cut = (arrival + 45.0 * RATE / 1000.0).round() as usize;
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
