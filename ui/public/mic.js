// Runs where the browser handles sound, and hands the microphone's samples
// to the console (src/speech/mic.ts).
class Mic extends AudioWorkletProcessor {
  constructor() {
    super();
    this.buf = new Float32Array(2048);
    this.n = 0;
  }
  process(inputs) {
    const input = inputs[0];
    if (!input || input.length === 0) return true;
    const frames = input[0].length;
    for (let i = 0; i < frames; i++) {
      let v = 0;
      for (const channel of input) v += channel[i];
      this.buf[this.n++] = v / input.length;
      if (this.n === this.buf.length) {
        this.port.postMessage(this.buf);
        this.buf = new Float32Array(2048);
        this.n = 0;
      }
    }
    return true;
  }
}
registerProcessor("aspen-mic", Mic);
