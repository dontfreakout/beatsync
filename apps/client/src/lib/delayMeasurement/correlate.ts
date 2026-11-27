/** In-place iterative radix-2 complex FFT. `re` and `im` must have a power-of-two length. */
function fft(re: Float64Array, im: Float64Array, inverse: boolean): void {
  const n = re.length;
  for (let i = 1, j = 0; i < n; i++) {
    let bit = n >> 1;
    for (; j & bit; bit >>= 1) j ^= bit;
    j ^= bit;
    if (i < j) {
      const tr = re[i]!;
      re[i] = re[j]!;
      re[j] = tr;
      const ti = im[i]!;
      im[i] = im[j]!;
      im[j] = ti;
    }
  }

  const sign = inverse ? 1 : -1;
  const cos = new Float64Array(n / 2);
  const sin = new Float64Array(n / 2);
  for (let i = 0; i < n / 2; i++) {
    const angle = (2 * Math.PI * i) / n;
    cos[i] = Math.cos(angle);
    sin[i] = sign * Math.sin(angle);
  }

  for (let size = 2; size <= n; size <<= 1) {
    const half = size >> 1;
    const step = n / size;
    for (let start = 0; start < n; start += size) {
      for (let k = 0; k < half; k++) {
        const wr = cos[k * step]!;
        const wi = sin[k * step]!;
        const a = start + k;
        const b = a + half;
        const xr = re[b]! * wr - im[b]! * wi;
        const xi = re[b]! * wi + im[b]! * wr;
        re[b] = re[a]! - xr;
        im[b] = im[a]! - xi;
        re[a] = re[a]! + xr;
        im[a] = im[a]! + xi;
      }
    }
  }

  if (inverse) {
    for (let i = 0; i < n; i++) {
      re[i] = re[i]! / n;
      im[i] = im[i]! / n;
    }
  }
}

/**
 * out[k] = sum over n of signal[lagStart + k + n] * kernel[n], for k in [0, lagCount).
 * The signal reads as 0 outside its bounds, so `lagStart` may be negative.
 */
export function correlate(
  signal: Float32Array,
  kernel: Float32Array,
  lagStart: number,
  lagCount: number
): Float64Array {
  const out = new Float64Array(lagCount);
  if (lagCount <= 0 || kernel.length === 0) return out;

  let size = 1;
  while (size < lagCount + kernel.length) size <<= 1;

  // The signal segment that the lags touch: lagStart .. lagStart + lagCount + kernel.length - 2.
  const segRe = new Float64Array(size);
  const segIm = new Float64Array(size);
  const segLength = lagCount + kernel.length - 1;
  const from = Math.max(0, lagStart);
  const to = Math.min(signal.length, lagStart + segLength);
  for (let i = from; i < to; i++) segRe[i - lagStart] = signal[i]!;

  const kerRe = new Float64Array(size);
  const kerIm = new Float64Array(size);
  for (let i = 0; i < kernel.length; i++) kerRe[i] = kernel[i]!;

  fft(segRe, segIm, false);
  fft(kerRe, kerIm, false);

  // Multiply the segment spectrum by the conjugate of the kernel spectrum.
  for (let i = 0; i < size; i++) {
    const ar = segRe[i]!;
    const ai = segIm[i]!;
    const br = kerRe[i]!;
    const bi = -kerIm[i]!;
    segRe[i] = ar * br - ai * bi;
    segIm[i] = ar * bi + ai * br;
  }

  fft(segRe, segIm, true);
  for (let k = 0; k < lagCount; k++) out[k] = segRe[k]!;
  return out;
}
