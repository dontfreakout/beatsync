const INITIAL_CAPACITY = 1 << 16;

/** Collects AudioWorklet chunks by their absolute frame number. Gaps are zero-filled. */
export class RecordingBuffer {
  private data = new Float32Array(INITIAL_CAPACITY);
  private firstFrame: number | null = null;
  private length = 0; // frames from firstFrame to the last written frame

  push(startFrame: number, samples: Float32Array): void {
    if (this.firstFrame === null) this.firstFrame = startFrame;
    let offset = startFrame - this.firstFrame;
    let chunk = samples;
    if (offset < 0) {
      chunk = samples.subarray(Math.min(-offset, samples.length));
      offset = 0;
    }
    if (chunk.length === 0) return;
    const end = offset + chunk.length;
    if (end > this.data.length) {
      let capacity = this.data.length;
      while (capacity < end) capacity *= 2;
      const grown = new Float32Array(capacity);
      grown.set(this.data.subarray(0, this.length));
      this.data = grown;
    }
    this.data.set(chunk, offset);
    if (end > this.length) this.length = end;
  }

  result(): { startFrame: number; samples: Float32Array } {
    return { startFrame: this.firstFrame ?? 0, samples: this.data.slice(0, this.length) };
  }
}
