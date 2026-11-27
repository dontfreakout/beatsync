import { describe, expect, it } from "bun:test";
import { detectRound, type RoundResult } from "../detect";
import { AUDIBLE, LEAD_MS, MAX_DELAY_MS, MIN_DELAY_MS, NEAR_ULTRASONIC, type SweepBand } from "../params";
import { makeGapsMs, playOffsetsMs, roundDurationMs } from "../sweep";
import { mulberry32, renderRound, type ExtraSignal } from "./synth";

interface Layout {
  band: SweepBand;
  sampleRate: number;
  recordingStartFrame: number;
  playFrames: number[];
  lengthFrames: number;
}

/** A round as the web client records it: the context has run for a while; the recording starts before the round. */
function layout(band: SweepBand, sampleRate = 48000): Layout {
  const gaps = makeGapsMs(mulberry32(1));
  const recordingStartFrame = 1_234_567;
  const roundStartFrame = recordingStartFrame + 321;
  const playFrames = playOffsetsMs(gaps).map(
    (ms) => roundStartFrame + Math.round(((LEAD_MS + ms) * sampleRate) / 1000)
  );
  const lengthFrames = 321 + Math.round((roundDurationMs(gaps, MAX_DELAY_MS) * sampleRate) / 1000);
  return { band, sampleRate, recordingStartFrame, playFrames, lengthFrames };
}

function run(
  round: Layout,
  delayMs: number | (number | null)[],
  options: { noiseRms?: number; extra?: ExtraSignal[] } = {}
): RoundResult {
  const recording = renderRound({
    ...round,
    delayMs,
    noiseRms: options.noiseRms ?? 0.1 * round.band.level,
    extra: options.extra,
  });
  return detectRound({
    recording,
    recordingStartFrame: round.recordingStartFrame,
    sampleRate: round.sampleRate,
    band: round.band,
    playFrames: round.playFrames,
    minDelayMs: MIN_DELAY_MS,
    maxDelayMs: MAX_DELAY_MS,
  });
}

function expectDelay(result: RoundResult, delayMs: number, toleranceMs: number): void {
  if (!result.ok) throw new Error(`rejected: ${JSON.stringify(result)}`);
  expect(Math.abs(result.delayMs - delayMs)).toBeLessThan(toleranceMs);
}

describe("detectRound", () => {
  it("finds a fractional delay of the near-ultrasonic sweeps, each relative to its own play frame", () => {
    const result = run(layout(NEAR_ULTRASONIC), 123.4567);
    expectDelay(result, 123.4567, 0.1);
    if (!result.ok) return;
    expect(result.found).toBe(8);
    expect(result.spreadMs).toBeLessThan(0.2);
    expect(result.delaysMs.length).toBe(8);
    for (const delay of result.delaysMs) expect(Math.abs(delay - 123.4567)).toBeLessThan(0.1);
  });

  it("finds the delay of the audible sweeps", () => {
    expectDelay(run(layout(AUDIBLE), 250), 250, 0.1);
  });

  it("measures as precisely at 44.1 kHz", () => {
    expectDelay(run(layout(NEAR_ULTRASONIC, 44100), 187.25), 187.25, 0.1);
  });

  it("finds delays near both ends of the range", () => {
    const round = layout(NEAR_ULTRASONIC);
    expectDelay(run(round, 0.5), 0.5, 0.1);
    expectDelay(run(round, 990), 990, 0.1);
  });

  it("finds the delay at low SNR", () => {
    const round = layout(NEAR_ULTRASONIC);
    expectDelay(run(round, 210.3, { noiseRms: NEAR_ULTRASONIC.level * Math.sqrt(10) }), 210.3, 0.2);
  });

  it("is not disturbed by loud music below the sweep band", () => {
    const extra: ExtraSignal[] = [220, 440, 1000, 3000].map((hz) => ({
      kind: "sine",
      hz,
      amplitude: 3 * NEAR_ULTRASONIC.level,
    }));
    expectDelay(run(layout(NEAR_ULTRASONIC), 345.67, { extra }), 345.67, 0.1);
  });

  it("rejects a recording with noise only as not found", () => {
    const result = run(layout(NEAR_ULTRASONIC), [null, null, null, null, null, null, null, null]);
    expect(result).toMatchObject({ ok: false, reason: "not-found" });
  });

  it("rejects a round with only 5 of the 8 sweeps as not found", () => {
    const result = run(layout(NEAR_ULTRASONIC), [150, null, 150, 150, null, 150, null, 150]);
    expect(result).toMatchObject({ ok: false, reason: "not-found", found: 5 });
  });

  it("rejects sweeps found at delays more than 3 ms apart as spread", () => {
    const result = run(layout(NEAR_ULTRASONIC), [200, 200, 200, 200, 204, 204, 204, 204]);
    expect(result).toMatchObject({ ok: false, reason: "spread", found: 8 });
    if (result.ok) return;
    expect(result.spreadMs).toBeGreaterThan(3.9);
  });

  it("never takes another device's sweeps with other random gaps for this round's sweeps", () => {
    const round = layout(NEAR_ULTRASONIC);
    const sampleRate = round.sampleRate;
    const delayMs = 300;
    let okCount = 0;
    for (let seed = 2; seed <= 21; seed++) {
      const foreignStartFrame = round.playFrames[0]! + ((delayMs + 137) * sampleRate) / 1000;
      const foreign: ExtraSignal = {
        kind: "sweeps",
        band: NEAR_ULTRASONIC,
        playFrames: playOffsetsMs(makeGapsMs(mulberry32(seed))).map(
          (ms) => foreignStartFrame + (ms * sampleRate) / 1000
        ),
        delayMs: 0,
      };
      const result = run(round, delayMs, { extra: [foreign] });
      if (result.ok) {
        okCount++;
        expect(Math.abs(result.delayMs - delayMs)).toBeLessThan(0.1);
      }
    }
    expect(okCount).toBeGreaterThanOrEqual(15);
  });

  it("accepts 7 of 8 sweeps when the recording ends 3 ms after the last arrival", () => {
    const round = layout(NEAR_ULTRASONIC);
    const delayMs = 150;
    const full = renderRound({
      ...round,
      delayMs,
      noiseRms: 0.1 * NEAR_ULTRASONIC.level,
    });
    const arrival = round.playFrames[7]! - round.recordingStartFrame + (delayMs * round.sampleRate) / 1000;
    const cut = Math.round(arrival + (3 * round.sampleRate) / 1000);
    expect(cut).toBeLessThan(full.length);
    const result = detectRound({
      recording: full.subarray(0, cut),
      recordingStartFrame: round.recordingStartFrame,
      sampleRate: round.sampleRate,
      band: round.band,
      playFrames: round.playFrames,
      minDelayMs: MIN_DELAY_MS,
      maxDelayMs: MAX_DELAY_MS,
    });
    if (!result.ok) throw new Error(`rejected: ${JSON.stringify(result)}`);
    expect(result.found).toBe(7);
    expect(result.delaysMs.length).toBe(7);
    expect(Math.abs(result.delayMs - delayMs)).toBeLessThan(0.1);
  });

  it("locates fractional delays within 10 us (the envelope, not a carrier lobe)", () => {
    const round = layout(NEAR_ULTRASONIC);
    for (let k = 0; k < 12; k++) {
      const delayMs = 100 + k * 0.37;
      const result = run(round, delayMs);
      if (!result.ok) throw new Error(`rejected at ${delayMs}: ${JSON.stringify(result)}`);
      for (const value of result.delaysMs) expect(Math.abs(value - delayMs)).toBeLessThan(0.01);
    }
  });

  it("never reports a wrong value for an audible round with loud in-band tones", () => {
    const round = layout(AUDIBLE);
    const random = mulberry32(99);
    const hzs = Array.from({ length: 12 }, () => 100 + random() * 7900);
    const delayMs = 210;
    for (const factor of [1, 3, 10, 30]) {
      const extra: ExtraSignal[] = hzs.map((hz) => ({ kind: "sine", hz, amplitude: factor * AUDIBLE.level }));
      const result = run(round, delayMs, { extra });
      if (factor === 1) expectDelay(result, delayMs, 0.1);
      else if (result.ok) expect(Math.abs(result.delayMs - delayMs)).toBeLessThan(0.1);
    }
  });
});
