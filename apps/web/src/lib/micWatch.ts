// ---------------------------------------------------------------------------
// A microphone that is on and sends nothing. The browser hands over a track
// for a device that captures no sound at all (muted by a switch on the
// headset or by the system, a virtual device, the wrong input saved as the
// preferred one) and the call shows the microphone as on while the others
// hear silence. This watches the track being sent and says when that happens,
// so the call can tell the person.
//
// Only true silence counts: a working microphone in a quiet room still picks
// up noise, a dead one gives zeros. Someone who is just listening is never
// flagged.
// ---------------------------------------------------------------------------

/** How long the microphone must give nothing before it is called silent. */
export const SILENT_AFTER_MS = 8_000;
/** How often its level is read. */
export const SAMPLE_EVERY_MS = 500;
/** Below this peak (full scale is 1) a sample is no sound at all: under one 16-bit step. */
const NOTHING = 2e-5;

export interface MicWatch {
  /** The microphone changed (another device), or there is none. */
  setTrack(track: MediaStreamTrack | null): void;
  close(): void;
}

/**
 * Watches `track` and calls `onChange` when it turns silent (on, yet giving
 * nothing for `SILENT_AFTER_MS`, or muted by the system) and when sound comes
 * back. `null` where it can't be watched (no Web Audio).
 */
export function watchMic(
  track: MediaStreamTrack | null,
  onChange: (silent: boolean) => void,
): MicWatch | null {
  if (typeof AudioContext === "undefined") return null;
  let context: AudioContext;
  let analyser: AnalyserNode;
  let samples: Float32Array<ArrayBuffer>;
  try {
    context = new AudioContext();
    analyser = context.createAnalyser();
    analyser.fftSize = 2048;
    samples = new Float32Array(analyser.fftSize);
  } catch {
    return null;
  }
  let current: MediaStreamTrack | null = null;
  let source: MediaStreamAudioSourceNode | null = null;
  let quietSince: number | null = null;
  let silent = false;

  const set = (next: boolean) => {
    if (silent === next) return;
    silent = next;
    onChange(next);
  };
  const connect = (next: MediaStreamTrack | null) => {
    source?.disconnect();
    source = null;
    current = next;
    quietSince = null;
    set(false);
    if (!next) return;
    try {
      source = context.createMediaStreamSource(new MediaStream([next]));
      source.connect(analyser);
    } catch {
      source = null; // can't be read: never flagged
    }
  };
  const sample = () => {
    const track = current;
    // Muted by the person, or nothing to read (a suspended context reads zeros): not known.
    if (!track || !source || !track.enabled || context.state !== "running") {
      if (context.state === "suspended") void context.resume().catch(() => {});
      quietSince = null;
      set(false);
      return;
    }
    let peak = 0;
    if (!track.muted) {
      analyser.getFloatTimeDomainData(samples);
      for (const value of samples) peak = Math.max(peak, Math.abs(value));
    }
    if (peak >= NOTHING) {
      quietSince = null;
      set(false);
      return;
    }
    quietSince ??= Date.now();
    if (Date.now() - quietSince >= SILENT_AFTER_MS) set(true);
  };

  connect(track);
  const timer = setInterval(sample, SAMPLE_EVERY_MS);
  return {
    setTrack: connect,
    close() {
      clearInterval(timer);
      source?.disconnect();
      void context.close().catch(() => {});
    },
  };
}

/** What the person is told when their microphone turns out silent. */
export function silentMicText(track: MediaStreamTrack | null): string {
  const device = track?.label ? ` (${track.label})` : "";
  return `Your microphone${device} isn't picking up any sound, so the others can't hear you. Check that it isn't muted, or choose another one.`;
}
