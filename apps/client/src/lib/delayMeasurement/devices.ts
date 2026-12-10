type DeviceEntry = Pick<MediaDeviceInfo, "deviceId" | "groupId" | "kind" | "label">;

const ALIASES = ["", "default", "communications"];
const DEFAULT_LABEL_PREFIX = "Default - ";

/**
 * The physical microphone behind a getUserMedia track. Chrome reports "default" for the default
 * input, so the id is resolved to the real entry of the same group, else to the only physical input.
 * Null when it is ambiguous.
 */
export function resolveMicDeviceId(devices: DeviceEntry[], settingsDeviceId: string): string | null {
  if (!ALIASES.includes(settingsDeviceId)) return settingsDeviceId;
  const inputs = devices.filter((d) => d.kind === "audioinput");
  const matched = matchDefaultAlias(inputs);
  if (matched !== null) return matched;
  // Chrome on Linux gives the default alias its own group and a localized label: only one physical input is certain
  const physical = inputs.filter((d) => !ALIASES.includes(d.deviceId));
  return physical.length === 1 ? physical[0]!.deviceId : null;
}

function matchDefaultAlias(inputs: DeviceEntry[]): string | null {
  const standard = inputs.find((d) => d.deviceId === "default");
  if (!standard || standard.groupId === "") return null;
  const sameGroup = inputs.filter((d) => !ALIASES.includes(d.deviceId) && d.groupId === standard.groupId);
  if (sameGroup.length === 1) return sameGroup[0]!.deviceId;
  if (sameGroup.length === 0) return null;
  const label = standard.label.startsWith(DEFAULT_LABEL_PREFIX)
    ? standard.label.slice(DEFAULT_LABEL_PREFIX.length)
    : standard.label;
  const byLabel = sameGroup.filter((d) => d.label === label);
  return byLabel.length === 1 ? byLabel[0]!.deviceId : null;
}

/**
 * True when the microphone is on the same physical device as the default output
 * (for example a headset). Firefox lists no audiooutput entries: the result is then false.
 */
export function isMicOnOutputDevice(
  devices: Pick<MediaDeviceInfo, "deviceId" | "groupId" | "kind">[],
  micDeviceId: string
): boolean {
  const mic = devices.find((d) => d.kind === "audioinput" && d.deviceId === micDeviceId);
  const output = devices.find((d) => d.kind === "audiooutput" && d.deviceId === "default");
  if (!mic || !output) return false;
  return mic.groupId !== "" && mic.groupId === output.groupId;
}
