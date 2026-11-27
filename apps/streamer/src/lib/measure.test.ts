import { describe, expect, test } from "bun:test";

import { type MeasureDone, type MeasureErrorName, measureErrorText, measureLabel, resultText } from "./measure";

describe("measureLabel", () => {
  test("shows the idle label and the progress", () => {
    expect(measureLabel(null)).toBe("Measure delay");
    expect(measureLabel({ band: "audible", played: 3, of: 8 })).toBe("Measuring 3/8");
  });
});

describe("resultText", () => {
  test("rounds the delay and halves the spread", () => {
    const done: MeasureDone = { kind: "done", delayMs: 182.3, spreadMs: 1.0, band: "audible", nudgeMs: 182 };
    expect(resultText(done)).toBe("Delay 182 ms (±0.5 ms). Nudge set.");
  });
});

describe("measureErrorText", () => {
  test("gives the exact texts", () => {
    expect(measureErrorText("no-microphone")).toBe(
      "No microphone found. Connect one that is not the Bluetooth speaker."
    );
    expect(measureErrorText("not-found")).toBe("Measurement failed. Turn the volume up or move the microphone closer.");
    expect(measureErrorText("spread")).toBe("The results differ too much. Try again in a quieter place.");
    expect(measureErrorText("microphone-failed")).toBe("The microphone could not be opened.");
  });
  test("shows nothing for cancelled and busy", () => {
    const silent: MeasureErrorName[] = ["cancelled", "busy"];
    for (const e of silent) expect(measureErrorText(e)).toBeNull();
  });
});
