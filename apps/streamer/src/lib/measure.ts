// Texts of the delay measurement (the same as the web client's).

export type MeasureBand = "near-ultrasonic" | "audible";

export type MeasureErrorName = "busy" | "no-microphone" | "microphone-failed" | "not-found" | "spread" | "cancelled";

export interface MeasureProgress {
  band: MeasureBand;
  played: number;
  of: number;
}

export interface MeasureDone {
  kind: "done";
  delayMs: number;
  spreadMs: number;
  band: MeasureBand;
  nudgeMs: number;
}

export interface MeasureFailed {
  kind: "failed";
  error: MeasureErrorName;
}

export type MeasureOutcome = MeasureDone | MeasureFailed;

export function measureLabel(progress: MeasureProgress | null): string {
  return progress ? `Measuring ${progress.played}/${progress.of}` : "Measure delay";
}

/** The spread is the full width of the results; the line shows half of it. */
export function resultText(done: MeasureDone): string {
  return `Delay ${Math.round(done.delayMs)} ms (±${(done.spreadMs / 2).toFixed(1)} ms). Nudge set.`;
}

/** `null` for a measurement that needs no message (cancelled by the user, or already running). */
export function measureErrorText(error: MeasureErrorName): string | null {
  switch (error) {
    case "no-microphone":
      return "No microphone found. Connect one that is not the Bluetooth speaker.";
    case "not-found":
      return "Measurement failed. Turn the volume up or move the microphone closer.";
    case "spread":
      return "The results differ too much. Try again in a quieter place.";
    case "microphone-failed":
      return "The microphone could not be opened.";
    case "busy":
    case "cancelled":
      return null;
  }
}
