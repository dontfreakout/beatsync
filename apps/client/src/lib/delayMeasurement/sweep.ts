import { FADE_MS, GAP_MAX_MS, GAP_MIN_MS, LEAD_MS, SWEEP_COUNT, SWEEP_MS, TAIL_MS, type SweepBand } from "./params";

/** Raised-cosine fade envelope times the chirp phase; `wave` is Math.sin or Math.cos. 0 outside [0, SWEEP_MS). */
function chirp(band: SweepBand, tSec: number, wave: (phase: number) => number): number {
  const durationSec = SWEEP_MS / 1000;
  if (tSec < 0 || tSec >= durationSec) return 0;
  const fadeSec = FADE_MS / 1000;
  const phase = 2 * Math.PI * (band.startHz * tSec + ((band.endHz - band.startHz) * tSec * tSec) / (2 * durationSec));
  let envelope = 1;
  if (tSec < fadeSec) envelope = 0.5 * (1 - Math.cos((Math.PI * tSec) / fadeSec));
  else if (tSec > durationSec - fadeSec) envelope = 0.5 * (1 - Math.cos((Math.PI * (durationSec - tSec)) / fadeSec));
  return envelope * wave(phase);
}

function sample(band: SweepBand, sampleRate: number, wave: (phase: number) => number): Float32Array {
  const samples = new Float32Array(Math.round((SWEEP_MS * sampleRate) / 1000));
  for (let i = 0; i < samples.length; i++) samples[i] = chirp(band, i / sampleRate, wave);
  return samples;
}

/** Unit-amplitude linear chirp with raised-cosine fades. 0 outside [0, SWEEP_MS). */
export function sweepValue(band: SweepBand, tSec: number): number {
  return chirp(band, tSec, Math.sin);
}

/** The sweep's quadrature: the same envelope with cos instead of sin of the phase. */
export function sweepQuadratureValue(band: SweepBand, tSec: number): number {
  return chirp(band, tSec, Math.cos);
}

export function makeSweep(band: SweepBand, sampleRate: number): Float32Array {
  return sample(band, sampleRate, Math.sin);
}

export function makeSweepQuadrature(band: SweepBand, sampleRate: number): Float32Array {
  return sample(band, sampleRate, Math.cos);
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
