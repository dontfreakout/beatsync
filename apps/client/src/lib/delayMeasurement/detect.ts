import { correlate } from "./correlate";
import { MAX_SPREAD_MS, MIN_FOUND, NOISE_HALF_MS, PEAK_TO_NOISE_MIN, SEARCH_HALF_MS, type SweepBand } from "./params";
import { makeSweep, makeSweepQuadrature } from "./sweep";

export interface RoundInput {
  recording: Float32Array;
  /** Context frame of `recording[0]`. */
  recordingStartFrame: number;
  sampleRate: number;
  band: SweepBand;
  /** Context frame of each sweep start (8). */
  playFrames: number[];
  minDelayMs: number;
  maxDelayMs: number;
}

/**
 * `delaysMs` holds the delay of each found sweep, in sweep order; `delayMs` is their median.
 * `found` is 0 when the coarse step finds no 8-sweep pattern.
 */
export type RoundResult =
  | { ok: true; delayMs: number; spreadMs: number; found: number; delaysMs: number[] }
  | { ok: false; reason: "not-found" | "spread"; found: number; spreadMs?: number };

function msToFrames(ms: number, sampleRate: number): number {
  return Math.round((ms * sampleRate) / 1000);
}

function median(values: ArrayLike<number>): number {
  const sorted = Float64Array.from(values).sort();
  const middle = sorted.length >> 1;
  return sorted.length % 2 === 1 ? sorted[middle]! : (sorted[middle - 1]! + sorted[middle]!) / 2;
}

function absolute(values: Float64Array): Float64Array {
  return values.map(Math.abs);
}

/**
 * Coarse step: correlates the recording with the whole 8-sweep pattern of this round over the
 * allowed delay range. Returns the delay in frames, or null when the peak does not stand out.
 */
function coarseDelayFrames(input: RoundInput, sweep: Float32Array): number | null {
  const { recording, recordingStartFrame, sampleRate, playFrames } = input;
  const first = playFrames[0]!;
  const offsets = playFrames.map((frame) => Math.round(frame - first));
  const reference = new Float32Array(Math.max(...offsets) + sweep.length);
  for (const offset of offsets) {
    for (let n = 0; n < sweep.length; n++) reference[offset + n] = reference[offset + n]! + sweep[n]!;
  }

  const minLag = msToFrames(input.minDelayMs, sampleRate);
  const maxLag = msToFrames(input.maxDelayMs, sampleRate);
  const magnitudes = absolute(
    correlate(recording, reference, Math.round(first - recordingStartFrame) + minLag, maxLag - minLag + 1)
  );
  let best = 0;
  for (let k = 1; k < magnitudes.length; k++) if (magnitudes[k]! > magnitudes[best]!) best = k;
  const ratio = magnitudes[best]! / median(magnitudes);
  return ratio >= PEAK_TO_NOISE_MIN ? minLag + best : null;
}

/** Vertex offset, clamped to [-0.5, 0.5], of the parabola through three samples around a maximum. */
function parabolaOffset(before: number, peak: number, after: number): number {
  const curvature = before - 2 * peak + after;
  if (!(curvature < 0)) return 0;
  return Math.max(-0.5, Math.min(0.5, (0.5 * (before - after)) / curvature));
}

/**
 * Fine step for one sweep: correlates it with the sweep and its quadrature in the noise window
 * around `center` (a recording index). Returns the arrival as a fractional recording index, or
 * null when the peak does not stand out of the noise window.
 */
function arrivalIndex(
  recording: Float32Array,
  sweep: Float32Array,
  quadrature: Float32Array,
  center: number,
  searchHalf: number,
  noiseHalf: number
): number | null {
  const lagStart = center - noiseHalf;
  // A window that reaches outside the recording would correlate with zero padding: not found.
  if (lagStart < 0 || center + noiseHalf + sweep.length > recording.length) return null;
  const lagCount = 2 * noiseHalf + 1;
  const inPhase = correlate(recording, sweep, lagStart, lagCount);
  const inQuadrature = correlate(recording, quadrature, lagStart, lagCount);

  let peak = 0;
  for (let k = noiseHalf - searchHalf; k <= noiseHalf + searchHalf; k++) peak = Math.max(peak, Math.abs(inPhase[k]!));
  if (!(peak / median(absolute(inPhase)) >= PEAK_TO_NOISE_MIN)) return null;

  // The envelope does not oscillate at the carrier, so its maximum cannot jump to a neighboring carrier lobe.
  const envelope = (k: number) => Math.hypot(inPhase[k]!, inQuadrature[k]!);
  let best = noiseHalf - searchHalf;
  for (let k = best + 1; k <= noiseHalf + searchHalf; k++) if (envelope(k) > envelope(best)) best = k;
  return lagStart + best + parabolaOffset(envelope(best - 1), envelope(best), envelope(best + 1));
}

/**
 * Finds when each sweep of a round arrived in the recording and decides whether the round is
 * trustworthy. Delays are relative to each sweep's own play frame.
 */
export function detectRound(input: RoundInput): RoundResult {
  const { recording, recordingStartFrame, sampleRate, band, playFrames } = input;
  const sweep = makeSweep(band, sampleRate);
  const coarse = coarseDelayFrames(input, sweep);
  if (coarse === null) return { ok: false, reason: "not-found", found: 0 };

  const quadrature = makeSweepQuadrature(band, sampleRate);
  const searchHalf = msToFrames(SEARCH_HALF_MS, sampleRate);
  const noiseHalf = msToFrames(NOISE_HALF_MS, sampleRate);
  const delaysMs: number[] = [];
  for (const playFrame of playFrames) {
    const center = Math.round(playFrame - recordingStartFrame) + coarse;
    const index = arrivalIndex(recording, sweep, quadrature, center, searchHalf, noiseHalf);
    if (index !== null) delaysMs.push(((recordingStartFrame + index - playFrame) / sampleRate) * 1000);
  }

  const found = delaysMs.length;
  if (found < MIN_FOUND) return { ok: false, reason: "not-found", found };
  const spreadMs = Math.max(...delaysMs) - Math.min(...delaysMs);
  if (spreadMs > MAX_SPREAD_MS) return { ok: false, reason: "spread", found, spreadMs };
  return { ok: true, delayMs: median(delaysMs), spreadMs, found, delaysMs };
}
