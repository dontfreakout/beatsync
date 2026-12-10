import { loadMicDelayMs, saveMicDelayMs } from "./calibrationStore";
import { detectRound } from "./detect";
import { chooseInputDelay, micDelayFromCalibration, webNudgeMs, type InputDelaySource } from "./formulas";
import { MAX_TRUSTWORTHY_OUTPUT_LATENCY_MS } from "@/lib/outputLatency";
import { MAX_DELAY_MS, MIN_DELAY_MS, ROUNDS, type SweepBand } from "./params";
import { makeGapsMs, playOffsetsMs } from "./sweep";

export type MeasureError =
  | "insecure"
  | "permission"
  | "no-mic"
  | "mic-on-output"
  | "audio-off"
  | "devices-changed"
  | "not-found"
  | "spread"
  | "cancelled"
  | "busy"
  | "output-untrusted"
  | "output-unknown"
  | "calibration-range"
  | "mic-unknown";

export class MeasureIoError extends Error {
  constructor(public code: MeasureError) {
    super(`Measurement failed: ${code}`);
    this.name = "MeasureIoError";
  }
}

export interface RoundRecording {
  recording: Float32Array;
  recordingStartFrame: number;
  playFrames: number[];
  devicesChanged: boolean;
}

export interface MeasurementIo {
  readonly sampleRate: number;
  /**
   * Mutes the room audio, opens the microphone; throws MeasureIoError.
   * `micDeviceId` is the physical device, or null when it cannot be told.
   */
  open(): Promise<{ micDeviceId: string | null; reportedLatencySec?: number }>;
  /** Plays the sweeps at LEAD_MS + offsets and records until roundDurationMs. */
  runRound(
    band: SweepBand,
    offsetsMs: number[],
    signal: AbortSignal,
    onSweep: (n: number) => void
  ): Promise<RoundRecording>;
  /** Closes the microphone and unmutes the room audio. Idempotent. */
  close(): Promise<void>;
}

export interface MeasureOptions {
  random: () => number;
  signal: AbortSignal;
  onProgress: (n: number) => void;
}

export type MeasureOutcome =
  | {
      ok: true;
      delayMs: number;
      spreadMs: number;
      band: SweepBand["name"];
      micDeviceId: string | null;
      reportedLatencySec?: number;
    }
  | { ok: false; error: MeasureError };

let running = false;

/** Runs `body` as the only measurement. Returns "busy" when another one runs. */
async function exclusive<T extends { ok: boolean }>(body: () => Promise<T>): Promise<T | { ok: false; error: "busy" }> {
  if (running) return { ok: false, error: "busy" };
  running = true;
  try {
    return await body();
  } finally {
    running = false;
  }
}

async function measureWithIo(io: MeasurementIo, opts: MeasureOptions): Promise<MeasureOutcome> {
  try {
    const { micDeviceId, reportedLatencySec } = await io.open();
    for (const band of ROUNDS) {
      if (opts.signal.aborted) return { ok: false, error: "cancelled" };
      const gaps = makeGapsMs(opts.random);
      const offsets = playOffsetsMs(gaps);
      const rec = await io.runRound(band, offsets, opts.signal, (n) => opts.onProgress(n));
      if (opts.signal.aborted) return { ok: false, error: "cancelled" };
      if (rec.devicesChanged) return { ok: false, error: "devices-changed" };
      const result = detectRound({
        recording: rec.recording,
        recordingStartFrame: rec.recordingStartFrame,
        sampleRate: io.sampleRate,
        band,
        playFrames: rec.playFrames,
        minDelayMs: MIN_DELAY_MS,
        maxDelayMs: MAX_DELAY_MS,
      });
      if (result.ok) {
        return {
          ok: true,
          delayMs: result.delayMs,
          spreadMs: result.spreadMs,
          band: band.name,
          micDeviceId,
          reportedLatencySec,
        };
      }
      if (result.reason === "spread") return { ok: false, error: "spread" };
    }
    return { ok: false, error: "not-found" };
  } catch (error) {
    if (error instanceof MeasureIoError) return { ok: false, error: error.code };
    if (opts.signal.aborted) return { ok: false, error: "cancelled" };
    console.error("Delay measurement failed", error);
    return { ok: false, error: "not-found" };
  } finally {
    try {
      await io.close();
    } catch (error) {
      console.error("Closing the delay measurement failed", error);
    }
  }
}

export function measureDelay(io: MeasurementIo, opts: MeasureOptions): Promise<MeasureOutcome> {
  return exclusive(() => measureWithIo(io, opts));
}

export interface NudgeDeps {
  outputLatencyMs: () => number;
  currentNudgeMs: () => number;
  applyNudgeDelta: (amountMs: number) => void;
}

export type MeasureResult =
  | {
      ok: true;
      outputDelayMs: number;
      spreadMs: number;
      band: SweepBand["name"];
      nudgeMs: number;
      inputSource: InputDelaySource;
    }
  | { ok: false; error: MeasureError };

export function measureAndSetNudge(io: MeasurementIo, deps: NudgeDeps, opts: MeasureOptions): Promise<MeasureResult> {
  return exclusive(async (): Promise<MeasureResult> => {
    const outcome = await measureWithIo(io, opts);
    if (!outcome.ok) return outcome;
    const { inputDelayMs, source } = chooseInputDelay({
      calibratedMs: outcome.micDeviceId === null ? null : loadMicDelayMs(outcome.micDeviceId),
      reportedLatencySec: outcome.reportedLatencySec,
    });
    const nudgeMs = webNudgeMs({ delayMs: outcome.delayMs, outputLatencyMs: deps.outputLatencyMs(), inputDelayMs });
    // The room audio is unmuted already: `measureWithIo` has closed the io.
    deps.applyNudgeDelta(nudgeMs - deps.currentNudgeMs());
    return {
      ok: true,
      outputDelayMs: outcome.delayMs - inputDelayMs,
      spreadMs: outcome.spreadMs,
      band: outcome.band,
      nudgeMs,
      inputSource: source,
    };
  });
}

export interface CalibrationDeps {
  rawOutputLatencyMs: () => number;
  baseLatencyMs: () => number;
}

export type CalibrationResult = { ok: true; micDelayMs: number } | { ok: false; error: MeasureError };

export function calibrateMicrophone(
  io: MeasurementIo,
  deps: CalibrationDeps,
  opts: MeasureOptions
): Promise<CalibrationResult> {
  return exclusive(async (): Promise<CalibrationResult> => {
    const rawOutputLatencyMs = deps.rawOutputLatencyMs();
    // 0, negative or NaN: the browser does not report the output latency (Chrome on Linux reports 0)
    if (!(rawOutputLatencyMs > 0)) return { ok: false, error: "output-unknown" };
    if (rawOutputLatencyMs > MAX_TRUSTWORTHY_OUTPUT_LATENCY_MS) return { ok: false, error: "output-untrusted" };
    const outcome = await measureWithIo(io, opts);
    if (!outcome.ok) return outcome;
    const calibration = micDelayFromCalibration({
      delayMs: outcome.delayMs,
      outputLatencyMs: rawOutputLatencyMs,
      baseLatencyMs: deps.baseLatencyMs(),
    });
    if (outcome.micDeviceId === null) return { ok: false, error: "mic-unknown" };
    if (!calibration.ok) return { ok: false, error: "calibration-range" };
    saveMicDelayMs(outcome.micDeviceId, calibration.micDelayMs);
    return { ok: true, micDelayMs: calibration.micDelayMs };
  });
}
