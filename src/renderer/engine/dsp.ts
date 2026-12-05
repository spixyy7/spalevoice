/**
 * dsp.ts — the signal processing the recorder needs and the Web Audio API does
 * not give us.
 *
 * Everything here is plain TypeScript over Float32Array: no native module, no
 * worklet, no CSP exception. It is used from the engine renderer only.
 *
 * ── Why any of this exists ──────────────────────────────────────────────────
 * The browser ships a noise suppressor, but it is the WebRTC one: tuned to make
 * a human on the other end of a call intelligible, which is not the same thing
 * as making a transcription model accurate. It gates quiet speech, pumps the
 * level, and reshapes the spectrum in ways the model was never trained on. So
 * the app captures raw and does its own, ASR-appropriate work here:
 *
 *   Biquad          — the sections the recorder builds its filters from. It
 *                     puts an 80 Hz high-pass in the audio graph itself (a
 *                     native BiquadFilterNode, so the detector, the recorded
 *                     segment and the level meter all see the same signal), and
 *                     uses `SpeechBand` below — 300–3800 Hz — ONLY to decide
 *                     "is this speech?", never on the audio we upload.
 *   denoiseSegment  — per-utterance spectral subtraction with a noise spectrum
 *                     estimated from the utterance itself. Conservative on
 *                     purpose: over-subtraction invents "musical noise", which
 *                     is exactly the kind of artefact a transcription model
 *                     turns into invented words.
 *
 * ── Why the detector is band-limited and the audio is not ───────────────────
 * A full-band RMS gate opens on anything with energy: a desk bump is 40 Hz, a
 * keyboard click is broadband hiss, neither is speech, and both used to be
 * uploaded as an "utterance" for the model to hallucinate a sentence onto.
 * Measuring energy in the band where speech actually lives is what makes the
 * gate mean something. The uploaded audio keeps its full bandwidth minus the
 * rumble, because the model wants the spectrum it was trained on.
 */

// ─── Biquad (RBJ cookbook) ────────────────────────────────────────────────────

/** One direct-form-I biquad section. Kept as a class so a filter can hold its
 *  state across frames — a filter reset every 64 ms frame would click. */
export class Biquad {
  private b0 = 1; private b1 = 0; private b2 = 0;
  private a1 = 0; private a2 = 0;
  private x1 = 0; private x2 = 0;
  private y1 = 0; private y2 = 0;

  private constructor(b0: number, b1: number, b2: number, a0: number, a1: number, a2: number) {
    this.b0 = b0 / a0; this.b1 = b1 / a0; this.b2 = b2 / a0;
    this.a1 = a1 / a0; this.a2 = a2 / a0;
  }

  static highpass(sampleRate: number, freq: number, q = 0.707): Biquad {
    const w0 = (2 * Math.PI * freq) / sampleRate;
    const cos = Math.cos(w0);
    const alpha = Math.sin(w0) / (2 * q);
    return new Biquad((1 + cos) / 2, -(1 + cos), (1 + cos) / 2, 1 + alpha, -2 * cos, 1 - alpha);
  }

  static lowpass(sampleRate: number, freq: number, q = 0.707): Biquad {
    const w0 = (2 * Math.PI * freq) / sampleRate;
    const cos = Math.cos(w0);
    const alpha = Math.sin(w0) / (2 * q);
    return new Biquad((1 - cos) / 2, 1 - cos, (1 - cos) / 2, 1 + alpha, -2 * cos, 1 - alpha);
  }

  reset(): void { this.x1 = this.x2 = this.y1 = this.y2 = 0; }

  /** Filter `input` into `out` (may be the same array). Returns `out`. */
  process(input: Float32Array, out: Float32Array): Float32Array {
    const { b0, b1, b2, a1, a2 } = this;
    let x1 = this.x1, x2 = this.x2, y1 = this.y1, y2 = this.y2;
    for (let i = 0; i < input.length; i++) {
      const x0 = input[i];
      const y0 = b0 * x0 + b1 * x1 + b2 * x2 - a1 * y1 - a2 * y2;
      x2 = x1; x1 = x0;
      y2 = y1; y1 = y0;
      out[i] = y0;
    }
    // Denormals crawl in when a filter runs on digital silence and turn every
    // multiply into a microcoded trap. Flush them.
    this.x1 = Math.abs(x1) < 1e-20 ? 0 : x1;
    this.x2 = Math.abs(x2) < 1e-20 ? 0 : x2;
    this.y1 = Math.abs(y1) < 1e-20 ? 0 : y1;
    this.y2 = Math.abs(y2) < 1e-20 ? 0 : y2;
    return out;
  }
}

/** The two sections that make the speech-band detector signal, in series.
 *  300–3800 Hz is the telephone band plus a little headroom: everything a
 *  voice-activity decision needs, and nothing a fan, a desk or a mains hum
 *  contributes to. */
export class SpeechBand {
  private hp: Biquad;
  private lp: Biquad;
  private scratch: Float32Array;

  constructor(sampleRate: number, frameSize: number) {
    this.hp = Biquad.highpass(sampleRate, 300, 0.707);
    this.lp = Biquad.lowpass(sampleRate, Math.min(3800, sampleRate / 2 - 200), 0.707);
    this.scratch = new Float32Array(frameSize);
  }

  reset(): void { this.hp.reset(); this.lp.reset(); }

  /** RMS of `frame` restricted to the speech band. Allocation-free after the
   *  first call — this runs ~15 times a second for as long as the mic is open. */
  rms(frame: Float32Array): number {
    if (this.scratch.length !== frame.length) this.scratch = new Float32Array(frame.length);
    const s = this.scratch;
    this.hp.process(frame, s);
    this.lp.process(s, s);
    let sum = 0;
    for (let i = 0; i < s.length; i++) sum += s[i] * s[i];
    return Math.sqrt(sum / s.length);
  }
}

// ─── FFT ──────────────────────────────────────────────────────────────────────

/** In-place iterative radix-2 complex FFT. Twiddles and the bit-reversal table
 *  are built once per size and reused, because the denoiser calls this a few
 *  hundred times per utterance. */
export class FFT {
  readonly size: number;
  private readonly cos: Float32Array;
  private readonly sin: Float32Array;
  private readonly rev: Uint32Array;

  constructor(size: number) {
    if (size < 2 || (size & (size - 1)) !== 0) throw new Error('FFT size must be a power of two');
    this.size = size;
    this.cos = new Float32Array(size / 2);
    this.sin = new Float32Array(size / 2);
    for (let i = 0; i < size / 2; i++) {
      this.cos[i] = Math.cos((-2 * Math.PI * i) / size);
      this.sin[i] = Math.sin((-2 * Math.PI * i) / size);
    }
    this.rev = new Uint32Array(size);
    const bits = Math.log2(size);
    for (let i = 0; i < size; i++) {
      let r = 0;
      for (let b = 0; b < bits; b++) if (i & (1 << b)) r |= 1 << (bits - 1 - b);
      this.rev[i] = r;
    }
  }

  /** Forward transform, in place. `inverse` runs the conjugate transform and
   *  scales by 1/N, so `inverse(forward(x)) === x`. */
  transform(re: Float32Array, im: Float32Array, inverse = false): void {
    const n = this.size;
    const rev = this.rev;
    for (let i = 0; i < n; i++) {
      const j = rev[i];
      if (j > i) {
        let t = re[i]; re[i] = re[j]; re[j] = t;
        t = im[i]; im[i] = im[j]; im[j] = t;
      }
    }
    const sign = inverse ? -1 : 1;
    for (let len = 2; len <= n; len <<= 1) {
      const step = n / len;
      const half = len >> 1;
      for (let i = 0; i < n; i += len) {
        for (let k = 0, t = 0; k < half; k++, t += step) {
          const wr = this.cos[t];
          const wi = sign * this.sin[t];
          const a = i + k;
          const b = a + half;
          const xr = re[b] * wr - im[b] * wi;
          const xi = re[b] * wi + im[b] * wr;
          re[b] = re[a] - xr; im[b] = im[a] - xi;
          re[a] += xr;        im[a] += xi;
        }
      }
    }
    if (inverse) {
      for (let i = 0; i < n; i++) { re[i] /= n; im[i] /= n; }
    }
  }
}

// ─── Spectral denoise ─────────────────────────────────────────────────────────

export interface DenoiseOptions {
  /** How much of the estimated noise to subtract. 1 = exactly the estimate.
   *  Above ~2 the residual starts sounding like wind chimes ("musical noise")
   *  and the model starts writing words nobody said. */
  overSubtraction: number;
  /** The quietest a bin is allowed to get, as a fraction of its noise estimate.
   *  A hard zero is what makes musical noise audible; leaving a little of the
   *  original noise in its place is what hides it. */
  spectralFloor: number;
}

export const DENOISE_LIGHT: DenoiseOptions = { overSubtraction: 1.5, spectralFloor: 0.20 };
export const DENOISE_STRONG: DenoiseOptions = { overSubtraction: 2.5, spectralFloor: 0.08 };

const FFT_SIZE = 512;   // 32 ms at 16 kHz — long enough to resolve pitch, short
const HOP = 256;        // enough that a plosive is not smeared across the frame
/** What fraction of the utterance's frames — the quietest ones — the noise
 *  spectrum is averaged from.
 *
 *  The obvious alternative, a low percentile of each bin taken independently,
 *  is what this started as and it under-subtracted badly: the magnitude of a
 *  noise bin is Rayleigh-distributed, so its 15th percentile sits at about
 *  0.4 of the noise RMS and the subtraction removed a sixth of the power it was
 *  aiming at. Choosing whole QUIET FRAMES and averaging their POWER measures
 *  the quantity that actually gets subtracted, with no distributional fudge
 *  factor — and it is more robust besides, because a gap between two words is a
 *  quiet frame in every bin at once. */
const NOISE_FRAME_FRACTION = 0.2;
/** Gain smoothing across time. It stops the gain flickering frame to frame,
 *  which is what musical noise actually is — but it must not be symmetric.
 *
 *  A /t/, /k/ or /č/ burst lasts 5–20 ms and the hop is 16 ms, so a smoother
 *  that takes three frames to open is still climbing out of the previous
 *  attenuated value when the burst has already gone: the denoiser would
 *  suppress precisely the transients that carry the most phonetic information,
 *  which is a terrible trade in an app whose entire purpose is recognition.
 *  So gain rises almost instantly (let the speech through the moment it is
 *  there) and falls slowly (no flicker on the way back down). */
const SMOOTH_UP = 0.1;
const SMOOTH_DOWN = 0.7;

let sharedFft: FFT | null = null;
let sharedWindow: Float32Array | null = null;

function hann(n: number): Float32Array {
  const w = new Float32Array(n);
  for (let i = 0; i < n; i++) w[i] = 0.5 * (1 - Math.cos((2 * Math.PI * i) / n));
  return w;
}

/**
 * Spectral-subtraction denoise of one complete utterance.
 *
 * Runs offline, on the whole segment at once, which is the luxury that makes it
 * safe: the noise spectrum is estimated from the same audio it is subtracted
 * from, so it adapts to this room, this microphone and this moment, with no
 * training and no assumptions.
 *
 * Returns a new Float32Array; `samples` is not modified.
 */
export function denoiseSegment(samples: Float32Array, opts: DenoiseOptions): Float32Array {
  const n = samples.length;
  // Shorter than two frames there is nothing to estimate from — and nothing
  // worth denoising either.
  if (n < FFT_SIZE * 2) return samples;

  if (!sharedFft || sharedFft.size !== FFT_SIZE) sharedFft = new FFT(FFT_SIZE);
  if (!sharedWindow || sharedWindow.length !== FFT_SIZE) sharedWindow = hann(FFT_SIZE);
  const fft = sharedFft;
  const win = sharedWindow;

  const bins = FFT_SIZE / 2 + 1;
  const frameCount = Math.floor((n - FFT_SIZE) / HOP) + 1;
  if (frameCount < 4) return samples;

  // ── analysis ──────────────────────────────────────────────────────────────
  // Magnitudes and phases of every frame, kept because the noise estimate needs
  // to see the whole utterance before any frame can be resynthesised.
  const mag = new Float32Array(frameCount * bins);
  const phRe = new Float32Array(frameCount * bins);
  const phIm = new Float32Array(frameCount * bins);
  const re = new Float32Array(FFT_SIZE);
  const im = new Float32Array(FFT_SIZE);

  for (let f = 0; f < frameCount; f++) {
    const off = f * HOP;
    for (let i = 0; i < FFT_SIZE; i++) { re[i] = samples[off + i] * win[i]; im[i] = 0; }
    fft.transform(re, im, false);
    const base = f * bins;
    for (let k = 0; k < bins; k++) {
      const r = re[k], j = im[k];
      const m = Math.sqrt(r * r + j * j);
      mag[base + k] = m;
      phRe[base + k] = r;
      phIm[base + k] = j;
    }
  }

  // ── noise spectrum: the average power of the quietest frames ──────────────
  // Rank the frames by total energy and keep the quiet end. In a VAD-delimited
  // utterance those are the pre-roll, the trailing hang and the gaps between
  // words — the room, recorded in the same breath as the speech.
  const energy = new Float32Array(frameCount);
  for (let f = 0; f < frameCount; f++) {
    const base = f * bins;
    let e = 0;
    for (let k = 0; k < bins; k++) e += mag[base + k] * mag[base + k];
    energy[f] = e;
  }
  const order = Array.from({ length: frameCount }, (_, f) => f)
    .sort((a, b) => energy[a] - energy[b]);
  const quietCount = Math.max(3, Math.round(frameCount * NOISE_FRAME_FRACTION));
  const noise = new Float32Array(bins);
  for (let q = 0; q < quietCount && q < order.length; q++) {
    const base = order[q] * bins;
    for (let k = 0; k < bins; k++) noise[k] += mag[base + k] * mag[base + k];
  }
  const used = Math.min(quietCount, order.length);
  for (let k = 0; k < bins; k++) noise[k] = Math.sqrt(noise[k] / used);

  // ── gains ─────────────────────────────────────────────────────────────────
  const alpha = opts.overSubtraction;
  const floor = opts.spectralFloor;
  const out = new Float32Array(n);
  const norm = new Float32Array(n);   // Σ window², so the overlap-add is exact
  const prevGain = new Float32Array(bins);
  const gain = new Float32Array(bins);
  const smoothed = new Float32Array(bins);
  let seeded = false;

  for (let f = 0; f < frameCount; f++) {
    const base = f * bins;
    for (let k = 0; k < bins; k++) {
      const m = mag[base + k];
      const nk = noise[k];
      if (m <= 1e-9) { gain[k] = floor; continue; }
      // Power-domain subtraction, floored so a bin is attenuated, never erased.
      const power = m * m;
      const cleaned = power - alpha * nk * nk;
      const minPower = (floor * nk) * (floor * nk);
      gain[k] = Math.sqrt(Math.max(cleaned, minPower)) / m;
      if (gain[k] > 1) gain[k] = 1;
    }
    // Smooth across frequency (3-bin), then across time.
    for (let k = 0; k < bins; k++) {
      const a = gain[k > 0 ? k - 1 : 0];
      const b = gain[k];
      const c = gain[k < bins - 1 ? k + 1 : bins - 1];
      smoothed[k] = (a + b + c) / 3;
    }
    // Seed from the first frame's own gains rather than from 1, or the opening
    // frames of every utterance come through un-denoised while the smoother
    // finds its level — and those frames are the pre-roll, which is pure room.
    if (!seeded) { prevGain.set(smoothed); seeded = true; }
    for (let k = 0; k < bins; k++) {
      const a = smoothed[k] > prevGain[k] ? SMOOTH_UP : SMOOTH_DOWN;
      const g = a * prevGain[k] + (1 - a) * smoothed[k];
      prevGain[k] = g;
      const r = phRe[base + k] * g;
      const j = phIm[base + k] * g;
      re[k] = r; im[k] = j;
      // Mirror into the negative frequencies so the inverse transform is real.
      if (k > 0 && k < bins - 1) { re[FFT_SIZE - k] = r; im[FFT_SIZE - k] = -j; }
    }
    fft.transform(re, im, true);
    const off = f * HOP;
    for (let i = 0; i < FFT_SIZE; i++) {
      const w = win[i];
      out[off + i] += re[i] * w;
      norm[off + i] += w * w;
    }
  }

  // The tail past the last full frame was never analysed; carry it through as
  // it was rather than fading it to nothing.
  const covered = (frameCount - 1) * HOP + FFT_SIZE;
  for (let i = 0; i < n; i++) {
    if (i >= covered) { out[i] = samples[i]; continue; }
    out[i] = norm[i] > 1e-6 ? out[i] / norm[i] : samples[i];
  }
  return out;
}

