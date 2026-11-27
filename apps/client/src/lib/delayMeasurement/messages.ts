import type { MeasureError, MeasureResult } from "./measure";

const ERROR_TEXT: Record<MeasureError, string | null> = {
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
  "mic-unknown": "The browser does not show which microphone it uses. Disconnect the other microphones and try again.",
  "audio-off": "Start the audio first.",
  cancelled: null,
  busy: null,
};

/** The text for an error, or null when the UI shows nothing ("cancelled", "busy"). */
export function errorMessage(error: MeasureError): string | null {
  return ERROR_TEXT[error];
}

export function resultText(r: Extract<MeasureResult, { ok: true }>): { line: string; note: string | null } {
  return {
    line: `Delay ${Math.round(r.outputDelayMs)} ms (±${(r.spreadMs / 2).toFixed(1)} ms). Nudge set.`,
    note: r.inputSource === "none" ? "Microphone not calibrated: the value can be up to about 40 ms too high." : null,
  };
}

export function calibrationText(micDelayMs: number): string {
  return `Microphone delay ${Math.round(micDelayMs)} ms saved.`;
}
