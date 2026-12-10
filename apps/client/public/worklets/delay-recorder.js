// AudioWorklet processor of the speaker delay measurement
// (apps/client/src/lib/delayMeasurement/webAudioIo.ts).
//
// Port messages in: "record" starts the recording, "stop" ends it, "close" ends the
// processor for good (process() then returns false, so the node can be collected).
// Port messages out, while recording: { frame, samples } with channel 0 of input 0.
// `frame` is the context frame (`currentFrame`) of samples[0]. Render quanta are
// collected into batches of up to BATCH_FRAMES; a batch always holds consecutive frames.

const BATCH_FRAMES = 1024;

class DelayRecorderProcessor extends AudioWorkletProcessor {
  constructor() {
    super();
    this.recording = false;
    this.closed = false;
    this.batch = new Float32Array(BATCH_FRAMES);
    this.batchFrame = 0;
    this.batchLength = 0;
    this.port.onmessage = (event) => {
      if (event.data === "record") {
        this.batchLength = 0;
        this.recording = true;
      } else if (event.data === "stop") {
        this.flush();
        this.recording = false;
      } else if (event.data === "close") {
        this.flush();
        this.recording = false;
        this.closed = true;
      }
    };
  }

  flush() {
    if (this.batchLength === 0) return;
    const samples = this.batch.slice(0, this.batchLength);
    this.port.postMessage({ frame: this.batchFrame, samples }, [samples.buffer]);
    this.batchLength = 0;
  }

  process(inputs) {
    if (this.closed) return false;
    if (!this.recording) return true;

    const channel = inputs[0] && inputs[0][0];
    if (!channel) {
      // No active input in this quantum: send what we have; the main thread zero-fills the gap
      this.flush();
      return true;
    }

    const contiguous = currentFrame === this.batchFrame + this.batchLength;
    if (this.batchLength > 0 && (!contiguous || this.batchLength + channel.length > this.batch.length)) {
      this.flush();
    }
    if (channel.length > this.batch.length) this.batch = new Float32Array(channel.length);
    if (this.batchLength === 0) this.batchFrame = currentFrame;

    this.batch.set(channel, this.batchLength);
    this.batchLength += channel.length;
    if (this.batchLength === this.batch.length) this.flush();
    return true;
  }
}

registerProcessor("delay-recorder", DelayRecorderProcessor);
