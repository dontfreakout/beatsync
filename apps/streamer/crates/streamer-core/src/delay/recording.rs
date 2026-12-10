//! Microphone recording: places captured chunks by their stamps.

use crate::audio::CapturedChunk;

const SAMPLES_PER_NS: f64 = 48e-6;
/// The longest recording: 30 s. A round lasts less than 5 s, so a chunk that reaches past
/// this carries a garbage stamp.
const MAX_SAMPLES: usize = 30 * 48_000;

/// Mono samples at 48 kHz from the first chunk's stamp, at most 30 s. Gaps stay zero.
#[derive(Default)]
pub struct MicRecording {
    start_ns: Option<i64>,
    samples: Vec<f32>,
    /// A chunk past [`MAX_SAMPLES`] was logged.
    far_logged: bool,
}

impl MicRecording {
    pub fn new() -> Self {
        Self::default()
    }

    /// Mean of L and R, placed at `round((stamp - start) * 48e-6)`. Frames before the
    /// start are dropped, and so is a chunk that would reach past 30 s (logged once).
    pub fn push(&mut self, chunk: &CapturedChunk) {
        let start_ns = *self.start_ns.get_or_insert(chunk.mono_ns_first_frame);
        let after_ns = chunk.mono_ns_first_frame.saturating_sub(start_ns);
        let at = (after_ns as f64 * SAMPLES_PER_NS).round() as i64;
        let frames = chunk.frames.min(chunk.samples.len() / 2);
        let skip = (-at).max(0) as usize;
        if skip >= frames {
            return;
        }
        let first = (at + skip as i64) as usize;
        let end = first + (frames - skip);
        if end > MAX_SAMPLES {
            if !self.far_logged {
                self.far_logged = true;
                eprintln!(
                    "streamer: dropped a microphone chunk stamped {:.1} s after the recording \
                     start",
                    after_ns as f64 / 1e9
                );
            }
            return;
        }
        if self.samples.len() < end {
            self.samples.resize(end, 0.0);
        }
        for (i, dst) in self.samples[first..end].iter_mut().enumerate() {
            let f = skip + i;
            *dst = 0.5 * (chunk.samples[2 * f] + chunk.samples[2 * f + 1]);
        }
    }

    pub fn start_ns(&self) -> Option<i64> {
        self.start_ns
    }

    pub fn samples(&self) -> &[f32] {
        &self.samples
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::CHUNK_MAX_FRAMES;

    fn chunk(ns: i64, frames: usize, value: impl Fn(usize) -> (f32, f32)) -> CapturedChunk {
        let mut samples = [0.0f32; CHUNK_MAX_FRAMES * 2];
        for f in 0..frames {
            let (l, r) = value(f);
            samples[2 * f] = l;
            samples[2 * f + 1] = r;
        }
        CapturedChunk {
            mono_ns_first_frame: ns,
            frames,
            samples,
            lost_frames: 0,
        }
    }

    fn ns_of(frames: usize) -> i64 {
        (frames as f64 / 48e-6).round() as i64
    }

    #[test]
    fn chunks_are_placed_by_their_stamps() {
        let base = 7_000_000_000;
        let mut rec = MicRecording::new();
        rec.push(&chunk(base, 1024, |_| (1.0, 1.0)));
        rec.push(&chunk(base + ns_of(1024 + 256), 1024, |_| (2.0, 2.0)));
        assert_eq!(rec.start_ns(), Some(base));
        let s = rec.samples();
        assert_eq!(s.len(), 1024 + 256 + 1024);
        assert_eq!(s[1023], 1.0);
        assert!(s[1024..1280].iter().all(|&v| v == 0.0));
        assert_eq!(s[1280], 2.0);
    }

    #[test]
    fn a_chunk_far_ahead_is_dropped() {
        // A garbage stamp must not grow the recording beyond 30 s (an hour would ask for
        // 690 MB and abort the app).
        let base = 7_000_000_000;
        let mut rec = MicRecording::new();
        rec.push(&chunk(base, 1024, |_| (1.0, 1.0)));
        rec.push(&chunk(base + ns_of(30 * 48_000), 1024, |_| (2.0, 2.0)));
        assert_eq!(rec.samples().len(), 1024, "a chunk past 30 s is dropped");
        rec.push(&chunk(base + 3_600_000_000_000, 1024, |_| (2.0, 2.0)));
        assert_eq!(
            rec.samples().len(),
            1024,
            "a chunk an hour later is dropped"
        );
        // The recording goes on.
        rec.push(&chunk(base + ns_of(2048), 1024, |_| (3.0, 3.0)));
        assert_eq!(rec.samples().len(), 3072);
        assert_eq!(rec.samples()[2048], 3.0);
    }

    #[test]
    fn channels_are_averaged() {
        let mut rec = MicRecording::new();
        rec.push(&chunk(100, 4, |f| (f as f32, 1.0)));
        assert_eq!(rec.samples(), &[0.5, 1.0, 1.5, 2.0]);
    }

    #[test]
    fn a_chunk_before_the_start_is_dropped_and_overlap_overwrites_only_its_frames() {
        let base = 1_000_000;
        let mut rec = MicRecording::new();
        rec.push(&chunk(base, 100, |_| (1.0, 1.0)));
        rec.push(&chunk(base - ns_of(10), 40, |_| (3.0, 3.0)));
        rec.push(&chunk(base - ns_of(100), 40, |_| (9.0, 9.0)));
        let s = rec.samples();
        assert_eq!(s.len(), 100);
        assert!(s[..30].iter().all(|&v| v == 3.0));
        assert!(s[30..].iter().all(|&v| v == 1.0));
    }
}
