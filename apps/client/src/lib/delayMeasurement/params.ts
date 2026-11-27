export const SWEEP_COUNT = 8;
export const SWEEP_MS = 50;
export const FADE_MS = 5;
export const GAP_MIN_MS = 350;
export const GAP_MAX_MS = 550;
export const LEAD_MS = 300;
export const TAIL_MS = 100;
export const MIN_DELAY_MS = 0;
export const MAX_DELAY_MS = 1000;
export const SEARCH_HALF_MS = 5;
export const NOISE_HALF_MS = 20;
export const PEAK_TO_NOISE_MIN = 8;
export const MIN_FOUND = 6;
export const MAX_SPREAD_MS = 3;

export interface SweepBand {
  name: "near-ultrasonic" | "audible";
  startHz: number;
  endHz: number;
  /** Peak amplitude, full scale is 1.0. */
  level: number;
}

export const NEAR_ULTRASONIC: SweepBand = { name: "near-ultrasonic", startHz: 17000, endHz: 20000, level: 0.3 };
export const AUDIBLE: SweepBand = { name: "audible", startHz: 1000, endHz: 8000, level: 0.1 };

export const ROUNDS: readonly SweepBand[] = [NEAR_ULTRASONIC, AUDIBLE];
