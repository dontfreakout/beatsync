import { describe, expect, it } from "bun:test";
import { RecordingBuffer } from "../recordingBuffer";

const fill = (n: number, v: number) => new Float32Array(n).fill(v);

describe("RecordingBuffer", () => {
  it("fills a frame gap with zeros", () => {
    const b = new RecordingBuffer();
    b.push(1000, fill(128, 1));
    b.push(1256, fill(128, 2));
    const r = b.result();
    expect(r.startFrame).toBe(1000);
    expect(r.samples.length).toBe(384);
    expect(r.samples[127]).toBe(1);
    expect(r.samples[128]).toBe(0);
    expect(r.samples[255]).toBe(0);
    expect(r.samples[256]).toBe(2);
  });

  it("overwrites only its own frames on overlap", () => {
    const b = new RecordingBuffer();
    b.push(0, fill(100, 1));
    b.push(50, fill(100, 2));
    const r = b.result();
    expect(r.samples.length).toBe(150);
    expect(r.samples[49]).toBe(1);
    expect(r.samples[50]).toBe(2);
    expect(r.samples[149]).toBe(2);
  });

  it("ignores the part before the first frame", () => {
    const b = new RecordingBuffer();
    b.push(100, fill(10, 1));
    b.push(95, fill(10, 3));
    const r = b.result();
    expect(r.startFrame).toBe(100);
    expect(r.samples.length).toBe(10);
    expect(Array.from(r.samples.slice(0, 5))).toEqual([3, 3, 3, 3, 3]);
    expect(r.samples[5]).toBe(1);
  });

  it("grows over many chunks", () => {
    const b = new RecordingBuffer();
    for (let i = 0; i < 2000; i++) b.push(i * 128, fill(128, 1));
    expect(b.result().samples.length).toBe(2000 * 128);
  });
});
