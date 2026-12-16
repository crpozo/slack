import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { SAMPLE_EVERY_MS, SILENT_AFTER_MS, silentMicText, watchMic } from "./micWatch";

class FakeTrack {
  enabled = true;
  muted = false;
  /** The peak of what it captures right now. */
  level = 0.2;
  constructor(readonly label = "Headset") {}
}
class FakeStream {
  constructor(readonly tracks: FakeTrack[]) {}
}
class FakeContext {
  static last: FakeContext | null = null;
  state = "running";
  closed = false;
  heard: FakeTrack | null = null;
  constructor() {
    FakeContext.last = this;
  }
  createAnalyser() {
    return {
      fftSize: 0,
      getFloatTimeDomainData: (out: Float32Array) => out.fill(this.heard?.level ?? 0),
    };
  }
  createMediaStreamSource(stream: FakeStream) {
    const track = stream.tracks[0]!;
    return {
      connect: () => (this.heard = track),
      disconnect: () => (this.heard = null),
    };
  }
  async resume() {}
  async close() {
    this.closed = true;
  }
}

const asTrack = (t: FakeTrack) => t as unknown as MediaStreamTrack;
const pass = (ms: number) => vi.advanceTimersByTimeAsync(ms);

beforeEach(() => {
  vi.useFakeTimers();
  vi.stubGlobal("AudioContext", FakeContext);
  vi.stubGlobal("MediaStream", FakeStream);
});
afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("a microphone that is on and sends nothing", () => {
  it("is called silent after giving nothing for a while, and heard again with the first sound", async () => {
    const mic = new FakeTrack();
    const onChange = vi.fn();
    watchMic(asTrack(mic), onChange);
    await pass(SILENT_AFTER_MS * 2);
    expect(onChange).not.toHaveBeenCalled(); // it works

    mic.level = 0;
    await pass(SILENT_AFTER_MS - SAMPLE_EVERY_MS);
    expect(onChange).not.toHaveBeenCalled(); // not long enough yet
    await pass(SAMPLE_EVERY_MS * 2);
    expect(onChange.mock.calls).toEqual([[true]]);

    mic.level = 0.01;
    await pass(SAMPLE_EVERY_MS);
    expect(onChange.mock.calls).toEqual([[true], [false]]);
  });

  it("a quiet room isn't silence: any noise at all counts as sound", async () => {
    const mic = new FakeTrack();
    mic.level = 0.0002;
    const onChange = vi.fn();
    watchMic(asTrack(mic), onChange);
    await pass(SILENT_AFTER_MS * 3);
    expect(onChange).not.toHaveBeenCalled();
  });

  it("muted by the system counts as silent; muted by the person never does", async () => {
    const mic = new FakeTrack();
    const onChange = vi.fn();
    watchMic(asTrack(mic), onChange);
    mic.muted = true; // the browser's word for a device that gives nothing
    await pass(SILENT_AFTER_MS + SAMPLE_EVERY_MS);
    expect(onChange.mock.calls).toEqual([[true]]);

    mic.enabled = false; // their own mute button
    await pass(SAMPLE_EVERY_MS);
    expect(onChange.mock.calls).toEqual([[true], [false]]);
    await pass(SILENT_AFTER_MS * 2);
    expect(onChange).toHaveBeenCalledTimes(2);
  });

  it("a suspended audio context reads zeros: nothing is said", async () => {
    const mic = new FakeTrack();
    const onChange = vi.fn();
    watchMic(asTrack(mic), onChange);
    FakeContext.last!.state = "suspended";
    mic.level = 0;
    await pass(SILENT_AFTER_MS * 2);
    expect(onChange).not.toHaveBeenCalled();
  });

  it("follows the microphone to another device, starting over", async () => {
    const dead = new FakeTrack("Dead");
    dead.level = 0;
    const onChange = vi.fn();
    const watch = watchMic(asTrack(dead), onChange)!;
    await pass(SILENT_AFTER_MS + SAMPLE_EVERY_MS);
    watch.setTrack(asTrack(new FakeTrack("Good")));
    expect(onChange.mock.calls).toEqual([[true], [false]]);
    await pass(SILENT_AFTER_MS * 2);
    expect(onChange).toHaveBeenCalledTimes(2);
  });

  it("stops watching when closed, and can't watch without Web Audio", async () => {
    const mic = new FakeTrack();
    mic.level = 0;
    const onChange = vi.fn();
    watchMic(asTrack(mic), onChange)!.close();
    await pass(SILENT_AFTER_MS * 2);
    expect(onChange).not.toHaveBeenCalled();
    expect(FakeContext.last!.closed).toBe(true);

    vi.stubGlobal("AudioContext", undefined);
    expect(watchMic(asTrack(mic), onChange)).toBeNull();
  });

  it("names the device in what the person is told", () => {
    expect(silentMicText(asTrack(new FakeTrack("USB Mic")))).toMatch(
      /\(USB Mic\) isn't picking up/,
    );
    expect(silentMicText(null)).toMatch(/^Your microphone isn't picking up/);
  });
});
