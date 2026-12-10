import { SWEEP_MS, type SweepBand } from "../params";
import { sweepValue } from "../sweep";

/** Deterministic PRNG with values in [0, 1). */
export function mulberry32(seed: number): () => number {
  let a = seed;
  return () => {
    a = (a + 0x6d2b79f5) | 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/** One standard normal sample (Box-Muller). */
export function gaussian(random: () => number): number {
  let u = 0;
  while (u === 0) u = random();
  return Math.sqrt(-2 * Math.log(u)) * Math.cos(2 * Math.PI * random());
}

export interface SweepTrain {
  band: SweepBand;
  /** Context frame at which each sweep is played. Fractional frames are allowed. */
  playFrames: number[];
  /** Arrival delay: one value for all sweeps, or one per sweep (null leaves that sweep out). */
  delayMs: number | (number | null)[];
  /** Peak amplitude. Default: `band.level`. */
  level?: number;
}

export type ExtraSignal = { kind: "sine"; hz: number; amplitude: number } | ({ kind: "sweeps" } & SweepTrain);

export interface RenderOptions extends SweepTrain {
  sampleRate: number;
  lengthFrames: number;
  /** Context frame of the first recorded sample. Default 0. */
  recordingStartFrame?: number;
  /** RMS of the added white Gaussian noise. */
  noiseRms: number;
  /** Seed of the noise. Default 1. */
  noiseSeed?: number;
  extra?: ExtraSignal[];
}

/**
 * Adds a train of sweeps to `out`, whose sample i is context frame `startFrame + i`.
 * Each sample evaluates the sweep analytically, so a fractional delay is exact.
 */
export function addSweeps(
  out: Float64Array | Float32Array,
  startFrame: number,
  sampleRate: number,
  train: SweepTrain
): void {
  const level = train.level ?? train.band.level;
  const sweepFrames = Math.ceil((SWEEP_MS * sampleRate) / 1000) + 1;
  train.playFrames.forEach((playFrame, j) => {
    const delayMs = Array.isArray(train.delayMs) ? train.delayMs[j] : train.delayMs;
    if (delayMs === null || delayMs === undefined) return;
    const arrival = playFrame + (delayMs * sampleRate) / 1000 - startFrame;
    const from = Math.max(0, Math.ceil(arrival));
    const to = Math.min(out.length, Math.floor(arrival) + sweepFrames + 1);
    for (let i = from; i < to; i++) out[i] = out[i]! + level * sweepValue(train.band, (i - arrival) / sampleRate);
  });
}

/** A microphone recording of one round: the sweeps, optional extra signals, and white noise. */
export function renderRound(options: RenderOptions): Float32Array {
  const { sampleRate, lengthFrames, noiseRms } = options;
  const startFrame = options.recordingStartFrame ?? 0;
  const out = new Float64Array(lengthFrames);
  addSweeps(out, startFrame, sampleRate, options);
  for (const extra of options.extra ?? []) {
    if (extra.kind === "sweeps") {
      addSweeps(out, startFrame, sampleRate, extra);
      continue;
    }
    const step = (2 * Math.PI * extra.hz) / sampleRate;
    for (let i = 0; i < lengthFrames; i++) out[i] = out[i]! + extra.amplitude * Math.sin(step * (startFrame + i));
  }
  if (noiseRms > 0) {
    const random = mulberry32(options.noiseSeed ?? 1);
    for (let i = 0; i < lengthFrames; i++) out[i] = out[i]! + noiseRms * gaussian(random);
  }
  return Float32Array.from(out);
}
