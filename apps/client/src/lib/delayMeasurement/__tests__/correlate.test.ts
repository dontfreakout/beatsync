import { describe, expect, it } from "bun:test";
import { correlate } from "../correlate";
import { NEAR_ULTRASONIC } from "../params";
import { makeSweep } from "../sweep";

function mulberry32(seed: number): () => number {
  let a = seed;
  return () => {
    a = (a + 0x6d2b79f5) | 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

function randomArray(length: number, random: () => number): Float32Array {
  const out = new Float32Array(length);
  for (let i = 0; i < length; i++) out[i] = random() * 2 - 1;
  return out;
}

function direct(signal: Float32Array, kernel: Float32Array, lagStart: number, lagCount: number): Float64Array {
  const out = new Float64Array(lagCount);
  for (let k = 0; k < lagCount; k++) {
    let sum = 0;
    for (let n = 0; n < kernel.length; n++) {
      const i = lagStart + k + n;
      if (i >= 0 && i < signal.length) sum += signal[i]! * kernel[n]!;
    }
    out[k] = sum;
  }
  return out;
}

describe("correlate", () => {
  it("equals the direct correlation, including lags outside the signal", () => {
    const random = mulberry32(1);
    const signal = randomArray(5000, random);
    const kernel = randomArray(300, random);
    const fast = correlate(signal, kernel, -50, 4900);
    const slow = direct(signal, kernel, -50, 4900);
    expect(fast.length).toBe(4900);
    let worst = 0;
    for (let k = 0; k < slow.length; k++) worst = Math.max(worst, Math.abs(fast[k]! - slow[k]!));
    expect(worst).toBeLessThan(1e-6);
  });

  it("peaks at the delay of a delayed sweep", () => {
    const sweep = makeSweep(NEAR_ULTRASONIC, 48000);
    const delay = 1234;
    const signal = new Float32Array(sweep.length + 5000);
    signal.set(sweep, delay);
    const out = correlate(signal, sweep, 0, 5000);
    let best = 0;
    for (let k = 1; k < out.length; k++) if (out[k]! > out[best]!) best = k;
    expect(best).toBe(delay);
  });

  it("handles the coarse search size in under 2 s", () => {
    const random = mulberry32(2);
    const signal = randomArray(250000, random);
    const kernel = randomArray(19200, random);
    const start = performance.now();
    const out = correlate(signal, kernel, 0, 192000);
    expect(performance.now() - start).toBeLessThan(2000);
    expect(out.length).toBe(192000);
  });
});
