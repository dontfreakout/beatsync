const MIC_DELAY_MIN_MS = 0;
const MIC_DELAY_MAX_MS = 150;

/** Positive nudge plays earlier. */
export function webNudgeMs(p: { delayMs: number; outputLatencyMs: number; inputDelayMs: number }): number {
  return Math.round(p.delayMs - p.outputLatencyMs - p.inputDelayMs);
}

export function micDelayFromCalibration(p: {
  delayMs: number;
  outputLatencyMs: number;
  baseLatencyMs: number;
}): { ok: true; micDelayMs: number } | { ok: false } {
  const micDelayMs = p.delayMs - p.outputLatencyMs - p.baseLatencyMs;
  if (!Number.isFinite(micDelayMs) || micDelayMs < MIC_DELAY_MIN_MS || micDelayMs > MIC_DELAY_MAX_MS) {
    return { ok: false };
  }
  return { ok: true, micDelayMs };
}

export type InputDelaySource = "calibrated" | "reported" | "none";

export function chooseInputDelay(p: { calibratedMs: number | null; reportedLatencySec: number | undefined }): {
  inputDelayMs: number;
  source: InputDelaySource;
} {
  if (p.calibratedMs !== null) return { inputDelayMs: p.calibratedMs, source: "calibrated" };
  const r = p.reportedLatencySec;
  if (r !== undefined && Number.isFinite(r) && r >= 0) return { inputDelayMs: r * 1000, source: "reported" };
  return { inputDelayMs: 0, source: "none" };
}
