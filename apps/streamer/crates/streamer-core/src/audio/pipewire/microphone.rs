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
use super::capture::{MAX_HELD, capture_end_ns, emit_chunks, push_chunk, valid_bytes};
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

/// Start times of the buffers taken in one callback, oldest first, for any buffer size.
///
/// A source fills its output at the start of its cycle, and the capture stream reads it in
/// the same cycle. So the newest buffer holds the frames up to the cycle position and ends
/// at `end_ns` (`now − delay − buffered`, see [`capture_end_ns`]); each earlier buffer ends
/// where the next one starts. The sink-monitor rule has one more cycle of lateness (a
/// follower reads a driver's output one cycle late); it does not apply to a source. The
/// loopback test of the measurement confirms this rule.
pub(super) fn source_buffer_starts(end_ns: i64, frames: &[usize], starts: &mut [i64]) {
    let mut back: usize = frames.iter().sum();
    for (start, &n) in starts.iter_mut().zip(frames) {
        *start = end_ns - frames_to_ns(back as u64).round() as i64;
        back -= n;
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
        capture_end_ns(&timing),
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
    fn source_buffers_end_at_the_cycle_position_and_follow_each_other() {
        // Unlike the sink monitor, a source's newest buffer ends at `end_ns` itself.
        let t = 1_000_000_000;
        let ns = |frames: u64| frames_to_ns(frames).round() as i64;
        let mut one = [0];
        source_buffer_starts(t, &[512], &mut one);
        assert_eq!(one, [t - ns(512)]);
        let mut starts = [0; 3];
        source_buffer_starts(t, &[512, 256, 1024], &mut starts);
        assert_eq!(starts, [t - ns(1792), t - ns(1280), t - ns(1024)]);
    }
}
