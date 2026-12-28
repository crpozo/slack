// ---------------------------------------------------------------------------
// Which codec a call's video is sent in. Left alone, browsers send VP8, which
// is encoded and decoded in software: most of the CPU a call takes. Where the
// graphics card encodes VP9 it does it instead, and browsers that know VP9
// already accept it in the call's one negotiation, so the switch needs no
// signaling and works with people on an older version.
//
// Only a sender whose own hardware encodes VP9 switches, and only to a peer
// that accepted it. In software VP9 costs more than VP8, so anyone else keeps
// VP8. (Not H.264: Chromium 159 on Windows with Intel Iris Xe encodes VP9 in
// hardware but H.264 in software; see perf/calls.mjs.)
// ---------------------------------------------------------------------------

/** `codec` (one encoding's own codec) is newer than TypeScript's DOM lib. */
type Encoding = RTCRtpEncodingParameters & { codec?: RTCRtpCodec };

const KEY = "slack.calls.hardwareVideo";

/** The switch in Settings: on until it's turned off on this device, which sends VP8 again. */
export function hardwareVideoOn(): boolean {
  try {
    return localStorage.getItem(KEY) !== "off";
  } catch {
    return true;
  }
}

/** Applies from the next call on. */
export function setHardwareVideo(on: boolean): void {
  try {
    if (on) localStorage.removeItem(KEY);
    else localStorage.setItem(KEY, "off");
  } catch {
    // Storage unavailable (privacy mode): it stays on.
  }
}

/** Whether this device encodes a call's VP9 in hardware. */
async function hasHardwareVp9(): Promise<boolean> {
  try {
    const info = await navigator.mediaCapabilities.encodingInfo({
      type: "webrtc",
      video: {
        contentType: "video/VP9",
        width: 1280,
        height: 720,
        bitrate: 2_500_000,
        framerate: 30,
      },
    });
    return info.supported && info.powerEfficient;
  } catch {
    return false;
  }
}

/**
 * Sends this sender's video in VP9 when that is hardware's work here and the
 * peer accepts it. Call it once the connection is negotiated; it holds for
 * every track the sender carries afterwards.
 */
export async function preferHardwareCodec(sender: RTCRtpSender | null): Promise<void> {
  if (!sender?.getParameters || !hardwareVideoOn() || !(await hasHardwareVp9())) return;
  try {
    const params = sender.getParameters();
    // What both sides negotiated. Profile 0: the 8-bit one, not HDR's.
    const vp9 = params.codecs.find(
      (c) =>
        c.mimeType.toLowerCase() === "video/vp9" && !/profile-id=[1-3]/.test(c.sdpFmtpLine ?? ""),
    );
    if (!vp9) return;
    const { mimeType, clockRate, sdpFmtpLine } = vp9;
    const codec: RTCRtpCodec = { mimeType, clockRate, ...(sdpFmtpLine && { sdpFmtpLine }) };
    params.encodings = params.encodings.map((e): Encoding => ({ ...e, codec }));
    await sender.setParameters(params);
  } catch {
    // The connection closed meanwhile, or the browser refused: VP8 goes on.
  }
}
