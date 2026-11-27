import { describe, expect, test } from "bun:test";
import type { MeasureError, MeasureResult } from "../measure";
import { errorMessage, resultText } from "../messages";

type Ok = Extract<MeasureResult, { ok: true }>;
const ok = (over: Partial<Ok> = {}): Ok => ({
  ok: true,
  outputDelayMs: 182.3,
  spreadMs: 1.0,
  band: "near-ultrasonic",
  nudgeMs: 100,
  inputSource: "calibrated",
  ...over,
});

describe("resultText", () => {
  test("rounds the delay and halves the spread", () => {
    expect(resultText(ok()).line).toBe("Delay 182 ms (±0.5 ms). Nudge set.");
  });

  test("adds the note only without a microphone delay", () => {
    expect(resultText(ok()).note).toBeNull();
    expect(resultText(ok({ inputSource: "reported" })).note).toBeNull();
    expect(resultText(ok({ inputSource: "none" })).note).toBe(
      "Microphone not calibrated: the value can be up to about 40 ms too high."
    );
  });
});

describe("errorMessage", () => {
  const expected: Record<MeasureError, string | null> = {
    insecure: "The microphone needs HTTPS.",
    permission: "Allow the microphone to measure the delay.",
    "no-mic": "No microphone found. Connect one that is not the Bluetooth speaker.",
    "not-found": "Measurement failed. Turn the volume up or move the microphone closer.",
    spread: "The results differ too much. Try again in a quieter place.",
    "mic-on-output": "The microphone is part of the speaker. Use the computer's microphone.",
    "devices-changed": "The audio devices changed. Try again.",
    "output-untrusted": "Switch the output to the computer's speakers or wired speakers first.",
    "output-unknown":
      "This browser does not report the output delay. Calibration is not possible here. Use Measure delay without it.",
    "calibration-range": "Calibration failed. Try again.",
    "mic-unknown":
      "The browser does not show which microphone it uses. Disconnect the other microphones and try again.",
    "audio-off": "Start the audio first.",
    cancelled: null,
    busy: null,
  };
  for (const [code, text] of Object.entries(expected)) {
    test(code, () => expect(errorMessage(code as MeasureError)).toBe(text));
  }
});
