import { beforeEach, describe, expect, it, spyOn } from "bun:test";
import { loadMicDelayMs, saveMicDelayMs } from "../calibrationStore";
import { isMicOnOutputDevice } from "../devices";
import { chooseInputDelay, micDelayFromCalibration, webNudgeMs } from "../formulas";

describe("webNudgeMs", () => {
  it("rounds delay minus latencies", () => {
    expect(webNudgeMs({ delayMs: 210.4, outputLatencyMs: 0, inputDelayMs: 25 })).toBe(185);
  });
  it("gives a larger nudge for a later sound", () => {
    const base = { outputLatencyMs: 0, inputDelayMs: 0 };
    expect(webNudgeMs({ delayMs: 300, ...base })).toBeGreaterThan(webNudgeMs({ delayMs: 200, ...base }));
  });
});

describe("micDelayFromCalibration", () => {
  it("subtracts output and base latency", () => {
    expect(micDelayFromCalibration({ delayMs: 52, outputLatencyMs: 20, baseLatencyMs: 10 })).toEqual({
      ok: true,
      micDelayMs: 22,
    });
  });
  it("accepts 0..150 inclusive only", () => {
    const at = (m: number) => micDelayFromCalibration({ delayMs: m, outputLatencyMs: 0, baseLatencyMs: 0 });
    expect(at(-1)).toEqual({ ok: false });
    expect(at(151)).toEqual({ ok: false });
    expect(at(0).ok).toBe(true);
    expect(at(150).ok).toBe(true);
  });
});

describe("chooseInputDelay", () => {
  it("prefers the calibrated value", () => {
    expect(chooseInputDelay({ calibratedMs: 30, reportedLatencySec: 0.012 })).toEqual({
      inputDelayMs: 30,
      source: "calibrated",
    });
  });
  it("falls back to the reported latency", () => {
    expect(chooseInputDelay({ calibratedMs: null, reportedLatencySec: 0.012 })).toEqual({
      inputDelayMs: 12,
      source: "reported",
    });
    expect(chooseInputDelay({ calibratedMs: null, reportedLatencySec: 0 })).toEqual({
      inputDelayMs: 0,
      source: "reported",
    });
  });
  it("uses none when nothing is known", () => {
    expect(chooseInputDelay({ calibratedMs: null, reportedLatencySec: undefined })).toEqual({
      inputDelayMs: 0,
      source: "none",
    });
    expect(chooseInputDelay({ calibratedMs: null, reportedLatencySec: -1 }).source).toBe("none");
    expect(chooseInputDelay({ calibratedMs: null, reportedLatencySec: NaN }).source).toBe("none");
  });
});

describe("calibrationStore", () => {
  beforeEach(() => localStorage.clear());
  it("saves and loads per device", () => {
    saveMicDelayMs("mic-a", 22.5);
    expect(loadMicDelayMs("mic-a")).toBe(22.5);
    expect(loadMicDelayMs("mic-b")).toBeNull();
  });
  it("returns null for a non-numeric value", () => {
    localStorage.setItem("beatsync-mic-delay:x", "abc");
    expect(loadMicDelayMs("x")).toBeNull();
  });
  it("returns null when getItem throws", () => {
    const spy = spyOn(Storage.prototype, "getItem").mockImplementation(() => {
      throw new Error("blocked");
    });
    try {
      expect(loadMicDelayMs("mic-a")).toBeNull();
    } finally {
      spy.mockRestore();
    }
  });
  it("swallows errors when setItem throws", () => {
    const spy = spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new Error("full");
    });
    try {
      expect(() => saveMicDelayMs("mic-a", 5)).not.toThrow();
    } finally {
      spy.mockRestore();
    }
  });
});

describe("isMicOnOutputDevice", () => {
  const mic = (groupId: string) => ({ deviceId: "mic1", groupId, kind: "audioinput" as const });
  const out = (groupId: string) => ({ deviceId: "default", groupId, kind: "audiooutput" as const });
  it("is true when the groups match", () => {
    expect(isMicOnOutputDevice([mic("g1"), out("g1")], "mic1")).toBe(true);
  });
  it("is false for different groups", () => {
    expect(isMicOnOutputDevice([mic("g1"), out("g2")], "mic1")).toBe(false);
  });
  it("is false for empty group ids", () => {
    expect(isMicOnOutputDevice([mic(""), out("")], "mic1")).toBe(false);
  });
  it("is false without an audiooutput entry", () => {
    expect(isMicOnOutputDevice([mic("g1")], "mic1")).toBe(false);
  });
  it("ignores output entries that are not default", () => {
    expect(isMicOnOutputDevice([mic("g1"), { deviceId: "other", groupId: "g1", kind: "audiooutput" }], "mic1")).toBe(
      false
    );
  });
});
