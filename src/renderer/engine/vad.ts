/**
 * Is that a human voice? Silero VAD, the 16 kHz model, run here.
 *
 * The energy gate in recorder.ts cannot answer that: music at the level of a
 * voice is the same number to it as a voice. This small network can (MIT, see
 * THIRD-PARTY-NOTICES.md). It is written out instead of taking a runtime along
 * because it is this short: a spectrum, four convolutions, one LSTM cell, one
 * output. 0.7 million multiplications for 32 ms of sound, around one per cent
 * of a core.
 *
 * silero-vad.bin holds the weights of silero_vad_16k.safetensors (6.3), float32
 * little-endian, in the order the constructor reads them.
 */

const CHUNK = 512;
/** Each piece is read with the last of the one before it. */
const CONTEXT = 64;
const FFT = 256;
const HOP = 128;
const BINS = FFT / 2 + 1;
const FRAMES = 4;
const HIDDEN = 128;

interface Conv { weight: Float32Array; bias: Float32Array; from: number; to: number; stride: number }

export class VoiceDetector {
  private readonly stft: Float32Array;
  private readonly convs: Conv[];
  private readonly inputGates: Float32Array;
  private readonly stateGates: Float32Array;
  private readonly gateBias: Float32Array;
  private readonly outWeight: Float32Array;
  private readonly outBias: number;

  private readonly x = new Float32Array(CONTEXT + CHUNK + CONTEXT);
  private filled = 0;
  private h = new Float32Array(HIDDEN);
  private c = new Float32Array(HIDDEN);

  constructor(weights: ArrayBuffer) {
    const all = new Float32Array(weights);
    let at = 0;
    const take = (n: number) => all.subarray(at, (at += n));
    const conv = (from: number, to: number, stride: number): Conv => ({ weight: take(from * to * 3), bias: take(to), from, to, stride });
    this.stft = take(2 * BINS * FFT);
    this.convs = [conv(BINS, 128, 1), conv(128, 64, 2), conv(64, 64, 2), conv(64, HIDDEN, 1)];
    this.inputGates = take(4 * HIDDEN * HIDDEN);
    this.stateGates = take(4 * HIDDEN * HIDDEN);
    const [a, b] = [take(4 * HIDDEN), take(4 * HIDDEN)];
    this.gateBias = a.map((v, i) => v + b[i]);
    this.outWeight = take(HIDDEN);
    this.outBias = take(1)[0];
    if (at !== all.length) throw new Error(`voice detector: ${all.length} weights, not ${at}`);
  }

  reset(): void {
    this.x.fill(0);
    this.h.fill(0);
    this.c.fill(0);
    this.filled = 0;
  }

  /** Feeds 16 kHz sound. The highest probability of a voice among the 32 ms
   *  pieces it completed, or null when it completed none. */
  feed(samples: Float32Array): number | null {
    let best: number | null = null;
    for (let i = 0; i < samples.length;) {
      const n = Math.min(samples.length - i, CHUNK - this.filled);
      this.x.set(samples.subarray(i, i + n), CONTEXT + this.filled);
      this.filled += n;
      i += n;
      if (this.filled < CHUNK) break;
      best = Math.max(best ?? 0, this.piece());
      this.x.copyWithin(0, CHUNK, CHUNK + CONTEXT);
      this.filled = 0;
    }
    return best;
  }

  private piece(): number {
    const { x, stft, h, c } = this;
    const end = CONTEXT + CHUNK;
    for (let i = 0; i < CONTEXT; i++) x[end + i] = x[end - 2 - i];

    let spectrum = new Float32Array(BINS * FRAMES);
    for (let b = 0; b < BINS; b++) {
      const re = b * FFT;
      const im = (b + BINS) * FFT;
      for (let t = 0; t < FRAMES; t++) {
        let r = 0;
        let j = 0;
        for (let k = 0, s = t * HOP; k < FFT; k++, s++) { r += stft[re + k] * x[s]; j += stft[im + k] * x[s]; }
        spectrum[b * FRAMES + t] = Math.sqrt(r * r + j * j);
      }
    }
    let frames = FRAMES;
    for (const layer of this.convs) [spectrum, frames] = convolve(spectrum, frames, layer);

    const gates = new Float32Array(4 * HIDDEN);
    for (let g = 0; g < gates.length; g++) {
      let sum = this.gateBias[g];
      for (let k = 0, w = g * HIDDEN; k < HIDDEN; k++, w++) sum += this.inputGates[w] * spectrum[k] + this.stateGates[w] * h[k];
      gates[g] = sum;
    }
    let out = this.outBias;
    for (let i = 0; i < HIDDEN; i++) {
      c[i] = sigmoid(gates[HIDDEN + i]) * c[i] + sigmoid(gates[i]) * Math.tanh(gates[2 * HIDDEN + i]);
      h[i] = sigmoid(gates[3 * HIDDEN + i]) * Math.tanh(c[i]);
      if (h[i] > 0) out += this.outWeight[i] * h[i];
    }
    return sigmoid(out);
  }
}

/** Kernel of three, padded by one on each side, then ReLU. */
function convolve(x: Float32Array<ArrayBuffer>, frames: number, { weight, bias, from, to, stride }: Conv): [Float32Array<ArrayBuffer>, number] {
  const n = Math.floor((frames - 1) / stride) + 1;
  const out = new Float32Array(to * n);
  for (let o = 0; o < to; o++) {
    for (let t = 0; t < n; t++) {
      let sum = bias[o];
      for (let k = 0; k < 3; k++) {
        const s = t * stride + k - 1;
        if (s < 0 || s >= frames) continue;
        for (let i = 0, w = o * from * 3 + k, p = s; i < from; i++, w += 3, p += frames) sum += weight[w] * x[p];
      }
      if (sum > 0) out[o * n + t] = sum;
    }
  }
  return [out, n];
}

const sigmoid = (v: number) => 1 / (1 + Math.exp(-v));
