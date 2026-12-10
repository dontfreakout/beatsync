import { beforeEach, describe, expect, it } from "bun:test";
import { loadMicDelayMs, saveMicDelayMs } from "../calibrationStore";
import {
  calibrateMicrophone,
  measureAndSetNudge,
  measureDelay,
  MeasureIoError,
  type MeasurementIo,
  type RoundRecording,
} from "../measure";
import { LEAD_MS, MAX_DELAY_MS, type SweepBand } from "../params";
import { roundDurationMs } from "../sweep";
import { mulberry32, renderRound } from "./synth";

const SAMPLE_RATE = 48000;
const MIC = "mic-1";

type RoundScript =
  | { kind: "delay"; delayMs: number | (number | null)[] }
  | { kind: "noise" }
  | { kind: "changed"; delayMs: number }
  | { kind: "throw"; error: Error }
  | { kind: "wait"; gate: Promise<void>; delayMs: number };

class FakeIo implements MeasurementIo {
  readonly sampleRate = SAMPLE_RATE;
  calls: string[] = [];
  bands: string[] = [];
  openError: Error | null = null;
  constructor(
    private rounds: RoundScript[],
    private reportedLatencySec?: number,
    private micDeviceId: string | null = MIC
  ) {}

  async open() {
    this.calls.push("open");
    if (this.openError) throw this.openError;
    return { micDeviceId: this.micDeviceId, reportedLatencySec: this.reportedLatencySec };
  }

  async runRound(
    band: SweepBand,
    offsetsMs: number[],
    _signal: AbortSignal,
    onSweep: (n: number) => void
  ): Promise<RoundRecording> {
    this.calls.push("round");
    this.bands.push(band.name);
    const script = this.rounds.shift() ?? { kind: "noise" };
    if (script.kind === "throw") throw script.error;
    if (script.kind === "wait") await script.gate;
    const roundStart = 1_000_000;
    const recordingStartFrame = roundStart - 100;
    const playFrames = offsetsMs.map((o) => roundStart + Math.round((LEAD_MS + o) * 48));
    const gaps = offsetsMs.slice(1).map((o, i) => o - offsetsMs[i]!);
    const lengthFrames = 100 + Math.round((roundDurationMs(gaps, MAX_DELAY_MS) * SAMPLE_RATE) / 1000);
    const recording = renderRound({
      band,
      sampleRate: SAMPLE_RATE,
      playFrames,
      recordingStartFrame,
      lengthFrames,
      delayMs: "delayMs" in script ? script.delayMs : offsetsMs.map(() => null),
      noiseRms: 0.1 * band.level,
    });
    for (let n = 1; n <= 8; n++) onSweep(n);
    return { recording, recordingStartFrame, playFrames, devicesChanged: script.kind === "changed" };
  }

  async close() {
    this.calls.push("close");
  }
}

function options(signal = new AbortController().signal, progress: number[] = []) {
  return { random: mulberry32(7), signal, onProgress: (n: number) => progress.push(n) };
}

function deps(io: FakeIo, current = 4) {
  const applied: number[] = [];
  return {
    applied,
    deps: {
      outputLatencyMs: () => 20,
      currentNudgeMs: () => current,
      applyNudgeDelta: (d: number) => {
        io.calls.push("apply");
        applied.push(d);
      },
    },
  };
}

beforeEach(() => localStorage.clear());

describe("measureAndSetNudge", () => {
  it("applies the nudge delta once, after close, on a round 1 success", async () => {
    const io = new FakeIo([{ kind: "delay", delayMs: 150 }], 0.01);
    const d = deps(io);
    const result = await measureAndSetNudge(io, d.deps, options());
    expect(result).toMatchObject({ ok: true, band: "near-ultrasonic", inputSource: "reported", nudgeMs: 120 });
    if (result.ok) expect(Math.abs(result.outputDelayMs - 140)).toBeLessThan(0.2);
    expect(d.applied).toEqual([116]);
    expect(io.calls).toEqual(["open", "round", "close", "apply"]);
  });

  it("uses the saved calibration of the microphone as input delay", async () => {
    saveMicDelayMs(MIC, 30);
    const io = new FakeIo([{ kind: "delay", delayMs: 150 }], 0.01);
    const result = await measureAndSetNudge(io, deps(io).deps, options());
    expect(result).toMatchObject({ ok: true, inputSource: "calibrated", nudgeMs: 100 });
  });

  it("uses no calibrated value when the microphone device is unknown", async () => {
    saveMicDelayMs("default", 30);
    const io = new FakeIo([{ kind: "delay", delayMs: 150 }], 0.01, null);
    const result = await measureAndSetNudge(io, deps(io).deps, options());
    expect(result).toMatchObject({ ok: true, inputSource: "reported", nudgeMs: 120 });
    const none = new FakeIo([{ kind: "delay", delayMs: 150 }], undefined, null);
    expect(await measureAndSetNudge(none, deps(none).deps, options())).toMatchObject({ ok: true, inputSource: "none" });
  });

  it("falls back to the audible round only after a not-found round", async () => {
    const io = new FakeIo([{ kind: "noise" }, { kind: "delay", delayMs: 100 }]);
    const result = await measureAndSetNudge(io, deps(io).deps, options());
    expect(result).toMatchObject({ ok: true, band: "audible" });
    expect(io.bands).toEqual(["near-ultrasonic", "audible"]);
  });

  it("ends with not-found when both rounds find nothing", async () => {
    const io = new FakeIo([{ kind: "noise" }, { kind: "noise" }]);
    const d = deps(io);
    expect(await measureAndSetNudge(io, d.deps, options())).toEqual({ ok: false, error: "not-found" });
    expect(d.applied).toEqual([]);
  });

  it("stops at once on a spread failure", async () => {
    const io = new FakeIo([{ kind: "delay", delayMs: [200, 200, 200, 200, 204, 204, 204, 204] }]);
    const d = deps(io);
    expect(await measureAndSetNudge(io, d.deps, options())).toEqual({ ok: false, error: "spread" });
    expect(io.bands).toEqual(["near-ultrasonic"]);
    expect(d.applied).toEqual([]);
  });

  it("fails with devices-changed and sets no nudge", async () => {
    const io = new FakeIo([{ kind: "changed", delayMs: 150 }]);
    const d = deps(io);
    expect(await measureAndSetNudge(io, d.deps, options())).toEqual({ ok: false, error: "devices-changed" });
    expect(d.applied).toEqual([]);
  });

  it("returns cancelled after an abort during round 1, closes, and sets no nudge", async () => {
    const controller = new AbortController();
    let release = () => {};
    const gate = new Promise<void>((resolve) => (release = resolve));
    const io = new FakeIo([{ kind: "wait", gate, delayMs: 150 }]);
    const d = deps(io);
    const pending = measureAndSetNudge(io, d.deps, options(controller.signal));
    while (!io.calls.includes("round")) await Promise.resolve();
    controller.abort();
    release();
    expect(await pending).toEqual({ ok: false, error: "cancelled" });
    expect(io.calls).toEqual(["open", "round", "close"]);
    expect(d.applied).toEqual([]);
  });

  it("does not reject when a round throws, and closes once", async () => {
    const io = new FakeIo([{ kind: "throw", error: new Error("boom") }]);
    const originalError = console.error;
    console.error = () => {};
    try {
      expect(await measureAndSetNudge(io, deps(io).deps, options())).toEqual({ ok: false, error: "not-found" });
    } finally {
      console.error = originalError;
    }
    expect(io.calls.filter((c) => c === "close")).toHaveLength(1);
  });

  it("returns the code of a MeasureIoError from open and still closes", async () => {
    const io = new FakeIo([]);
    io.openError = new MeasureIoError("mic-on-output");
    expect(await measureAndSetNudge(io, deps(io).deps, options())).toEqual({ ok: false, error: "mic-on-output" });
    expect(io.calls).toEqual(["open", "close"]);
  });

  it("returns busy for a second start while one runs, without touching io", async () => {
    let release = () => {};
    const gate = new Promise<void>((resolve) => (release = resolve));
    const first = new FakeIo([{ kind: "wait", gate, delayMs: 150 }]);
    const second = new FakeIo([]);
    const pending = measureDelay(first, options());
    expect(await measureDelay(second, options())).toEqual({ ok: false, error: "busy" });
    expect(second.calls).toEqual([]);
    release();
    await pending;
    expect((await measureDelay(new FakeIo([{ kind: "delay", delayMs: 50 }]), options())).ok).toBe(true);
  });

  it("reports progress 1..8 in order for one round", async () => {
    const io = new FakeIo([{ kind: "delay", delayMs: 80 }]);
    const progress: number[] = [];
    await measureDelay(io, options(new AbortController().signal, progress));
    expect(progress).toEqual([1, 2, 3, 4, 5, 6, 7, 8]);
  });
});

describe("calibrateMicrophone", () => {
  const calDeps = (raw: number) => ({ rawOutputLatencyMs: () => raw, baseLatencyMs: () => 10 });

  it("refuses an untrusted output latency before opening the microphone", async () => {
    const io = new FakeIo([]);
    expect(await calibrateMicrophone(io, calDeps(120), options())).toEqual({ ok: false, error: "output-untrusted" });
    expect(io.calls).toEqual([]);
  });

  it("saves the microphone delay for the microphone id", async () => {
    const io = new FakeIo([{ kind: "delay", delayMs: 60 }]);
    const result = await calibrateMicrophone(io, calDeps(20), options());
    expect(result.ok).toBe(true);
    const saved = loadMicDelayMs(MIC);
    expect(saved).not.toBeNull();
    expect(Math.abs(saved! - 30)).toBeLessThan(0.2);
  });

  it("refuses a raw output latency that is not a number", async () => {
    const io = new FakeIo([]);
    expect(await calibrateMicrophone(io, calDeps(Number.NaN), options())).toEqual({
      ok: false,
      error: "output-unknown",
    });
    expect(io.calls).toEqual([]);
  });

  it("refuses a reported output latency of 0 and saves nothing", async () => {
    const io = new FakeIo([]);
    expect(await calibrateMicrophone(io, calDeps(0), options())).toEqual({ ok: false, error: "output-unknown" });
    expect(io.calls).toEqual([]);
    expect(localStorage.length).toBe(0);
  });

  it("does not save when the microphone device is unknown", async () => {
    const io = new FakeIo([{ kind: "delay", delayMs: 60 }], undefined, null);
    expect(await calibrateMicrophone(io, calDeps(20), options())).toEqual({ ok: false, error: "mic-unknown" });
    expect(localStorage.length).toBe(0);
  });

  it("rejects an out-of-range result and saves nothing", async () => {
    const io = new FakeIo([{ kind: "delay", delayMs: 400 }]);
    expect(await calibrateMicrophone(io, calDeps(20), options())).toEqual({ ok: false, error: "calibration-range" });
    expect(loadMicDelayMs(MIC)).toBeNull();
  });
});
