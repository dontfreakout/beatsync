import { describe, expect, it } from "bun:test";
import { MAX_DELAY_MS, SWEEP_COUNT, SWEEP_MS } from "../params";
import { makeGapsMs, playOffsetsMs, roundDurationMs } from "../sweep";
import { roundFrames } from "../webAudioIo";

describe("roundFrames", () => {
  it("records for roundDurationMs, past the latest arrival of the last sweep", () => {
    const sampleRate = 44100;
    const nowSec = 12.3456789;
    const gaps = makeGapsMs(() => 0.37);
    const { startFrame, playFrames, endFrame } = roundFrames(nowSec, sampleRate, playOffsetsMs(gaps));

    expect(startFrame).toBeGreaterThanOrEqual((nowSec + 0.05) * sampleRate);
    expect(playFrames).toHaveLength(SWEEP_COUNT);
    for (const frame of playFrames) expect(Number.isInteger(frame)).toBe(true);
    expect(endFrame - startFrame).toBe(Math.round((roundDurationMs(gaps, MAX_DELAY_MS) * sampleRate) / 1000));
    const latestArrival = playFrames[SWEEP_COUNT - 1]! + ((SWEEP_MS + MAX_DELAY_MS) * sampleRate) / 1000;
    expect(endFrame).toBeGreaterThan(latestArrival);
  });
});
