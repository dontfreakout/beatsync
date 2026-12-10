// Texts of the delay measurement. They differ from the web client's where the app measures in
// another way: it repeats rounds until two agree, and it knows which programs play sound.

export type MeasureBand = "near-ultrasonic" | "audible";

export type MeasureErrorName = "busy" | "no-microphone" | "microphone-failed" | "not-found" | "spread" | "cancelled";

export interface MeasureProgress {
  /** The number of this round in the measurement, from 1. */
  round: number;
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
  /** The output delay that the system reports; the app plays that much early already. */
  outputMs: number;
}

export interface MeasureFailed {
  kind: "failed";
  error: MeasureErrorName;
}

export type MeasureOutcome = MeasureDone | MeasureFailed;

/** A measurement has at least two rounds; the round shows from the second one on. */
export function measureLabel(progress: MeasureProgress | null): string {
  if (!progress) return "Measure delay";
  const label = `Measuring ${progress.played}/${progress.of}`;
  return progress.round > 1 ? `${label} (round ${progress.round})` : label;
}

/**
 * The measured delay is what is left after the output delay that the system reports, so the
 * line shows the whole speaker delay and its two parts. The spread is the full width of the
 * results; the line shows half of it.
 */
export function resultText(done: MeasureDone): string {
  const known = Math.round(done.outputMs);
  const rest = Math.round(done.delayMs);
  const part = rest < 0 ? `${known} ms known − ${-rest} ms measured` : `${known} ms known + ${rest} ms measured`;
  return `Speaker delay ${known + rest} ms (${part}, ±${(done.spreadMs / 2).toFixed(1)} ms). Nudge set.`;
}

/** `null` for a measurement that needs no message (cancelled by the user, or already running). */
export function measureErrorText(error: MeasureErrorName): string | null {
  switch (error) {
    case "no-microphone":
      return "No microphone found. Connect one that is not the Bluetooth speaker.";
    case "not-found":
      return "Measurement failed. Stop other sound on this speaker, turn the volume up or move the microphone closer.";
    case "spread":
      return "The speaker delay is not stable. Wait a minute after the sound starts, then try again.";
    case "microphone-failed":
      return "The microphone could not be opened.";
    case "busy":
    case "cancelled":
      return null;
  }
}

/** The line under a failed measurement that names the programs with sound; `null` for none. */
export function otherAppsText(apps: string[]): string | null {
  return apps.length > 0 ? `These programs have sound open: ${apps.join(", ")}.` : null;
}
