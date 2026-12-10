const key = (deviceId: string) => `beatsync-mic-delay:${deviceId}`;

export function loadMicDelayMs(deviceId: string): number | null {
  try {
    const raw = localStorage.getItem(key(deviceId));
    if (raw === null || raw.trim() === "") return null;
    const value = Number(raw);
    return Number.isFinite(value) ? value : null;
  } catch {
    return null;
  }
}

export function saveMicDelayMs(deviceId: string, ms: number): void {
  try {
    localStorage.setItem(key(deviceId), String(ms));
  } catch {
    // Storage can be blocked or full. The calibration is then not kept.
  }
}
