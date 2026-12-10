//! Test helper: synthetic microphone recordings of a measurement round.
//! Sweeps are evaluated analytically, so a fractional delay is exact.

use super::params::{Band, SWEEP_MS};
use super::sweep::sweep_value;

const RATE: f64 = 48_000.0;

/// Deterministic PRNG with values in [0, 1).
pub(crate) fn mulberry32(seed: u32) -> impl FnMut() -> f64 {
    let mut a = seed;
    move || {
        a = a.wrapping_add(0x6d2b_79f5);
        let mut t = (a ^ (a >> 15)).wrapping_mul(1 | a);
        t = t.wrapping_add((t ^ (t >> 7)).wrapping_mul(61 | t)) ^ t;
        f64::from(t ^ (t >> 14)) / 4_294_967_296.0
    }
}

/// One standard normal sample (Box-Muller).
pub(crate) fn gaussian(random: &mut impl FnMut() -> f64) -> f64 {
    let mut u = 0.0;
    while u == 0.0 {
        u = random();
    }
    (-2.0 * u.ln()).sqrt() * (2.0 * std::f64::consts::PI * random()).cos()
}

/// A train of sweeps. Positions are fractional sample indexes of the recording.
#[derive(Clone)]
pub(crate) struct SweepTrain {
    pub band: Band,
    /// Index at which each sweep is played.
    pub play_index: Vec<f64>,
    /// Arrival delay of each sweep in ms; `None` leaves that sweep out.
    pub delay_ms: Vec<Option<f64>>,
    /// Peak amplitude.
    pub level: f64,
}

pub(crate) enum Extra {
    Sine { hz: f64, amplitude: f64 },
    Sweeps(SweepTrain),
}

pub(crate) fn add_sweeps(out: &mut [f64], train: &SweepTrain) {
    let sweep_frames = (SWEEP_MS * RATE / 1000.0).ceil() as i64 + 1;
    for (play, delay) in train.play_index.iter().zip(&train.delay_ms) {
        let Some(delay) = delay else { continue };
        let arrival = play + delay * RATE / 1000.0;
        let from = (arrival.ceil() as i64).max(0);
        let to = (arrival.floor() as i64 + sweep_frames + 1).min(out.len() as i64);
        for i in from..to {
            out[i as usize] += train.level * sweep_value(train.band, (i as f64 - arrival) / RATE);
        }
    }
}

/// A recording: the sweeps, optional extra signals and white noise (seed 1).
pub(crate) fn render_round(
    length: usize,
    train: &SweepTrain,
    noise_rms: f64,
    extra: &[Extra],
) -> Vec<f32> {
    let mut out = vec![0.0f64; length];
    add_sweeps(&mut out, train);
    for e in extra {
        match e {
            Extra::Sweeps(t) => add_sweeps(&mut out, t),
            Extra::Sine { hz, amplitude } => {
                let step = 2.0 * std::f64::consts::PI * hz / RATE;
                for (i, v) in out.iter_mut().enumerate() {
                    *v += amplitude * (step * i as f64).sin();
                }
            }
        }
    }
    if noise_rms > 0.0 {
        let mut random = mulberry32(1);
        for v in out.iter_mut() {
            *v += noise_rms * gaussian(&mut random);
        }
    }
    out.into_iter().map(|v| v as f32).collect()
}
