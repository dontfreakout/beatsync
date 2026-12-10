//! The delay measurement flow: opens the microphone, plays the sweep rounds, records them
//! and finds the delay. It runs in its own task; the audio task only opens and closes the
//! microphone.

use std::future::Future;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use tokio::sync::{mpsc, oneshot, watch};

use super::detect::{Rejection, RoundInput, RoundResult, detect_round};
use super::params::{Band, LEAD_MS, ROUNDS, SWEEP_COUNT};
use super::player::{SweepSchedule, SweepTx};
use super::recording::MicRecording;
use super::sweep::{make_gaps_ms, play_offsets_ms, round_duration_ms};
use crate::audio::{AudioError, AudioEvent, AudioIo, CapturedChunk, PlayoutShared};
use crate::clock::mono_ns;
use crate::frame::SAMPLE_RATE;
use crate::runtime::CAPTURE_RING;

/// How long a schedule may wait for room in the sweep ring. The output takes it at its next
/// render, so only an output that does not run leaves the ring full.
const SCHEDULE_PUSH_WAIT: Duration = Duration::from_millis(200);
const SCHEDULE_PUSH_RETRY: Duration = Duration::from_millis(5);
/// The microphone ring is drained at least this often during a round, so it never fills.
const DRAIN_INTERVAL_NS: i64 = 100_000_000;
/// How long an open microphone may take to deliver its first chunk.
const FIRST_CHUNK_WAIT: Duration = Duration::from_secs(2);
/// How often the wait for the first chunk looks into the microphone ring.
const FIRST_CHUNK_POLL: Duration = Duration::from_millis(5);
/// Two accepted rounds in a row must agree this well; the result is their mean. Device test,
/// 2026-12-10: the rounds of a settled Bluetooth speaker were 0.5 ms apart and sometimes more
/// than 1 ms (a third round then decides), and a speaker that had played for 45 s still gave
/// rounds 1.2 ms apart with a delay 2.7 ms above its settled value.
const STABLE_MS: f64 = 1.0;

/// The waits of a measurement. A Bluetooth speaker changes its delay by 1 to 2 ms each second
/// for about a minute after its stream starts, so a single round can be accepted with a delay
/// that is several ms off, and rounds in that time often fail.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    /// Wait after the microphone delivers audio: opening it gives a loud pop of almost 1 s.
    pub mic_settle: Duration,
    /// A round that finds nothing is repeated while the connection (and with it the output)
    /// is younger than this: the speaker may still settle. Later it ends the measurement.
    pub settle_window: Duration,
    /// No new round starts after this time; the measurement then fails.
    pub time_limit: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            mic_settle: Duration::from_secs(1),
            settle_window: Duration::from_secs(90),
            time_limit: Duration::from_secs(90),
        }
    }
}

/// How far the current round is. The window shows "Measuring {played}/{of}".
#[derive(Debug, Clone, Copy, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MeasureProgress {
    /// The number of this round in the measurement, from 1.
    pub round: u8,
    pub band: Band,
    /// Sweeps of this round whose start time has passed.
    pub played: u8,
    pub of: u8,
}

/// Why a measurement gave no delay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum MeasureError {
    /// Another measurement runs.
    Busy,
    /// No microphone that the measurement may use.
    NoMicrophone,
    /// The microphone could not be opened, sent no audio, or stopped during a round.
    MicrophoneFailed,
    /// No round found the sweeps.
    NotFound,
    /// The arrival times differ too much, inside a round or from round to round, until the
    /// time limit.
    Spread,
    /// Cancelled, or the room was left.
    Cancelled,
}

/// The result of a measurement. A failed one never changes the nudge.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum MeasureOutcome {
    #[serde(rename_all = "camelCase")]
    Done {
        delay_ms: f64,
        spread_ms: f64,
        band: Band,
        /// The new nudge: the delay rounded to whole ms.
        nudge_ms: f64,
        /// The output delay that PipeWire reports. The output plays every sound that much
        /// early already, so `delay_ms` is only what is left: the speaker's whole delay is
        /// the sum (about 145 ms + 5 ms for a Bluetooth speaker).
        output_ms: f64,
    },
    #[serde(rename_all = "camelCase")]
    Failed { error: MeasureError },
}

/// The microphone calls of a measurement. The runtime runs them one after another with its
/// other backend calls.
pub(crate) trait Microphone: Send + Sync + 'static {
    /// Captures the microphone into `io`; answers its node name.
    fn open(&self, io: AudioIo) -> impl Future<Output = Result<String, AudioError>> + Send;
    /// Closes the microphone; does nothing when none is open.
    fn close(&self) -> impl Future<Output = Result<(), AudioError>> + Send;
}

/// The delay measurements of one connection. At most one runs at a time.
pub(crate) struct Measurements<M> {
    mic: M,
    sweep_tx: SweepTx,
    /// The output's shared values: the room mute.
    shared: Arc<PlayoutShared>,
    runtime: tokio::runtime::Handle,
    /// The cancel sender of the last measurement. It is closed (its receiver gone) when that
    /// measurement has cleaned up.
    running: Mutex<Option<watch::Sender<bool>>>,
    /// When the connection started; the output opens with it.
    created: Instant,
    limits: Mutex<Limits>,
}

/// What the rounds of one attempt gave.
enum Attempt {
    Accepted {
        delay_ms: f64,
        spread_ms: f64,
        band: Band,
    },
    Spread,
    NotFound,
}

impl<M: Microphone> Measurements<M> {
    /// Call it inside the tokio runtime that runs the measurements.
    pub(crate) fn new(mic: M, sweep_tx: SweepTx, shared: Arc<PlayoutShared>) -> Self {
        Self {
            mic,
            sweep_tx,
            shared,
            runtime: tokio::runtime::Handle::current(),
            running: Mutex::new(None),
            created: Instant::now(),
            limits: Mutex::new(Limits::default()),
        }
    }

    #[cfg(test)]
    pub(crate) fn set_limits(&self, limits: Limits) {
        *self.limits.lock().unwrap_or_else(PoisonError::into_inner) = limits;
    }

    /// Starts a measurement in its own task, or answers `Busy` when one runs. The
    /// measurement goes on when the returned future is dropped.
    pub(crate) fn start(
        self: &Arc<Self>,
        on_progress: impl Fn(MeasureProgress) + Send + Sync + 'static,
    ) -> impl Future<Output = MeasureOutcome> + Send + 'static {
        let ended = self.reserve().map(|cancel| {
            let (done, ended) = oneshot::channel();
            let this = self.clone();
            self.runtime.spawn(async move {
                let _ = done.send(this.run(cancel, &on_progress).await);
            });
            ended
        });
        async move {
            let error = match ended {
                None => MeasureError::Busy,
                Some(ended) => match ended.await {
                    Ok(outcome) => return outcome,
                    // The task panicked, or was dropped because the runtime shuts down.
                    Err(_) => MeasureError::Cancelled,
                },
            };
            MeasureOutcome::Failed { error }
        }
    }

    /// Cancels the running measurement, if any.
    pub(crate) fn cancel(&self) {
        if let Some(cancel) = self.lock_running().as_ref() {
            cancel.send_replace(true);
        }
    }

    /// Cancels the running measurement and waits up to `limit` until it has cleaned up.
    pub(crate) async fn end(&self, limit: Duration) {
        let Some(cancel) = self.lock_running().take() else {
            return;
        };
        cancel.send_replace(true);
        if tokio::time::timeout(limit, cancel.closed()).await.is_err() {
            eprintln!(
                "streamer: the delay measurement did not end within {} ms",
                limit.as_millis()
            );
        }
    }

    fn lock_running(&self) -> std::sync::MutexGuard<'_, Option<watch::Sender<bool>>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The cancel receiver of a new measurement; `None` while one runs.
    fn reserve(&self) -> Option<watch::Receiver<bool>> {
        let mut running = self.lock_running();
        if running.as_ref().is_some_and(|cancel| !cancel.is_closed()) {
            return None;
        }
        let (cancel, cancelled) = watch::channel(false);
        *running = Some(cancel);
        Some(cancelled)
    }

    /// Measures, then always cleans up. Dropping `cancel` afterwards frees the slot. A task
    /// that panics or is dropped before that is cleaned up by [`CleanUpOnDrop`].
    async fn run(
        self: &Arc<Self>,
        cancel: watch::Receiver<bool>,
        on_progress: &(impl Fn(MeasureProgress) + Sync),
    ) -> MeasureOutcome {
        let mut guard = CleanUpOnDrop {
            measurements: self.clone(),
            cancel,
            armed: true,
        };
        let outcome = match self.measure(&mut guard.cancel, on_progress).await {
            Ok(outcome) => outcome,
            Err(error) => MeasureOutcome::Failed { error },
        };
        self.clean_up().await;
        guard.armed = false;
        drop(guard);
        outcome
    }

    async fn measure(
        &self,
        cancel: &mut watch::Receiver<bool>,
        on_progress: &(impl Fn(MeasureProgress) + Sync),
    ) -> Result<MeasureOutcome, MeasureError> {
        // Its own ring, events and shared values: a failure of the microphone must not stop
        // the stream or close the output, and its drops are not the stream's.
        let (capture_tx, capture_rx) = rtrb::RingBuffer::<CapturedChunk>::new(CAPTURE_RING);
        let (events, events_rx) = mpsc::unbounded_channel();
        let mic_shared = Arc::new(PlayoutShared::default());
        let io = AudioIo {
            capture_tx,
            shared: mic_shared.clone(),
            events,
        };
        let opened = tokio::select! {
            opened = self.mic.open(io) => opened,
            () = cancelled(cancel) => return Err(MeasureError::Cancelled),
        };
        match opened {
            Ok(name) => eprintln!("streamer: measuring the delay with the microphone {name}"),
            Err(AudioError::NoMicrophone) => return Err(MeasureError::NoMicrophone),
            Err(e) => {
                eprintln!("streamer: cannot open the microphone: {e}");
                return Err(MeasureError::MicrophoneFailed);
            }
        }
        let mut mic = MicInput {
            rx: capture_rx,
            events: events_rx,
        };
        let limits = *self.limits.lock().unwrap_or_else(PoisonError::into_inner);
        // A microphone that delivers nothing would give two silent rounds and "not found".
        mic.first_chunk(cancel).await?;
        self.shared.room_muted.store(true, Ordering::Relaxed);
        mic.settle(limits.mic_settle, cancel).await?;
        let result = self.attempts(&mut mic, limits, cancel, on_progress).await;
        let dropped = mic_shared.capture_dropped.load(Ordering::Relaxed);
        if dropped > 0 {
            eprintln!("streamer: the microphone dropped {dropped} chunks");
        }
        result
    }

    /// Repeats attempts until two accepted ones in a row agree (their mean is the delay), an
    /// attempt finds nothing on a connection old enough to have a settled speaker, or the
    /// time limit ends the measurement.
    async fn attempts(
        &self,
        mic: &mut MicInput,
        limits: Limits,
        cancel: &mut watch::Receiver<bool>,
        on_progress: &(impl Fn(MeasureProgress) + Sync),
    ) -> Result<MeasureOutcome, MeasureError> {
        let started = Instant::now();
        let mut random = XorShift64::seeded();
        let mut round = 0u8;
        let mut last: Option<(f64, f64, Band)> = None;
        loop {
            let attempt = self
                .attempt(mic, &mut random, &mut round, cancel, on_progress)
                .await?;
            let failure = match attempt {
                Attempt::Accepted {
                    delay_ms,
                    spread_ms,
                    band,
                } => {
                    if let Some((last_delay, last_spread, last_band)) = last
                        && last_band == band
                        && (delay_ms - last_delay).abs() <= STABLE_MS
                    {
                        let mean = (delay_ms + last_delay) / 2.0;
                        return Ok(MeasureOutcome::Done {
                            output_ms: self.output_ms(),
                            delay_ms: mean,
                            spread_ms: spread_ms
                                .max(last_spread)
                                .max((delay_ms - last_delay).abs()),
                            band,
                            nudge_ms: mean.round(),
                        });
                    }
                    last = Some((delay_ms, spread_ms, band));
                    MeasureError::Spread
                }
                Attempt::Spread => {
                    last = None;
                    MeasureError::Spread
                }
                Attempt::NotFound => {
                    if self.created.elapsed() >= limits.settle_window {
                        return Err(MeasureError::NotFound);
                    }
                    last = None;
                    MeasureError::NotFound
                }
            };
            if started.elapsed() >= limits.time_limit {
                eprintln!(
                    "streamer: the delay measurement found no stable delay in {} s",
                    limits.time_limit.as_secs()
                );
                return Err(failure);
            }
        }
    }

    /// The output delay that PipeWire reports now, in ms: the output plays every sound this
    /// much early already, and a measured delay is what is left.
    fn output_ms(&self) -> f64 {
        f64::from_bits(self.shared.render_ahead_ms.load(Ordering::Relaxed))
    }

    /// Round 1 (near-ultrasonic), and round 2 (audible) only after a "not found" round 1.
    async fn attempt(
        &self,
        mic: &mut MicInput,
        random: &mut XorShift64,
        round: &mut u8,
        cancel: &mut watch::Receiver<bool>,
        on_progress: &(impl Fn(MeasureProgress) + Sync),
    ) -> Result<Attempt, MeasureError> {
        for band in ROUNDS {
            *round = round.saturating_add(1);
            match self
                .round(*round, band, mic, random, cancel, on_progress)
                .await?
            {
                RoundResult::Accepted {
                    delay_ms,
                    spread_ms,
                    found,
                    ..
                } => {
                    let known_ms = self.output_ms();
                    eprintln!(
                        "streamer: the {band:?} round found {found} of {SWEEP_COUNT} sweeps: \
                         delay {delay_ms:.2} ms on top of the {known_ms:.1} ms of the output, \
                         spread {spread_ms:.2} ms"
                    );
                    return Ok(Attempt::Accepted {
                        delay_ms,
                        spread_ms,
                        band,
                    });
                }
                RoundResult::Rejected {
                    reason: Rejection::Spread,
                    found,
                } => {
                    eprintln!(
                        "streamer: the {band:?} round found {found} of {SWEEP_COUNT} sweeps, \
                         more than the allowed spread apart"
                    );
                    return Ok(Attempt::Spread);
                }
                RoundResult::Rejected {
                    reason: Rejection::NotFound,
                    found,
                } => {
                    eprintln!("streamer: the {band:?} round found {found} of {SWEEP_COUNT} sweeps")
                }
            }
        }
        Ok(Attempt::NotFound)
    }

    /// Plays one round, records it and detects the delay.
    async fn round(
        &self,
        number: u8,
        band: Band,
        mic: &mut MicInput,
        random: &mut XorShift64,
        cancel: &mut watch::Receiver<bool>,
        on_progress: &(impl Fn(MeasureProgress) + Sync),
    ) -> Result<RoundResult, MeasureError> {
        let gaps = make_gaps_ms(&mut || random.next_f64());
        let offsets = play_offsets_ms(&gaps);
        let start_ns = mono_ns();
        let starts_ns: [i64; SWEEP_COUNT] =
            std::array::from_fn(|n| start_ns + ms_to_ns(LEAD_MS + offsets[n]));
        let end_ns = start_ns + ms_to_ns(round_duration_ms(&gaps));
        let schedule = SweepSchedule { band, starts_ns };
        if !push_schedule(&self.sweep_tx, Some(schedule)).await {
            eprintln!("streamer: the output does not take the sweeps; the measurement ends");
            return Err(MeasureError::NotFound);
        }

        let report = |played: usize| {
            on_progress(MeasureProgress {
                round: number,
                band,
                played: played as u8,
                of: SWEEP_COUNT as u8,
            });
        };
        report(0);
        let mut recording = MicRecording::new();
        let mut played = 0;
        loop {
            mic.drain(&mut recording, start_ns);
            let now_ns = mono_ns();
            let due = starts_ns.iter().filter(|&&at| at <= now_ns).count();
            if due > played {
                played = due;
                report(played);
            }
            if now_ns >= end_ns {
                break;
            }
            let next_start = starts_ns.get(played).copied().unwrap_or(end_ns);
            let wake_ns = next_start.min(end_ns).min(now_ns + DRAIN_INTERVAL_NS);
            let wait = Duration::from_nanos((wake_ns - now_ns).max(0) as u64);
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                () = cancelled(cancel) => return Err(MeasureError::Cancelled),
                Some(event) = mic.events.recv() => return Err(microphone_failed(event)),
            }
        }

        let Some(recording_start_ns) = recording.start_ns() else {
            eprintln!("streamer: the microphone recorded nothing");
            return Ok(RoundResult::Rejected {
                reason: Rejection::NotFound,
                found: 0,
            });
        };
        let detect = tokio::task::spawn_blocking(move || {
            detect_round(&RoundInput {
                recording: recording.samples(),
                start_ns: recording_start_ns,
                band,
                play_ns: starts_ns,
            })
        });
        tokio::select! {
            detected = detect => Ok(detected.unwrap_or_else(|e| {
                eprintln!("streamer: the delay detection failed: {e}");
                RoundResult::Rejected { reason: Rejection::NotFound, found: 0 }
            })),
            () = cancelled(cancel) => Err(MeasureError::Cancelled),
        }
    }

    /// Clears the sweeps, unmutes the room and closes the microphone.
    async fn clean_up(&self) {
        if !push_schedule(&self.sweep_tx, None).await {
            eprintln!("streamer: the sweep schedule could not be cleared");
        }
        self.shared.room_muted.store(false, Ordering::Relaxed);
        if let Err(e) = self.mic.close().await {
            eprintln!("streamer: closing the microphone failed: {e}");
        }
    }
}

/// Cleans up a measurement whose task ends before [`Measurements::clean_up`] has run: it
/// panicked, or the runtime dropped it. Unmutes the room and tries to clear the sweeps at
/// once, and closes the microphone in a new task. That task keeps a cancel receiver, so the
/// slot stays taken until the microphone is closed.
struct CleanUpOnDrop<M: Microphone> {
    measurements: Arc<Measurements<M>>,
    cancel: watch::Receiver<bool>,
    /// False once the cleanup has run.
    armed: bool,
}

impl<M: Microphone> Drop for CleanUpOnDrop<M> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        // No log and no wait here: this can run while a panic unwinds.
        let this = self.measurements.clone();
        this.shared.room_muted.store(false, Ordering::Relaxed);
        let cleared = this
            .sweep_tx
            .try_lock()
            .is_ok_and(|mut tx| tx.push(None).is_ok());
        let cancel = self.cancel.clone();
        // A runtime that shuts down drops this task unrun.
        this.runtime.clone().spawn(async move {
            eprintln!("streamer: the delay measurement ended without its cleanup");
            if !cleared && !push_schedule(&this.sweep_tx, None).await {
                eprintln!("streamer: the sweep schedule could not be cleared");
            }
            if let Err(e) = this.mic.close().await {
                eprintln!("streamer: closing the microphone failed: {e}");
            }
            drop(cancel);
        });
    }
}

/// The ends of the open microphone.
struct MicInput {
    rx: rtrb::Consumer<CapturedChunk>,
    events: mpsc::UnboundedReceiver<AudioEvent>,
}

impl MicInput {
    /// Waits until the microphone has delivered a chunk; `MicrophoneFailed` when it fails or
    /// delivers none within [`FIRST_CHUNK_WAIT`].
    async fn first_chunk(
        &mut self,
        cancel: &mut watch::Receiver<bool>,
    ) -> Result<(), MeasureError> {
        let deadline = Instant::now() + FIRST_CHUNK_WAIT;
        while self.rx.is_empty() {
            if Instant::now() >= deadline {
                eprintln!(
                    "streamer: the microphone sent no audio within {} s",
                    FIRST_CHUNK_WAIT.as_secs()
                );
                return Err(MeasureError::MicrophoneFailed);
            }
            tokio::select! {
                () = tokio::time::sleep(FIRST_CHUNK_POLL) => {}
                () = cancelled(cancel) => return Err(MeasureError::Cancelled),
                Some(event) = self.events.recv() => return Err(microphone_failed(event)),
            }
        }
        Ok(())
    }

    /// Throws the microphone's audio away for `wait`: the pop of a microphone that opens.
    async fn settle(
        &mut self,
        wait: Duration,
        cancel: &mut watch::Receiver<bool>,
    ) -> Result<(), MeasureError> {
        let deadline = Instant::now() + wait;
        loop {
            while self.rx.pop().is_ok() {}
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(());
            }
            let nap = left.min(Duration::from_nanos(DRAIN_INTERVAL_NS as u64));
            tokio::select! {
                () = tokio::time::sleep(nap) => {}
                () = cancelled(cancel) => return Err(MeasureError::Cancelled),
                Some(event) = self.events.recv() => return Err(microphone_failed(event)),
            }
        }
    }

    /// Moves the waiting chunks into `recording`; chunks that ended before `from_ns` (an
    /// earlier round) are dropped.
    fn drain(&mut self, recording: &mut MicRecording, from_ns: i64) {
        while let Ok(chunk) = self.rx.pop() {
            let frames_ns = chunk.frames as i64 * 1_000_000_000 / i64::from(SAMPLE_RATE);
            if chunk.mono_ns_first_frame + frames_ns > from_ns {
                recording.push(&chunk);
            }
        }
    }
}

/// Logs a failure event of the microphone.
fn microphone_failed(event: AudioEvent) -> MeasureError {
    let (AudioEvent::Failed(message) | AudioEvent::OutputFailed(message)) = event;
    eprintln!("streamer: the microphone failed: {message}");
    MeasureError::MicrophoneFailed
}

/// Completes when the measurement is cancelled, or its canceller is gone.
async fn cancelled(cancel: &mut watch::Receiver<bool>) {
    let _ = cancel.wait_for(|&cancelled| cancelled).await;
}

/// Pushes into the sweep ring, retrying while it is full; false when it stays full.
async fn push_schedule(tx: &SweepTx, schedule: Option<SweepSchedule>) -> bool {
    let deadline = Instant::now() + SCHEDULE_PUSH_WAIT;
    loop {
        let pushed = tx
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(schedule)
            .is_ok();
        if pushed {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(SCHEDULE_PUSH_RETRY).await;
    }
}

fn ms_to_ns(ms: f64) -> i64 {
    (ms * 1e6).round() as i64
}

/// xorshift64 for the random gaps: they only have to differ between rounds.
struct XorShift64(u64);

impl XorShift64 {
    fn seeded() -> Self {
        // Never 0: xorshift stays at 0.
        Self(mono_ns() as u64 | 1)
    }

    /// A value in [0, 1).
    fn next_f64(&mut self) -> f64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        (x >> 11) as f64 / (1_u64 << 53) as f64
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicI64};

    use super::*;
    use crate::audio::CHUNK_MAX_FRAMES;
    use crate::mixer::Mixer;
    use crate::runtime::StreamerHandle;
    use crate::test_support::{FakeBackend, accept, answer_ntp, connect_app, server, wait_until};
    use crate::test_util::TempDir;

    /// The microphone ring, once the test has it.
    type MicSlot = Arc<Mutex<Option<rtrb::Producer<CapturedChunk>>>>;

    /// A measurement of these tests ends within this time: up to five rounds of about 5 s and
    /// their detection.
    const MEASURE_WAIT: Duration = Duration::from_secs(45);
    /// The speaker renders each part this long before it is heard.
    const RENDER_AHEAD_NS: i64 = 10_000_000;

    fn frames_to_ns(frames: usize) -> i64 {
        (frames as f64 * 1e9 / 48_000.0).round() as i64
    }

    /// Plays the output part after part in real time and lets the microphone hear it
    /// `delay_ns` after each part is heard. Without an output the microphone hears silence.
    fn speaker(
        output: Option<(Mixer, Arc<PlayoutShared>)>,
        mic: MicSlot,
        delay_ns: i64,
        stop: Arc<AtomicBool>,
    ) -> std::thread::JoinHandle<Option<Mixer>> {
        speaker_with(output, mic, Arc::new(AtomicI64::new(delay_ns)), stop)
    }

    /// [`speaker`] with a delay that the test can change while it plays.
    fn speaker_with(
        mut output: Option<(Mixer, Arc<PlayoutShared>)>,
        mic: MicSlot,
        delay_ns: Arc<AtomicI64>,
        stop: Arc<AtomicBool>,
    ) -> std::thread::JoinHandle<Option<Mixer>> {
        std::thread::spawn(move || {
            let mut out = [0.0_f32; CHUNK_MAX_FRAMES * 2];
            let first_ns = mono_ns() + 2 * RENDER_AHEAD_NS;
            let mut part = 0;
            while !stop.load(Ordering::Relaxed) {
                let heard_ns = first_ns + frames_to_ns(part * CHUNK_MAX_FRAMES);
                let wait_ns = heard_ns - RENDER_AHEAD_NS - mono_ns();
                if wait_ns > 0 {
                    std::thread::sleep(Duration::from_nanos(wait_ns as u64));
                }
                if let Some((mixer, shared)) = &mut output {
                    mixer.render(&mut out, shared.mono_to_server_ms(heard_ns));
                }
                if let Some(tx) = mic.lock().unwrap().as_mut() {
                    let _ = tx.push(CapturedChunk {
                        mono_ns_first_frame: heard_ns + delay_ns.load(Ordering::Relaxed),
                        frames: CHUNK_MAX_FRAMES,
                        samples: out,
                        lost_frames: 0,
                    });
                }
                part += 1;
            }
            output.map(|(mixer, _)| mixer)
        })
    }

    /// The loudest sample the mixer plays from `start_ms` (server time) for `seconds`.
    fn peak_from(mixer: &mut Mixer, start_ms: f64, seconds: f64) -> f32 {
        let mut out = [0.0_f32; CHUNK_MAX_FRAMES * 2];
        let parts = (seconds * 48_000.0 / CHUNK_MAX_FRAMES as f64).ceil() as usize;
        let mut peak = 0.0_f32;
        for k in 0..parts {
            mixer.render(&mut out, start_ms + (k * CHUNK_MAX_FRAMES) as f64 / 48.0);
            peak = out.iter().fold(peak, |p, s| p.max(s.abs()));
        }
        peak
    }

    /// A joined app whose server answers NTP and whose output is open.
    async fn joined(name: &str) -> (StreamerHandle, Arc<FakeBackend>, TempDir) {
        let (listener, settings) = server().await;
        let backend = Arc::new(FakeBackend::default());
        let cache = TempDir::new(name);
        let handle = connect_app(settings, backend.clone(), None, &cache).await;
        // The socket task ends when the runtime closes the socket.
        let _ntp = answer_ntp(accept(&listener).await);
        let status = handle.status();
        wait_until("the server offset is known", || {
            status.borrow().offset_ms.is_some()
        })
        .await;
        wait_until("the output opens", || {
            backend.calls().contains(&"open_output")
        })
        .await;
        (handle, backend, cache)
    }

    /// The output's mixer and shared values, taken from the backend.
    fn take_mixer(backend: &FakeBackend) -> (Mixer, Arc<PlayoutShared>) {
        let output = backend.take_output().expect("the output is open");
        let shared = output.shared.clone();
        let mixer = Mixer::new(
            output.stream_rx,
            output.track_rx,
            output.metronome,
            output.sweeps,
            shared.clone(),
            output.lowpass,
        );
        (mixer, shared)
    }

    async fn opened_mic(backend: &FakeBackend) -> AudioIo {
        let mut mic = None;
        wait_until("the microphone opens", || {
            mic = backend.take_mic();
            mic.is_some()
        })
        .await;
        mic.unwrap()
    }

    /// The microphone delivers one silent chunk, so the measurement goes on to round 1.
    fn deliver_a_chunk(mic: &mut AudioIo) {
        let chunk = CapturedChunk {
            mono_ns_first_frame: mono_ns(),
            frames: CHUNK_MAX_FRAMES,
            samples: [0.0; CHUNK_MAX_FRAMES * 2],
            lost_frames: 0,
        };
        assert!(mic.capture_tx.push(chunk).is_ok(), "the ring has room");
    }

    fn recorder() -> (
        Arc<Mutex<Vec<MeasureProgress>>>,
        impl Fn(MeasureProgress) + Send + Sync + 'static,
    ) {
        let progress = Arc::new(Mutex::new(Vec::new()));
        let sink = progress.clone();
        (progress, move |p| sink.lock().unwrap().push(p))
    }

    async fn outcome(
        measuring: impl std::future::Future<Output = MeasureOutcome>,
    ) -> MeasureOutcome {
        tokio::time::timeout(MEASURE_WAIT, measuring)
            .await
            .expect("the measurement ends")
    }

    fn failed(outcome: &MeasureOutcome) -> Option<MeasureError> {
        match outcome {
            MeasureOutcome::Failed { error } => Some(*error),
            MeasureOutcome::Done { .. } => None,
        }
    }

    fn muted(shared: &PlayoutShared) -> bool {
        shared.room_muted.load(Ordering::Relaxed)
    }

    #[test]
    fn outcomes_serialize_for_the_window() {
        // The window's TypeScript reads these shapes.
        let progress = MeasureProgress {
            round: 2,
            band: Band::NearUltrasonic,
            played: 3,
            of: 8,
        };
        assert_eq!(
            serde_json::to_value(progress).unwrap(),
            serde_json::json!({ "round": 2, "band": "near-ultrasonic", "played": 3, "of": 8 })
        );
        let done = MeasureOutcome::Done {
            delay_ms: 151.4,
            spread_ms: 0.5,
            band: Band::Audible,
            nudge_ms: 151.0,
            output_ms: 21.5,
        };
        assert_eq!(
            serde_json::to_value(done).unwrap(),
            serde_json::json!({
                "kind": "done",
                "delayMs": 151.4,
                "spreadMs": 0.5,
                "band": "audible",
                "nudgeMs": 151.0,
                "outputMs": 21.5,
            })
        );
        let errors = [
            (MeasureError::Busy, "busy"),
            (MeasureError::NoMicrophone, "no-microphone"),
            (MeasureError::MicrophoneFailed, "microphone-failed"),
            (MeasureError::NotFound, "not-found"),
            (MeasureError::Spread, "spread"),
            (MeasureError::Cancelled, "cancelled"),
        ];
        for (error, name) in errors {
            assert_eq!(
                serde_json::to_value(MeasureOutcome::Failed { error }).unwrap(),
                serde_json::json!({ "kind": "failed", "error": name })
            );
        }
    }

    #[tokio::test]
    async fn a_measurement_finds_a_known_delay() {
        // The speaker is heard 150 ms after the output renders it: the measurement must find
        // that delay from the sweeps it plays through the real mixer, in two rounds that agree.
        let (handle, backend, _cache) = joined("measure-known").await;
        let (mixer, shared) = take_mixer(&backend);
        let mic: MicSlot = Arc::default();
        let stop = Arc::new(AtomicBool::new(false));
        let played = speaker(
            Some((mixer, shared.clone())),
            mic.clone(),
            150_000_000,
            stop.clone(),
        );
        let (progress, on_progress) = recorder();
        let measuring = handle.measure_delay(on_progress);
        let io = opened_mic(&backend).await;
        *mic.lock().unwrap() = Some(io.capture_tx);
        let result = outcome(measuring).await;
        stop.store(true, Ordering::Relaxed);
        played.join().unwrap();

        let MeasureOutcome::Done {
            delay_ms,
            band,
            nudge_ms,
            ..
        } = result
        else {
            panic!("the delay is found: {result:?}");
        };
        assert!((delay_ms - 150.0).abs() < 0.5, "delay {delay_ms} ms");
        assert_eq!(nudge_ms, 150.0);
        assert_eq!(band, Band::NearUltrasonic);
        let last = *progress.lock().unwrap().last().expect("progress");
        assert_eq!(
            (last.round, last.band, last.played, last.of),
            (2, Band::NearUltrasonic, 8, 8)
        );
        assert_eq!(
            backend.calls(),
            ["open_output", "open_microphone", "close_microphone"]
        );
        assert!(!muted(&shared), "the room is unmuted");
        assert_eq!(
            handle.status().borrow().nudge_ms,
            0.0,
            "the handle sets no nudge"
        );
        handle.shutdown().await;
    }

    #[tokio::test]
    async fn silence_fails_with_not_found_after_two_rounds() {
        // A microphone that hears nothing (volume down) on a connection that is old enough
        // for a settled speaker: the audible round runs after the near-ultrasonic one, and
        // then the measurement gives up.
        let (handle, backend, _cache) = joined("measure-silence").await;
        handle.set_measure_limits(Limits {
            settle_window: Duration::ZERO,
            ..Limits::default()
        });
        let shared = backend.output_track().expect("the output is open").0;
        let mic: MicSlot = Arc::default();
        let stop = Arc::new(AtomicBool::new(false));
        let heard = speaker(None, mic.clone(), 0, stop.clone());
        let (progress, on_progress) = recorder();
        let measuring = handle.measure_delay(on_progress);
        let io = opened_mic(&backend).await;
        *mic.lock().unwrap() = Some(io.capture_tx);
        let result = outcome(measuring).await;
        stop.store(true, Ordering::Relaxed);
        heard.join().unwrap();

        assert_eq!(failed(&result), Some(MeasureError::NotFound), "{result:?}");
        let progress = progress.lock().unwrap().clone();
        assert_eq!(progress.iter().map(|p| p.round).max(), Some(2));
        for band in [Band::NearUltrasonic, Band::Audible] {
            let most = progress
                .iter()
                .filter(|p| p.band == band)
                .map(|p| p.played)
                .max();
            assert_eq!(most, Some(8), "{band:?} round played");
        }
        let first_audible = progress.iter().position(|p| p.band == Band::Audible);
        let last_near = progress
            .iter()
            .rposition(|p| p.band == Band::NearUltrasonic);
        assert!(last_near < first_audible, "the audible round is second");
        assert_eq!(
            backend.calls(),
            ["open_output", "open_microphone", "close_microphone"]
        );
        assert!(!muted(&shared));
        handle.shutdown().await;
    }

    #[tokio::test]
    async fn silence_on_a_young_connection_is_measured_again_until_the_time_limit() {
        // A speaker that has just started can be unheard for a round or two, so "not found"
        // does not end the measurement at once.
        let (handle, backend, _cache) = joined("measure-young").await;
        handle.set_measure_limits(Limits {
            mic_settle: Duration::ZERO,
            time_limit: Duration::from_secs(13),
            ..Limits::default()
        });
        let mic: MicSlot = Arc::default();
        let stop = Arc::new(AtomicBool::new(false));
        let heard = speaker(None, mic.clone(), 0, stop.clone());
        let (progress, on_progress) = recorder();
        let measuring = handle.measure_delay(on_progress);
        let io = opened_mic(&backend).await;
        *mic.lock().unwrap() = Some(io.capture_tx);
        let result = outcome(measuring).await;
        stop.store(true, Ordering::Relaxed);
        heard.join().unwrap();

        assert_eq!(failed(&result), Some(MeasureError::NotFound), "{result:?}");
        // Two attempts of two rounds: the first one ends before the limit of 13 s (two rounds
        // take 10.6 s at most), the second one after it (four rounds take 15.6 s at least).
        let rounds: Vec<(u8, Band)> = progress
            .lock()
            .unwrap()
            .iter()
            .filter(|p| p.played == 8)
            .map(|p| (p.round, p.band))
            .collect();
        assert_eq!(
            rounds,
            [
                (1, Band::NearUltrasonic),
                (2, Band::Audible),
                (3, Band::NearUltrasonic),
                (4, Band::Audible)
            ]
        );
        handle.shutdown().await;
    }

    #[tokio::test]
    async fn a_delay_that_still_changes_is_measured_until_two_rounds_agree() {
        // A Bluetooth speaker that settles: round 1 hears 150 ms, the later rounds 155 ms.
        // One round alone would give 150 ms.
        let (handle, backend, _cache) = joined("measure-settling").await;
        handle.set_measure_limits(Limits {
            mic_settle: Duration::ZERO,
            ..Limits::default()
        });
        let (mixer, shared) = take_mixer(&backend);
        let mic: MicSlot = Arc::default();
        let stop = Arc::new(AtomicBool::new(false));
        let delay_ns = Arc::new(AtomicI64::new(150_000_000));
        let played = speaker_with(
            Some((mixer, shared)),
            mic.clone(),
            delay_ns.clone(),
            stop.clone(),
        );
        let (progress, on_progress) = recorder();
        let measuring = handle.measure_delay(move |p| {
            if p.round >= 2 {
                delay_ns.store(155_000_000, Ordering::Relaxed);
            }
            on_progress(p);
        });
        let io = opened_mic(&backend).await;
        *mic.lock().unwrap() = Some(io.capture_tx);
        let result = outcome(measuring).await;
        stop.store(true, Ordering::Relaxed);
        played.join().unwrap();

        let MeasureOutcome::Done {
            delay_ms, nudge_ms, ..
        } = result
        else {
            panic!("the delay is found: {result:?}");
        };
        assert!((delay_ms - 155.0).abs() < 0.5, "delay {delay_ms} ms");
        assert_eq!(nudge_ms, 155.0);
        assert_eq!(progress.lock().unwrap().last().map(|p| p.round), Some(3));
        handle.shutdown().await;
    }

    #[tokio::test]
    async fn a_second_measurement_is_busy() {
        let (handle, backend, _cache) = joined("measure-busy").await;
        let first = handle.measure_delay(|_| {});
        let second = outcome(handle.measure_delay(|_| {})).await;
        assert_eq!(failed(&second), Some(MeasureError::Busy));
        handle.cancel_measure_delay();
        let first = outcome(first).await;
        assert_eq!(failed(&first), Some(MeasureError::Cancelled));
        // Once the first has ended, the next one runs.
        backend.fail_mic.store(true, Ordering::Relaxed);
        let third = outcome(handle.measure_delay(|_| {})).await;
        assert_eq!(failed(&third), Some(MeasureError::NoMicrophone));
        handle.shutdown().await;
    }

    #[tokio::test]
    async fn cancel_ends_it_without_a_nudge() {
        // Cancelled before the first sweep: none of the 8 scheduled sweeps may play after it,
        // the microphone closes and the room comes back.
        let (handle, backend, _cache) = joined("measure-cancel").await;
        let (mut mixer, shared) = take_mixer(&backend);
        let (progress, on_progress) = recorder();
        let measuring = handle.measure_delay(on_progress);
        let mut mic = opened_mic(&backend).await;
        deliver_a_chunk(&mut mic);
        wait_until("the round starts", || !progress.lock().unwrap().is_empty()).await;
        assert!(muted(&shared), "the room is muted during the round");
        handle.cancel_measure_delay();
        let result = outcome(measuring).await;
        assert_eq!(failed(&result), Some(MeasureError::Cancelled), "{result:?}");
        assert_eq!(
            backend.calls(),
            ["open_output", "open_microphone", "close_microphone"]
        );
        assert!(!muted(&shared), "the room is unmuted");
        assert_eq!(handle.status().borrow().nudge_ms, 0.0, "no nudge");
        // The first render takes the queued schedules (a sweep that already started would
        // play to its end); the round's sweeps lie in the next 4.2 s.
        let now_ms = shared.mono_to_server_ms(mono_ns());
        peak_from(&mut mixer, now_ms, 0.05);
        let peak = peak_from(&mut mixer, now_ms + 100.0, 4.5);
        assert!(peak < 1e-6, "no sweep plays after the cancel: peak {peak}");
        handle.shutdown().await;
    }

    #[tokio::test]
    async fn leave_during_a_measurement_unmutes_and_closes_the_mic() {
        // Leaving the room ends the measurement before the output fades out and closes.
        let (handle, backend, _cache) = joined("measure-leave").await;
        let shared = backend.output_track().expect("the output is open").0;
        let measuring = handle.measure_delay(|_| {});
        let mut mic = opened_mic(&backend).await;
        deliver_a_chunk(&mut mic);
        wait_until("the room is muted", || muted(&shared)).await;
        handle.shutdown().await;
        assert_eq!(
            backend.calls(),
            [
                "open_output",
                "open_microphone",
                "close_microphone",
                "close_output"
            ]
        );
        assert!(!muted(&shared), "the room is unmuted");
        let result = outcome(measuring).await;
        assert_eq!(failed(&result), Some(MeasureError::Cancelled), "{result:?}");
    }

    #[tokio::test]
    async fn no_microphone_is_reported() {
        let (handle, backend, _cache) = joined("measure-no-mic").await;
        let shared = backend.output_track().expect("the output is open").0;
        backend.fail_mic.store(true, Ordering::Relaxed);
        let result = outcome(handle.measure_delay(|_| {})).await;
        assert_eq!(
            failed(&result),
            Some(MeasureError::NoMicrophone),
            "{result:?}"
        );
        assert_eq!(
            backend.calls(),
            ["open_output", "open_microphone", "close_microphone"]
        );
        assert!(!muted(&shared));
        handle.shutdown().await;
    }

    #[tokio::test]
    async fn a_panic_in_the_measurement_still_cleans_up() {
        // The progress callback panics at the start of round 1, with the room muted, the
        // sweeps scheduled and the microphone open: all three are undone all the same.
        let (handle, backend, _cache) = joined("measure-panic").await;
        let (mut mixer, shared) = take_mixer(&backend);
        let measuring = handle.measure_delay(|_| panic!("a progress callback that panics"));
        let mut mic = opened_mic(&backend).await;
        deliver_a_chunk(&mut mic);
        let result = outcome(measuring).await;
        assert_eq!(failed(&result), Some(MeasureError::Cancelled), "{result:?}");
        wait_until("the microphone closes", || {
            backend.calls().contains(&"close_microphone")
        })
        .await;
        assert_eq!(
            backend.calls(),
            ["open_output", "open_microphone", "close_microphone"]
        );
        assert!(!muted(&shared), "the room is unmuted");
        let now_ms = shared.mono_to_server_ms(mono_ns());
        peak_from(&mut mixer, now_ms, 0.05);
        let peak = peak_from(&mut mixer, now_ms + 100.0, 4.5);
        assert!(peak < 1e-6, "no sweep plays after the panic: peak {peak}");
        // The slot is freed once the close has answered: the next measurement may start.
        backend.fail_mic.store(true, Ordering::Relaxed);
        let next = tokio::time::timeout(MEASURE_WAIT, async {
            loop {
                match failed(&handle.measure_delay(|_| {}).await) {
                    Some(MeasureError::Busy) => tokio::time::sleep(Duration::from_millis(5)).await,
                    other => return other,
                }
            }
        })
        .await
        .expect("the slot is freed");
        assert_eq!(next, Some(MeasureError::NoMicrophone));
        handle.shutdown().await;
    }

    #[tokio::test]
    async fn a_microphone_that_sends_nothing_fails_within_two_seconds() {
        // An open microphone that delivers no chunk ends the measurement before round 1,
        // instead of two silent rounds that end as "not found".
        let (handle, backend, _cache) = joined("measure-silent-mic").await;
        let shared = backend.output_track().expect("the output is open").0;
        let began = Instant::now();
        let measuring = handle.measure_delay(|_| {});
        // The ring stays open and empty.
        let _mic = opened_mic(&backend).await;
        let result = outcome(measuring).await;
        let took = began.elapsed();
        assert_eq!(
            failed(&result),
            Some(MeasureError::MicrophoneFailed),
            "{result:?}"
        );
        assert!(took < Duration::from_secs(3), "it took {took:?}");
        assert_eq!(
            backend.calls(),
            ["open_output", "open_microphone", "close_microphone"]
        );
        assert!(!muted(&shared));
        handle.shutdown().await;
    }

    #[tokio::test]
    async fn a_mic_failure_ends_the_measurement() {
        // A microphone that stops (unplugged) ends the round at once, cleaned up.
        let (handle, backend, _cache) = joined("measure-mic-failure").await;
        let shared = backend.output_track().expect("the output is open").0;
        let measuring = handle.measure_delay(|_| {});
        let mut mic = opened_mic(&backend).await;
        deliver_a_chunk(&mut mic);
        wait_until("the room is muted", || muted(&shared)).await;
        let failure = AudioEvent::Failed("The microphone stopped.".to_string());
        mic.events.send(failure).unwrap();
        let result = outcome(measuring).await;
        assert_eq!(
            failed(&result),
            Some(MeasureError::MicrophoneFailed),
            "{result:?}"
        );
        assert_eq!(
            backend.calls(),
            ["open_output", "open_microphone", "close_microphone"]
        );
        assert!(!muted(&shared));
        handle.shutdown().await;
    }
}
