import { afterEach, describe, expect, it, vi } from "vitest";
import { hardwareVideoOn, preferHardwareCodec, setHardwareVideo } from "./videoCodec";

const VP8 = { mimeType: "video/VP8", clockRate: 90_000, payloadType: 96 };
const HDR = {
  mimeType: "video/VP9",
  clockRate: 90_000,
  payloadType: 100,
  sdpFmtpLine: "profile-id=2",
};
const VP9 = {
  mimeType: "video/VP9",
  clockRate: 90_000,
  payloadType: 98,
  sdpFmtpLine: "profile-id=0",
};

const sender = (codecs: unknown[]) => {
  const setParameters = vi.fn(async (_params: unknown) => {});
  const getParameters = () => ({ codecs, encodings: [{ active: true, maxBitrate: 500_000 }] });
  return { getParameters, setParameters } as unknown as RTCRtpSender & {
    setParameters: typeof setParameters;
  };
};
const device = (encodingInfo: () => Promise<unknown>) =>
  vi.stubGlobal("navigator", { mediaCapabilities: { encodingInfo } });
const hardware = async () => ({ supported: true, powerEfficient: true });

afterEach(() => vi.unstubAllGlobals());

describe("the codec a call's video is sent in", () => {
  it("is VP9 where the hardware encodes it and the peer accepts it, keeping the bitrate limit", async () => {
    device(hardware);
    const s = sender([VP8, HDR, VP9]);
    await preferHardwareCodec(s);
    expect(s.setParameters).toHaveBeenCalledWith({
      codecs: [VP8, HDR, VP9],
      encodings: [
        {
          active: true,
          maxBitrate: 500_000,
          codec: { mimeType: "video/VP9", clockRate: 90_000, sdpFmtpLine: "profile-id=0" },
        },
      ],
    });
  });

  it("stays as it was when VP9 would be encoded in software, or that can't be known", async () => {
    const s = sender([VP8, VP9]);
    device(async () => ({ supported: true, powerEfficient: false }));
    await preferHardwareCodec(s);
    device(() => Promise.reject(new TypeError("webrtc isn't known here")));
    await preferHardwareCodec(s);
    vi.stubGlobal("navigator", {});
    await preferHardwareCodec(s);
    expect(s.setParameters).not.toHaveBeenCalled();
  });

  it("stays as it was with a peer that doesn't accept VP9", async () => {
    device(hardware);
    const s = sender([VP8, HDR]);
    await preferHardwareCodec(s);
    expect(s.setParameters).not.toHaveBeenCalled();
  });

  it("stays VP8 on a device that turned it off in Settings, until it's turned on again", async () => {
    const saved = new Map<string, string>();
    vi.stubGlobal("localStorage", {
      getItem: (key: string) => saved.get(key) ?? null,
      setItem: (key: string, value: string) => void saved.set(key, value),
      removeItem: (key: string) => void saved.delete(key),
    });
    device(hardware);
    const s = sender([VP8, VP9]);
    expect(hardwareVideoOn()).toBe(true);
    setHardwareVideo(false);
    expect(hardwareVideoOn()).toBe(false);
    await preferHardwareCodec(s);
    expect(s.setParameters).not.toHaveBeenCalled();
    setHardwareVideo(true);
    await preferHardwareCodec(s);
    expect(s.setParameters).toHaveBeenCalledTimes(1);
  });

  it("goes on in VP8 if the browser refuses the change", async () => {
    device(hardware);
    const s = sender([VP9]);
    s.setParameters.mockRejectedValue(new DOMException("closed", "InvalidStateError"));
    await expect(preferHardwareCodec(s)).resolves.toBeUndefined();
  });
});
