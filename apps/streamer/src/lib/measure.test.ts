import { describe, expect, test } from "bun:test";

import {
  type MeasureDone,
  type MeasureErrorName,
  measureErrorText,
  measureLabel,
  otherAppsText,
  resultText,
} from "./measure";

describe("measureLabel", () => {
  test("shows the idle label and the progress", () => {
    expect(measureLabel(null)).toBe("Measure delay");
    expect(measureLabel({ round: 1, band: "audible", played: 3, of: 8 })).toBe("Measuring 3/8");
    expect(measureLabel({ round: 4, band: "audible", played: 0, of: 8 })).toBe("Measuring 0/8 (round 4)");
  });
});

describe("resultText", () => {
  test("shows the whole delay, its two parts and half of the spread", () => {
    const done: MeasureDone = {
      kind: "done",
      delayMs: 4.6,
      spreadMs: 1.0,
      band: "audible",
      nudgeMs: 5,
      outputMs: 145.1,
    };
    expect(resultText(done)).toBe("Speaker delay 150 ms (145 ms known + 5 ms measured, ±0.5 ms). Nudge set.");
  });
  test("a speaker that is faster than the system reports", () => {
    const done: MeasureDone = {
      kind: "done",
      delayMs: -3.2,
      spreadMs: 0.4,
      band: "near-ultrasonic",
      nudgeMs: -3,
      outputMs: 21.6,
    };
    expect(resultText(done)).toBe("Speaker delay 19 ms (22 ms known − 3 ms measured, ±0.2 ms). Nudge set.");
  });
});

describe("measureErrorText", () => {
  test("gives the exact texts", () => {
    expect(measureErrorText("no-microphone")).toBe(
      "No microphone found. Connect one that is not the Bluetooth speaker."
    );
    expect(measureErrorText("not-found")).toBe(
      "Measurement failed. Stop other sound on this speaker, turn the volume up or move the microphone closer."
    );
    expect(measureErrorText("spread")).toBe(
      "The speaker delay is not stable. Wait a minute after the sound starts, then try again."
    );
    expect(measureErrorText("microphone-failed")).toBe("The microphone could not be opened.");
  });
  test("shows nothing for cancelled and busy", () => {
    const silent: MeasureErrorName[] = ["cancelled", "busy"];
    for (const e of silent) expect(measureErrorText(e)).toBeNull();
  });
});

describe("otherAppsText", () => {
  test("names the programs, and shows nothing without one", () => {
    expect(otherAppsText(["Google Chrome", "Slack"])).toBe("These programs have sound open: Google Chrome, Slack.");
    expect(otherAppsText([])).toBeNull();
  });
});
