import { describe, expect, it } from "bun:test";
import { resolveMicDeviceId } from "../devices";

type Entry = { deviceId: string; groupId: string; kind: MediaDeviceKind; label: string };
const input = (deviceId: string, groupId: string, label = deviceId): Entry => ({
  deviceId,
  groupId,
  kind: "audioinput",
  label,
});

describe("resolveMicDeviceId", () => {
  it("returns the only physical input when the default alias has its own group and a localized label (Linux Chrome)", () => {
    const devices = [
      input("default", "e13b0ba3ac25", "Výchozí"),
      input("6b50c9e6646c", "ccc2d0c8e4b3", "Ryzen HD Audio Controller Analogové stereo"),
    ];
    expect(resolveMicDeviceId(devices, "default")).toBe("6b50c9e6646c");
  });

  it("stays null with two physical inputs and no match for the default alias", () => {
    const devices = [
      input("default", "e13b0ba3ac25", "Výchozí"),
      input("a", "g-a", "Mic A"),
      input("b", "g-b", "Mic B"),
    ];
    expect(resolveMicDeviceId(devices, "default")).toBeNull();
  });

  it("passes a real device id through", () => {
    expect(resolveMicDeviceId([input("default", "g1"), input("abc", "g1")], "abc")).toBe("abc");
  });

  it("resolves default to the one other input of the same group", () => {
    const devices = [
      input("default", "g1", "Default - Mic A"),
      input("communications", "g1"),
      input("a", "g1"),
      input("b", "g2"),
    ];
    expect(resolveMicDeviceId(devices, "default")).toBe("a");
    expect(resolveMicDeviceId(devices, "")).toBe("a");
    expect(resolveMicDeviceId(devices, "communications")).toBe("a");
  });

  it("uses the label without the Default prefix among several of the group", () => {
    const devices = [input("default", "g1", "Default - Mic B"), input("a", "g1", "Mic A"), input("b", "g1", "Mic B")];
    expect(resolveMicDeviceId(devices, "default")).toBe("b");
  });

  it("returns null when several match and no label does", () => {
    const devices = [input("default", "g1", "Default - Mic C"), input("a", "g1", "Mic A"), input("b", "g1", "Mic B")];
    expect(resolveMicDeviceId(devices, "default")).toBeNull();
  });

  it("returns null when no other input has the group", () => {
    expect(resolveMicDeviceId([input("default", "g1"), input("a", "g2"), input("b", "g3")], "default")).toBeNull();
  });

  it("returns null for an empty group id or a missing default entry", () => {
    expect(resolveMicDeviceId([input("default", ""), input("a", ""), input("b", "")], "default")).toBeNull();
    expect(resolveMicDeviceId([input("a", "g1"), input("b", "g2")], "default")).toBeNull();
  });

  it("ignores output devices", () => {
    const devices: Entry[] = [
      input("default", "g1"),
      { deviceId: "o", groupId: "g1", kind: "audiooutput", label: "o" },
    ];
    expect(resolveMicDeviceId(devices, "default")).toBeNull();
  });
});
