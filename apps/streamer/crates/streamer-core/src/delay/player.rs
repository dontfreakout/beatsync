//! The real-time side of the measurement: plays scheduled sweeps into the output mix.

use std::sync::{Arc, Mutex};

use super::params::{Band, SWEEP_COUNT};
use super::sweep::make_sweep;
use crate::audio::PlayoutShared;

const FRAMES_PER_MS: f64 = 48.0;
/// The largest absolute frame position [`SweepPlayer::add`] accepts (2^53).
const MAX_FRAME: f64 = 9_007_199_254_740_992.0;
/// Schedules the ring holds. The measurement task pushes one at a time.
const RING: usize = 4;

/// The sweeps of one round. Start times are CLOCK_MONOTONIC ns; the mixer converts them to
/// server time at render time.
#[derive(Clone, Copy, Debug)]
pub struct SweepSchedule {
    pub band: Band,
    pub starts_ns: [i64; SWEEP_COUNT],
}

/// The producer end of the schedule ring: `Some` replaces the schedule, `None` clears it.
/// Use it off the real-time thread only.
pub type SweepTx = Arc<Mutex<rtrb::Producer<Option<SweepSchedule>>>>;

/// A sweep that has started and plays to its end. Its start stays in CLOCK_MONOTONIC ns
/// and is converted at every call, like a scheduled one, so an offset change does not move
/// it against the output.
#[derive(Clone, Copy)]
struct Started {
    band: Band,
    start_ns: i64,
}

/// Adds scheduled sweeps to the output. Lives on the real-time thread.
pub struct SweepPlayer {
    rx: rtrb::Consumer<Option<SweepSchedule>>,
    /// Mono sweeps at their played level, per [`Band`] (see [`index`]).
    waves: [Box<[f32]>; 2],
    schedule: Option<SweepSchedule>,
    /// A sweep of an old schedule that was already playing when the schedule changed.
    finishing: Option<Started>,
}

fn index(band: Band) -> usize {
    match band {
        Band::NearUltrasonic => 0,
        Band::Audible => 1,
    }
}

fn wave(band: Band) -> Box<[f32]> {
    let level = band.level();
    make_sweep(band).into_iter().map(|s| s * level).collect()
}

impl SweepPlayer {
    /// Builds both waveforms. Call this off the real-time thread.
    pub fn new() -> (SweepPlayer, SweepTx) {
        let (tx, rx) = rtrb::RingBuffer::new(RING);
        let player = SweepPlayer {
            rx,
            waves: [wave(Band::NearUltrasonic), wave(Band::Audible)],
            schedule: None,
            finishing: None,
        };
        (player, Arc::new(Mutex::new(tx)))
    }

    /// The start frame of a sweep, `None` for a time that is not finite or absurd.
    fn start_frame(shared: &PlayoutShared, start_ns: i64) -> Option<i64> {
        let frame = (shared.mono_to_server_ms(start_ns) * FRAMES_PER_MS).round();
        (frame.is_finite() && frame.abs() <= MAX_FRAME).then_some(frame as i64)
    }

    fn mix(&self, stereo: &mut [f32], first: i64, band: Band, start: i64) {
        let wave = &self.waves[index(band)];
        let frames = (stereo.len() / 2) as i64;
        let from = start.max(first);
        let to = (start + wave.len() as i64).min(first + frames);
        for frame in from..to {
            let s = wave[(frame - start) as usize];
            let o = 2 * (frame - first) as usize;
            stereo[o] += s;
            stereo[o + 1] += s;
        }
    }

    /// Adds the scheduled sweeps that overlap `stereo`. Frame `i` is heard at
    /// `first_frame_server_ms + i / 48` ms. A sweep that starts in one call continues in the
    /// next. A new schedule replaces the old one and `None` clears it; a sweep that has
    /// started plays to its end. Real-time safe: no allocation, lock, log or panic.
    pub fn add(&mut self, stereo: &mut [f32], first_frame_server_ms: f64, shared: &PlayoutShared) {
        let frames = (stereo.len() / 2) as i64;
        let first = (first_frame_server_ms * FRAMES_PER_MS).round();
        let first = (first.is_finite() && first.abs() <= MAX_FRAME).then_some(first as i64);
        while let Ok(next) = self.rx.pop() {
            // Keep the sweep that is playing at the start of this call.
            if let (Some(old), Some(first)) = (self.schedule, first) {
                let len = self.waves[index(old.band)].len() as i64;
                let playing = old.starts_ns.into_iter().find(|&ns| {
                    Self::start_frame(shared, ns)
                        .is_some_and(|start| start < first && first < start + len)
                });
                if let Some(start_ns) = playing {
                    self.finishing = Some(Started {
                        band: old.band,
                        start_ns,
                    });
                }
            }
            self.schedule = next;
        }
        let Some(first) = first.filter(|_| frames > 0) else {
            return;
        };
        let finishing = self.finishing;
        if let Some(Started { band, start_ns }) = finishing {
            match Self::start_frame(shared, start_ns) {
                Some(start) => {
                    let len = self.waves[index(band)].len() as i64;
                    if start + len <= first + frames {
                        self.finishing = None;
                    }
                    self.mix(stereo, first, band, start);
                }
                None => self.finishing = None,
            }
        }
        if let Some(schedule) = self.schedule {
            for ns in schedule.starts_ns {
                // A sweep that is also the finishing one is already mixed above.
                let same = finishing.is_some_and(|f| f.band == schedule.band && f.start_ns == ns);
                if !same && let Some(start) = Self::start_frame(shared, ns) {
                    self.mix(stereo, first, schedule.band, start);
                }
            }
        }
    }
}
