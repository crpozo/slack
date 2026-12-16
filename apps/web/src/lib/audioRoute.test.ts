import { afterEach, describe, expect, it, vi } from "vitest";
import {
  endPhoneRoute,
  phoneRoutes,
  setSpeaker,
  startPhoneRoute,
  useAudioRoute,
} from "./audioRoute";

const input = (deviceId: string, label: string) => ({
  kind: "audioinput" as const,
  deviceId,
  label,
});
const output = (deviceId: string, label: string) => ({
  kind: "audiooutput" as const,
  deviceId,
  label,
});

const ANDROID = [
  input("default", "Default"),
  input("spk", "Speakerphone"),
  input("ear", "Headset earpiece"),
];

function onPhone(
  devices: unknown[],
  userAgent = "Mozilla/5.0 (Linux; Android 15) Chrome/140 Mobile",
) {
  vi.stubGlobal("navigator", {
    userAgent,
    mediaDevices: {
      enumerateDevices: () => Promise.resolve(devices),
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
    },
  });
}

const settled = () => new Promise((r) => setTimeout(r, 0));

afterEach(() => {
  endPhoneRoute();
  vi.unstubAllGlobals();
});

describe("phoneRoutes", () => {
  it("finds Android Chrome's earpiece and speakerphone microphones", () => {
    expect(phoneRoutes(ANDROID)).toEqual({
      earpiece: { inputId: "ear", sinkId: null },
      speaker: { inputId: "spk", sinkId: null },
      headset: false,
    });
  });

  it("finds outputs and notices headphones", () => {
    const routes = phoneRoutes([
      output("o-ear", "Headset earpiece"),
      output("o-spk", "Speakerphone"),
      input("bt", "Bluetooth headset"),
    ]);
    expect(routes.earpiece).toEqual({ inputId: null, sinkId: "o-ear" });
    expect(routes.speaker).toEqual({ inputId: null, sinkId: "o-spk" });
    expect(routes.headset).toBe(true);
  });

  it("finds nothing on a computer", () => {
    expect(phoneRoutes([input("a", "MacBook Pro Microphone")])).toEqual({
      earpiece: null,
      speaker: null,
      headset: false,
    });
  });
});

describe("a call on a phone", () => {
  it("starts a voice call on the earpiece and offers the loudspeaker", async () => {
    onPhone(ANDROID);
    const mic = vi.fn(() => Promise.resolve());
    startPhoneRoute("audio", mic);
    await settled();
    expect(mic).toHaveBeenCalledWith("ear");
    expect(useAudioRoute.getState()).toMatchObject({ available: true, speaker: false });

    setSpeaker(true);
    await settled();
    expect(mic).toHaveBeenLastCalledWith("spk");
    expect(useAudioRoute.getState().speaker).toBe(true);
  });

  it("starts a video call on the loudspeaker", async () => {
    onPhone(ANDROID);
    const mic = vi.fn(() => Promise.resolve());
    startPhoneRoute("video", mic);
    await settled();
    expect(mic).toHaveBeenCalledWith("spk");
    expect(useAudioRoute.getState()).toMatchObject({ available: true, speaker: true });
  });

  it("moves the audio element where the browser has an output per route", async () => {
    onPhone([output("o-ear", "Headset earpiece"), output("o-spk", "Speakerphone")]);
    const mic = vi.fn(() => Promise.resolve());
    startPhoneRoute("audio", mic);
    await settled();
    expect(mic).not.toHaveBeenCalled();
    expect(useAudioRoute.getState()).toMatchObject({ available: true, sinkId: "o-ear" });
  });

  it("leaves the route to the system with headphones in", async () => {
    onPhone([...ANDROID, input("bt", "Bluetooth headset")]);
    const mic = vi.fn(() => Promise.resolve());
    startPhoneRoute("audio", mic);
    await settled();
    expect(mic).not.toHaveBeenCalled();
    expect(useAudioRoute.getState().available).toBe(false);
  });

  it("offers nothing where the browser names no earpiece", async () => {
    onPhone([input("m", "iPhone Microphone")], "Mozilla/5.0 (iPhone; CPU iPhone OS 19_0)");
    const mic = vi.fn(() => Promise.resolve());
    startPhoneRoute("audio", mic);
    await settled();
    expect(mic).not.toHaveBeenCalled();
    expect(useAudioRoute.getState().available).toBe(false);
  });

  it("does nothing on a computer, and forgets the call when it ends", async () => {
    onPhone(ANDROID, "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) Chrome/140");
    const mic = vi.fn(() => Promise.resolve());
    startPhoneRoute("audio", mic);
    await settled();
    expect(mic).not.toHaveBeenCalled();

    onPhone(ANDROID);
    startPhoneRoute("audio", mic);
    await settled();
    endPhoneRoute();
    expect(useAudioRoute.getState()).toEqual({ available: false, speaker: false, sinkId: null });
    setSpeaker(true);
    await settled();
    expect(mic).toHaveBeenCalledTimes(1);
  });
});
