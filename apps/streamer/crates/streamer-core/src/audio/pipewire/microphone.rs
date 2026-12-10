//! Capture of a microphone for the delay measurement: F32 stereo 48 kHz (the stream adapter
//! converts a mono source), cut into [`CapturedChunk`]s that carry the CLOCK_MONOTONIC time
//! of their first frame, pushed into a lock-free ring. It is modelled on the capture of the
//! sink's monitor and shares its chunking and its full-ring handling.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use ::pipewire as pw;
use pw::buffer::Buffer;
use pw::core::CoreRc;
use pw::properties::{PropertiesBox, properties};
use pw::spa::utils::Direction;
use pw::stream::{Stream, StreamState};

use super::OWN_APP_NAME;
use super::capture::{MAX_HELD, emit_chunks, push_chunk, valid_bytes};
use super::media::{self, LATENCY, MediaStream, STRIDE, StreamSpec, Timing, frames_to_ns};
use crate::audio::{CHUNK_MAX_FRAMES, CapturedChunk, PlayoutShared};

pub(super) const MICROPHONE_NAME: &str = "beatsync-mic";

pub(super) type MicrophoneStream = MediaStream<MicrophoneState>;

/// The real-time state of the microphone callback.
pub(super) struct MicrophoneState {
    tx: rtrb::Producer<CapturedChunk>,
    shared: Arc<PlayoutShared>,
    /// Filled in place, then copied into the ring (keeps 8 KiB off the real-time stack).
    chunk: Box<CapturedChunk>,
    /// Frames lost since the last chunk that went into the ring.
    lost_frames: usize,
}

pub(super) fn microphone_properties(target: &str) -> PropertiesBox {
    properties! {
        // Without it, PipeWire names the node after the application.
        *pw::keys::NODE_NAME => MICROPHONE_NAME,
        *pw::keys::MEDIA_TYPE => "Audio",
        *pw::keys::MEDIA_CATEGORY => "Capture",
        // No `stream.capture.sink` (this is a source, not a monitor) and no `media.role`
        // (a role would let the session manager route or duck it).
        *pw::keys::TARGET_OBJECT => target,
        // Never fall back to another source and never let the session manager move the
        // capture. WirePlumber 0.4 knows only `node.dont-reconnect`; 0.5 knows both.
        "node.dont-fallback" => "true",
        "node.dont-reconnect" => "true",
        *pw::keys::NODE_LATENCY => LATENCY,
        // Excluded from the app list and from routing.
        *pw::keys::APP_NAME => OWN_APP_NAME,
        // WirePlumber stores nothing for it, so it never restores a stale per-run target.
        "state.restore-props" => "false",
        "state.restore-target" => "false",
    }
}

/// Captures the source with `node.name` = `target` into `tx`. Full ring: the chunk is
/// dropped and counted in `shared.capture_dropped`, and the next chunk carries the lost
/// frames in [`CapturedChunk::lost_frames`].
pub(super) fn connect_microphone(
    core: &CoreRc,
    target: &str,
    tx: rtrb::Producer<CapturedChunk>,
    shared: Arc<PlayoutShared>,
    id: u64,
    on_state: impl FnMut(StreamState) + 'static,
) -> Result<MicrophoneStream, String> {
    let spec = StreamSpec {
        name: MICROPHONE_NAME,
        properties: microphone_properties(target),
        direction: Direction::Input,
        id,
    };
    let state = MicrophoneState {
        tx,
        shared,
        chunk: Box::new(CapturedChunk {
            mono_ns_first_frame: 0,
            frames: 0,
            samples: [0.0; CHUNK_MAX_FRAMES * 2],
            lost_frames: 0,
        }),
        lost_frames: 0,
    };
    media::connect(core, spec, state, process, on_state)
}

/// CLOCK_MONOTONIC ns of the first frame of the newest buffer that a source delivers in the
/// cycle `t`.
///
/// `pw_time.delay` and the frames in the resampler are the age of that frame when the source
/// reports its latency. An ALSA source reports one quantum and its codec delay (device test,
/// 2026-12-10: a delay of 288, 544, 1056 and 2080 ticks for buffers of 256, 512, 1024 and
/// 2048 frames). With this rule the measured delay of a wired output was 3.0 to 3.3 ms for
/// all four sizes; with "the buffer ends at `now − delay`" it was one buffer lower each time
/// (−2 to −39 ms). A virtual source reports no latency (the loopback test of the measurement
/// uses one), but its frames cannot be newer than the cycle, so the first frame is at least
/// one buffer old.
pub(super) fn source_newest_start_ns(t: &Timing, newest_frames: usize) -> i64 {
    let reported = t.delay as f64 * t.tick_ns() + frames_to_ns(t.buffered);
    let age = reported.max(frames_to_ns(newest_frames as u64));
    t.now_ns - age.round() as i64
}

/// Start times of the buffers taken in one callback, oldest first, for any buffer size: the
/// newest buffer starts at `newest_start_ns` ([`source_newest_start_ns`]), and each earlier
/// buffer ends where the next one starts.
pub(super) fn source_buffer_starts(newest_start_ns: i64, frames: &[usize], starts: &mut [i64]) {
    let Some((_, earlier)) = frames.split_last() else {
        return;
    };
    let mut back: usize = earlier.iter().sum();
    for (start, &n) in starts.iter_mut().zip(frames) {
        *start = newest_start_ns - frames_to_ns(back as u64).round() as i64;
        back = back.saturating_sub(n);
    }
}

/// The real-time microphone callback: takes every waiting buffer, stamps it and pushes
/// chunks. No allocation, lock or log.
fn process(stream: &Stream, st: &mut MicrophoneState) {
    let timing = Timing::of(stream);
    let mut held: [Option<Buffer<'_>>; MAX_HELD] = [const { None }; MAX_HELD];
    let mut frames = [0_usize; MAX_HELD];
    let mut count = 0;
    while count < MAX_HELD {
        let Some(mut buffer) = stream.dequeue_buffer() else {
            break;
        };
        frames[count] = valid_bytes(&mut buffer).len() / STRIDE;
        held[count] = Some(buffer);
        count += 1;
    }
    let Some(timing) = timing else {
        // Not streaming: no time for these frames.
        let chunks: usize = frames[..count]
            .iter()
            .map(|f| f.div_ceil(CHUNK_MAX_FRAMES))
            .sum();
        st.shared
            .capture_dropped
            .fetch_add(chunks as u64, Ordering::Relaxed);
        let lost: usize = frames[..count].iter().sum();
        st.lost_frames = st.lost_frames.saturating_add(lost);
        return;
    };
    let mut starts = [0_i64; MAX_HELD];
    source_buffer_starts(
        source_newest_start_ns(&timing, frames[count.saturating_sub(1)]),
        &frames[..count],
        &mut starts[..count],
    );
    let MicrophoneState {
        tx,
        shared,
        chunk,
        lost_frames,
    } = st;
    for (buffer, &start) in held[..count].iter_mut().zip(&starts[..count]) {
        let Some(buffer) = buffer else { continue };
        emit_chunks(valid_bytes(buffer), start, chunk, |c| {
            push_chunk(tx, shared, lost_frames, c)
        });
    }
    // Dropping `held` gives the buffers back to the stream.
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_microphone_is_pinned_and_has_no_role() {
        ::pipewire::init();
        let props = microphone_properties("alsa_input.usb-mic");
        assert_eq!(props.get("target.object"), Some("alsa_input.usb-mic"));
        assert_eq!(props.get("node.dont-fallback"), Some("true"));
        assert_eq!(props.get("node.dont-reconnect"), Some("true"));
        assert_eq!(props.get("node.name"), Some("beatsync-mic"));
        assert_eq!(props.get("state.restore-target"), Some("false"));
        assert_eq!(props.get("stream.capture.sink"), None);
        assert_eq!(props.get("media.role"), None);
    }

    #[test]
    fn source_buffers_follow_each_other_up_to_the_newest_one() {
        let t = 1_000_000_000;
        let ns = |frames: u64| frames_to_ns(frames).round() as i64;
        let mut one = [0];
        source_buffer_starts(t, &[512], &mut one);
        assert_eq!(one, [t]);
        let mut starts = [0; 3];
        source_buffer_starts(t, &[512, 256, 1024], &mut starts);
        assert_eq!(starts, [t - ns(768), t - ns(256), t]);
    }

    #[test]
    fn the_first_frame_is_as_old_as_the_source_reports_and_at_least_one_buffer() {
        let ns = |frames: u64| frames_to_ns(frames).round() as i64;
        let timing = |delay| Timing {
            now_ns: 5_000_000_000,
            rate_num: 1,
            rate_denom: 48_000,
            delay,
            buffered: 0,
        };
        // An ALSA source: one quantum and 32 frames of codec delay.
        assert_eq!(
            source_newest_start_ns(&timing(544), 512),
            5_000_000_000 - ns(544)
        );
        // A virtual source that reports no latency.
        assert_eq!(
            source_newest_start_ns(&timing(0), 512),
            5_000_000_000 - ns(512)
        );
        // The frames in the resampler are older still.
        let resampled = Timing {
            buffered: 40,
            ..timing(544)
        };
        assert_eq!(
            source_newest_start_ns(&resampled, 512),
            5_000_000_000 - ns(584)
        );
    }
}
