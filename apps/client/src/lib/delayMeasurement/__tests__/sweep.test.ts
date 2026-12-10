import { describe, expect, it } from "bun:test";
import {
  AUDIBLE,
  FADE_MS,
  GAP_MAX_MS,
  GAP_MIN_MS,
  LEAD_MS,
  MAX_DELAY_MS,
  MAX_SPREAD_MS,
  MIN_DELAY_MS,
  MIN_FOUND,
  NEAR_ULTRASONIC,
  NOISE_HALF_MS,
  PEAK_TO_NOISE_MIN,
  SEARCH_HALF_MS,
  SWEEP_COUNT,
  SWEEP_MS,
  TAIL_MS,
} from "../params";
import {
  makeGapsMs,
  makeSweep,
  makeSweepQuadrature,
  playOffsetsMs,
  roundDurationMs,
  sweepQuadratureValue,
  sweepValue,
} from "../sweep";

function maxAbs(band: typeof AUDIBLE, fromMs: number, toMs: number): number {
  let max = 0;
  for (let i = 0; i < 2400; i++) {
    const ms = (i / 48000) * 1000;
    if (ms >= fromMs && ms < toMs) max = Math.max(max, Math.abs(sweepValue(band, i / 48000)));
  }
  return max;
}

function zeroCrossings(samples: Float32Array, rate: number, fromMs: number, toMs: number): number {
  let count = 0;
  const from = Math.round((fromMs * rate) / 1000);
  const to = Math.round((toMs * rate) / 1000);
  for (let i = from + 1; i < to; i++) if (samples[i - 1] < 0 !== samples[i] < 0) count++;
  return count;
}

describe("parameters", () => {
  it("match the shared values of Plan 2", () => {
    expect([NEAR_ULTRASONIC.startHz, NEAR_ULTRASONIC.endHz, NEAR_ULTRASONIC.level]).toEqual([17000, 20000, 0.3]);
    expect([AUDIBLE.startHz, AUDIBLE.endHz, AUDIBLE.level]).toEqual([1000, 8000, 0.1]);
    expect([SWEEP_COUNT, SWEEP_MS, FADE_MS, GAP_MIN_MS, GAP_MAX_MS, LEAD_MS, TAIL_MS]).toEqual([
      8, 50, 5, 350, 550, 300, 100,
    ]);
    expect([MIN_DELAY_MS, MAX_DELAY_MS]).toEqual([0, 1000]);
    expect([SEARCH_HALF_MS, NOISE_HALF_MS, PEAK_TO_NOISE_MIN, MIN_FOUND, MAX_SPREAD_MS]).toEqual([5, 20, 8, 6, 3]);
  });
});

describe("sweep", () => {
  it("is silent outside its 50 ms and starts at 0", () => {
    for (const t of [-0.001, 0.05, 0.051]) expect(sweepValue(NEAR_ULTRASONIC, t)).toBe(0);
    expect(sweepValue(NEAR_ULTRASONIC, 0)).toBe(0);
    expect(Math.abs(makeSweep(NEAR_ULTRASONIC, 48000)[0])).toBeLessThan(1e-9);
  });

  it("has length 2400 at 48 kHz and 2205 at 44.1 kHz", () => {
    expect(makeSweep(AUDIBLE, 48000).length).toBe(2400);
    expect(makeSweep(AUDIBLE, 44100).length).toBe(2205);
    expect(makeSweepQuadrature(AUDIBLE, 44100).length).toBe(2205);
  });

  it("has a quadrature with the same envelope and the cos phase", () => {
    // sin² + cos² = envelope²: 1 between the fades, the raised cosine² in a fade, 0 outside.
    const fadeAt1Ms = 0.5 * (1 - Math.cos(Math.PI * 0.2));
    for (const band of [NEAR_ULTRASONIC, AUDIBLE]) {
      for (const tSec of [0.0123, 0.025, 0.0449]) {
        expect(sweepValue(band, tSec) ** 2 + sweepQuadratureValue(band, tSec) ** 2).toBeCloseTo(1, 12);
      }
      expect(sweepValue(band, 0.001) ** 2 + sweepQuadratureValue(band, 0.001) ** 2).toBeCloseTo(fadeAt1Ms ** 2, 12);
      for (const tSec of [-0.001, 0.05]) expect(sweepQuadratureValue(band, tSec)).toBe(0);
    }
    const t = 0.02;
    const phase = 2 * Math.PI * (17000 * t + (3000 * t * t) / (2 * 0.05));
    expect(sweepQuadratureValue(NEAR_ULTRASONIC, t)).toBeCloseTo(Math.cos(phase), 9);
    expect(makeSweepQuadrature(NEAR_ULTRASONIC, 48000)[960]).toBeCloseTo(Math.cos(phase), 6);
  });

  it("fades in over 5 ms", () => {
    expect(maxAbs(NEAR_ULTRASONIC, 0, 1)).toBeLessThan(0.1);
    expect(maxAbs(NEAR_ULTRASONIC, 10, 20)).toBeGreaterThan(0.99);
  });

  it("rises through its band", () => {
    const near = zeroCrossings(makeSweep(NEAR_ULTRASONIC, 48000), 48000, 10, 20);
    expect(Math.abs(near - 358)).toBeLessThanOrEqual(3);
    const audible = zeroCrossings(makeSweep(AUDIBLE, 48000), 48000, 10, 20);
    expect(Math.abs(audible - 62)).toBeLessThanOrEqual(3);
  });

  it("gives 7 gaps in 350-550 ms and offsets that start at 0", () => {
    const calls: number[] = [];
    makeGapsMs(() => {
      calls.push(1);
      return 0;
    });
    expect(calls.length).toBe(7);
    expect(makeGapsMs(() => 0)).toEqual([350, 350, 350, 350, 350, 350, 350]);
    for (const gap of makeGapsMs(() => 0.999999)) {
      expect(gap).toBeLessThan(550);
      expect(gap).toBeGreaterThan(549.9);
    }
    expect(playOffsetsMs([350, 400, 450, 500, 550, 350, 400])).toEqual([0, 350, 750, 1200, 1700, 2250, 2600, 3000]);
  });

  it("sums the round duration", () => {
    expect(roundDurationMs([350, 400, 450, 500, 550, 350, 400], 1000)).toBe(300 + 3000 + 50 + 1000 + 100);
  });
});
