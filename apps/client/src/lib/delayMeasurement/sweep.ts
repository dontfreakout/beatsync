import { FADE_MS, GAP_MAX_MS, GAP_MIN_MS, LEAD_MS, SWEEP_COUNT, SWEEP_MS, TAIL_MS, type SweepBand } from "./params";

/** Unit-amplitude linear chirp with raised-cosine fades. 0 outside [0, SWEEP_MS). */
export function sweepValue(band: SweepBand, tSec: number): number {
  const durationSec = SWEEP_MS / 1000;
  if (tSec < 0 || tSec >= durationSec) return 0;
  const fadeSec = FADE_MS / 1000;
  const phase = 2 * Math.PI * (band.startHz * tSec + ((band.endHz - band.startHz) * tSec * tSec) / (2 * durationSec));
  let envelope = 1;
  if (tSec < fadeSec) envelope = 0.5 * (1 - Math.cos((Math.PI * tSec) / fadeSec));
  else if (tSec > durationSec - fadeSec) envelope = 0.5 * (1 - Math.cos((Math.PI * (durationSec - tSec)) / fadeSec));
  return envelope * Math.sin(phase);
}

export function makeSweep(band: SweepBand, sampleRate: number): Float32Array {
  const samples = new Float32Array(Math.round((SWEEP_MS * sampleRate) / 1000));
  for (let i = 0; i < samples.length; i++) samples[i] = sweepValue(band, i / sampleRate);
  return samples;
}

/** The gaps between sweep starts: one fewer than the sweeps. */
export function makeGapsMs(random: () => number): number[] {
  const gaps: number[] = [];
  for (let i = 0; i < SWEEP_COUNT - 1; i++) gaps.push(GAP_MIN_MS + (GAP_MAX_MS - GAP_MIN_MS) * random());
  return gaps;
}

/** Start time of each sweep, relative to the first sweep. */
export function playOffsetsMs(gapsMs: number[]): number[] {
  const offsets = [0];
  for (const gap of gapsMs) offsets.push(offsets[offsets.length - 1] + gap);
  return offsets;
}

export function roundDurationMs(gapsMs: number[], maxDelayMs: number): number {
  const gapSum = gapsMs.reduce((sum, gap) => sum + gap, 0);
  return LEAD_MS + gapSum + SWEEP_MS + maxDelayMs + TAIL_MS;
}
