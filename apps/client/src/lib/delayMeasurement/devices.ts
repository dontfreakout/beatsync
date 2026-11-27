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
