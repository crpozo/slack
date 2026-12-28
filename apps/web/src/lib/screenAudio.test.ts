import { afterEach, describe, expect, it, vi } from "vitest";
import { mixScreenAudio, SCREEN_CAPTURE } from "./screenAudio";

class FakeTrack {
  stopped = false;
  constructor(readonly label: string) {}
  stop() {
    this.stopped = true;
  }
}
class FakeStream {
  constructor(readonly tracks: FakeTrack[]) {}
  getAudioTracks() {
    return this.tracks;
  }
}
class FakeSource {
  connected = false;
  constructor(readonly track: FakeTrack) {}
  connect() {
    this.connected = true;
  }
  disconnect() {
    this.connected = false;
  }
}
class FakeContext {
  static last: FakeContext | null = null;
  state = "running";
  closed = false;
  sources: FakeSource[] = [];
  out = new FakeTrack("mix");
  constructor() {
    FakeContext.last = this;
  }
  createMediaStreamDestination() {
    return { stream: new FakeStream([this.out]) };
  }
  createMediaStreamSource(stream: FakeStream) {
    const source = new FakeSource(stream.tracks[0]!);
    this.sources.push(source);
    return source;
  }
  async resume() {}
  async close() {
    this.closed = true;
  }
}

const asTrack = (t: FakeTrack) => t as unknown as MediaStreamTrack;
const live = () => FakeContext.last!.sources.filter((s) => s.connected).map((s) => s.track.label);

afterEach(() => {
  vi.unstubAllGlobals();
  FakeContext.last = null;
});

describe("the sound of a shared screen", () => {
  it("asks the picker for the sound too, and for no more than 15 pictures a second", () => {
    expect(SCREEN_CAPTURE.video).toEqual({ frameRate: { max: 15 } });
    expect(SCREEN_CAPTURE.audio).toBeTruthy();
  });

  it("mixes the shared sound with the microphone into one track", () => {
    vi.stubGlobal("AudioContext", FakeContext);
    vi.stubGlobal("MediaStream", FakeStream);
    const mix = mixScreenAudio(asTrack(new FakeTrack("mic")), asTrack(new FakeTrack("shared")))!;
    expect(mix.track).toBe(FakeContext.last!.out);
    expect(live().sort()).toEqual(["mic", "shared"]);
  });

  it("follows the microphone to another device, and works without one", () => {
    vi.stubGlobal("AudioContext", FakeContext);
    vi.stubGlobal("MediaStream", FakeStream);
    const mix = mixScreenAudio(null, asTrack(new FakeTrack("shared")))!;
    expect(live()).toEqual(["shared"]);
    mix.setMic(asTrack(new FakeTrack("mic-1")));
    mix.setMic(asTrack(new FakeTrack("mic-2")));
    expect(live().sort()).toEqual(["mic-2", "shared"]);
  });

  it("closing stops the shared sound and the mix, never the microphone", () => {
    vi.stubGlobal("AudioContext", FakeContext);
    vi.stubGlobal("MediaStream", FakeStream);
    const mic = new FakeTrack("mic");
    const shared = new FakeTrack("shared");
    mixScreenAudio(asTrack(mic), asTrack(shared))!.close();
    expect(shared.stopped).toBe(true);
    expect(FakeContext.last!.out.stopped).toBe(true);
    expect(FakeContext.last!.closed).toBe(true);
    expect(mic.stopped).toBe(false);
  });

  it("without Web Audio there is no mix (the screen goes without its sound)", () => {
    vi.stubGlobal("AudioContext", undefined);
    expect(mixScreenAudio(null, asTrack(new FakeTrack("shared")))).toBeNull();
  });
});
