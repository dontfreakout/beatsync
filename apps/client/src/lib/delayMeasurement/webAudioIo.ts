import { audioContextManager } from "@/lib/audioContextManager";
import { isMicOnOutputDevice, resolveMicDeviceId } from "./devices";
import { MeasureIoError, type MeasureError, type MeasurementIo, type RoundRecording } from "./measure";
import { LEAD_MS, MAX_DELAY_MS, SWEEP_MS, TAIL_MS, type SweepBand } from "./params";
import { RecordingBuffer } from "./recordingBuffer";
import { makeSweep } from "./sweep";

const RECORDER_MODULE_URL = "/worklets/delay-recorder.js";
const RECORDER_NAME = "delay-recorder";
/** The round starts this long after `runRound` is called: time to schedule the sweeps. */
const ROUND_START_MARGIN_SEC = 0.05;
const POLL_MS = 50;
/** Wait after "stop" for the last recorder messages. */
const DRAIN_MS = 50;
/** A cancel fades the sweeps out over this time. */
const CANCEL_RAMP_SEC = 0.005;

/** Echo cancellation, noise suppression and gain control remove or change the sweeps. */
const MIC_CONSTRAINTS: MediaTrackConstraints = {
  echoCancellation: false,
  noiseSuppression: false,
  autoGainControl: false,
  channelCount: { ideal: 1 },
};

const contextsWithRecorder = new WeakSet<BaseAudioContext>();

export interface RoundFrames {
  startFrame: number;
  /** Integer context frame of each sweep start. */
  playFrames: number[];
  /** The recording ends here: the last sweep's end + MAX_DELAY_MS + TAIL_MS (roundDurationMs after startFrame). */
  endFrame: number;
}

/** Frames of one round on the audio clock. The round starts on the first frame at or after `nowSec` + 50 ms. */
export function roundFrames(nowSec: number, sampleRate: number, offsetsMs: number[]): RoundFrames {
  const startFrame = Math.ceil((nowSec + ROUND_START_MARGIN_SEC) * sampleRate);
  const frames = (ms: number) => Math.round((ms * sampleRate) / 1000);
  const playFrames = offsetsMs.map((offsetMs) => startFrame + frames(LEAD_MS + offsetMs));
  const lastOffsetMs = offsetsMs[offsetsMs.length - 1] ?? 0;
  const endFrame = startFrame + frames(LEAD_MS + lastOffsetMs + SWEEP_MS + MAX_DELAY_MS + TAIL_MS);
  return { startFrame, playFrames, endFrame };
}

/** MeasureIoError code of a getUserMedia failure; null for an unexpected error. */
function micErrorCode(error: unknown): MeasureError | null {
  const name = typeof error === "object" && error !== null && "name" in error ? String(error.name) : "";
  switch (name) {
    case "NotAllowedError":
    case "SecurityError":
      return "permission";
    case "NotFoundError":
    case "OverconstrainedError":
    case "NotReadableError":
    case "AbortError":
      return "no-mic";
    default:
      return null;
  }
}

async function loadRecorderModule(ctx: AudioContext): Promise<void> {
  if (contextsWithRecorder.has(ctx)) return;
  await ctx.audioWorklet.addModule(RECORDER_MODULE_URL);
  contextsWithRecorder.add(ctx);
}

/**
 * The MeasurementIo of the web client: the microphone goes through an AudioWorklet into the
 * room's AudioContext, so the sweep play frames and the recorded frames are on one clock.
 */
export function createWebAudioIo(): MeasurementIo {
  let ctx: AudioContext | null = null;
  let stream: MediaStream | null = null;
  let source: MediaStreamAudioSourceNode | null = null;
  let recorder: AudioWorkletNode | null = null;
  let listeningForDevices = false;
  let devicesChanged = false;
  /** Receives the recorder messages of the running round; null between rounds. */
  let round: { buffer: RecordingBuffer; startFrame: number } | null = null;
  /** Ends the running round with "cancelled". */
  let cancelRound: (() => void) | null = null;

  const onDeviceChange = () => {
    devicesChanged = true;
  };

  const onRecorderMessage = (event: MessageEvent) => {
    const { frame, samples } = event.data as { frame?: unknown; samples?: unknown };
    if (!round || typeof frame !== "number" || !(samples instanceof Float32Array)) return;
    // Earlier chunks are not needed, and late chunks of the previous round must not stretch this one
    if (frame + samples.length <= round.startFrame) return;
    round.buffer.push(frame, samples);
  };

  async function close(): Promise<void> {
    // A throw in an earlier step must not leave the microphone open or the room muted.
    try {
      cancelRound?.();
      round = null;
      if (recorder) {
        recorder.port.postMessage("close");
        recorder.port.onmessage = null;
        recorder.disconnect();
        recorder = null;
      }
      source?.disconnect();
      source = null;
    } finally {
      try {
        stream?.getTracks().forEach((track) => track.stop());
        stream = null;
        if (listeningForDevices) {
          navigator.mediaDevices.removeEventListener("devicechange", onDeviceChange);
          listeningForDevices = false;
        }
      } finally {
        audioContextManager.setRoomMuted(false);
      }
    }
  }

  async function open(): Promise<{ micDeviceId: string | null; reportedLatencySec?: number }> {
    if (!window.isSecureContext || !navigator.mediaDevices?.getUserMedia) throw new MeasureIoError("insecure");

    const context = audioContextManager.getContext();
    try {
      await audioContextManager.resume();
    } catch {
      throw new MeasureIoError("audio-off");
    }
    if (context.state !== "running") throw new MeasureIoError("audio-off");
    ctx = context;

    let micStream: MediaStream;
    try {
      micStream = await navigator.mediaDevices.getUserMedia({ audio: MIC_CONSTRAINTS });
    } catch (error) {
      const code = micErrorCode(error);
      if (code) throw new MeasureIoError(code);
      throw error;
    }
    stream = micStream;

    try {
      const track = micStream.getAudioTracks()[0];
      if (!track) throw new MeasureIoError("no-mic");
      const settings = track.getSettings() as MediaTrackSettings & { latency?: number };

      const devices = await navigator.mediaDevices.enumerateDevices();
      if (isMicOnOutputDevice(devices, settings.deviceId ?? "")) throw new MeasureIoError("mic-on-output");

      await loadRecorderModule(context);
      source = context.createMediaStreamSource(micStream);
      recorder = new AudioWorkletNode(context, RECORDER_NAME, { numberOfInputs: 1, numberOfOutputs: 0 });
      recorder.port.onmessage = onRecorderMessage;
      source.connect(recorder);

      navigator.mediaDevices.addEventListener("devicechange", onDeviceChange);
      listeningForDevices = true;
      audioContextManager.setRoomMuted(true);

      return {
        micDeviceId: resolveMicDeviceId(devices, settings.deviceId ?? ""),
        reportedLatencySec: typeof settings.latency === "number" ? settings.latency : undefined,
      };
    } catch (error) {
      await close();
      throw error;
    }
  }

  function runRound(
    band: SweepBand,
    offsetsMs: number[],
    signal: AbortSignal,
    onSweep: (n: number) => void
  ): Promise<RoundRecording> {
    return new Promise<RoundRecording>((resolve, reject) => {
      const context = ctx;
      const node = recorder;
      if (!context || !node) {
        reject(new Error("The delay measurement is not open"));
        return;
      }
      if (signal.aborted) {
        reject(new MeasureIoError("cancelled"));
        return;
      }

      const sampleRate = context.sampleRate;
      const { startFrame, playFrames, endFrame } = roundFrames(context.currentTime, sampleRate, offsetsMs);
      const buffer = new RecordingBuffer();
      round = { buffer, startFrame };
      devicesChanged = false;
      node.port.postMessage("record");

      const sweep = makeSweep(band, sampleRate);
      const sweepBuffer = context.createBuffer(1, sweep.length, sampleRate);
      const channel = sweepBuffer.getChannelData(0);
      for (let i = 0; i < sweep.length; i++) channel[i] = sweep[i] * band.level;

      const sources: AudioBufferSourceNode[] = [];
      const timers: ReturnType<typeof setTimeout>[] = [];
      let settled = false;
      // Declared before `settle` and `cancel` can run, so they never touch it uninitialized.
      // eslint-disable-next-line prefer-const
      let poll: ReturnType<typeof setInterval> | undefined;

      // All sweeps go through one gain node: a cancel fades it out instead of cutting the sweeps.
      const sweepGain = context.createGain();
      sweepGain.gain.value = 1;
      sweepGain.connect(audioContextManager.getDestination());

      const settle = (stopSweeps: boolean) => {
        settled = true;
        clearInterval(poll);
        timers.forEach(clearTimeout);
        signal.removeEventListener("abort", cancel);
        cancelRound = null;
        if (round?.buffer === buffer) round = null;
        const release = () => {
          for (const sweepSource of sources) {
            if (stopSweeps) sweepSource.stop();
            sweepSource.disconnect();
          }
          sweepGain.disconnect();
        };
        if (!stopSweeps) {
          release();
          return;
        }
        const now = context.currentTime;
        sweepGain.gain.cancelScheduledValues(now);
        sweepGain.gain.setValueAtTime(sweepGain.gain.value, now);
        sweepGain.gain.linearRampToValueAtTime(0, now + CANCEL_RAMP_SEC);
        setTimeout(release, CANCEL_RAMP_SEC * 1000 + 5);
      };

      const fail = (code: MeasureError) => {
        if (settled) return;
        node.port.postMessage("stop");
        settle(true);
        reject(new MeasureIoError(code));
      };

      const cancel = () => fail("cancelled");

      const finish = () => {
        if (settled) return;
        settle(false);
        const { startFrame: recordingStartFrame, samples } = buffer.result();
        if (samples.length === 0) {
          reject(new MeasureIoError("no-mic"));
          return;
        }
        resolve({ recording: samples, recordingStartFrame, playFrames, devicesChanged });
      };

      signal.addEventListener("abort", cancel, { once: true });
      cancelRound = cancel;

      playFrames.forEach((playFrame, n) => {
        const sweepSource = context.createBufferSource();
        sweepSource.buffer = sweepBuffer;
        sweepSource.connect(sweepGain);
        sweepSource.start(playFrame / sampleRate);
        sources.push(sweepSource);
        const delayMs = Math.max(0, (playFrame / sampleRate - context.currentTime) * 1000);
        timers.push(setTimeout(() => onSweep(n + 1), delayMs));
      });

      poll = setInterval(() => {
        // A suspended or interrupted context stops the clock: the round would never end
        if (context.state !== "running") {
          fail("audio-off");
          return;
        }
        if (context.currentTime * sampleRate < endFrame) return;
        clearInterval(poll);
        node.port.postMessage("stop");
        timers.push(setTimeout(finish, DRAIN_MS));
      }, POLL_MS);
    });
  }

  return {
    get sampleRate() {
      return (ctx ?? audioContextManager.getContext()).sampleRate;
    },
    open,
    runRound,
    close,
  };
}
