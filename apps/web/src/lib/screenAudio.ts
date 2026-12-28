// ---------------------------------------------------------------------------
// The sound of a shared screen. A call's connection carries one audio track
// (the microphone) and never renegotiates, so the shared sound isn't a track
// of its own: while sharing, what goes out in the microphone's place is a mix
// of both. Muting still silences the microphone only (a disabled track mixes
// in as silence), and peers on an older version hear it without any change.
// ---------------------------------------------------------------------------

/**
 * The picture of a shared screen: at most 15 pictures a second, half the usual
 * 30. Text and slides look the same; a video played in it is less smooth.
 */
export const SCREEN_VIDEO: MediaTrackConstraints = { frameRate: { max: 15 } };

/**
 * What to ask the browser's screen picker for: the picture and, where the
 * browser offers it, the tab's or the system's sound (the person ticks it in
 * the picker). `restrictOwnAudio` keeps this page's own sound (the others'
 * voices) out of a whole-screen capture where it's supported, so they don't
 * hear themselves back; browsers that don't know it ignore it.
 */
export const SCREEN_CAPTURE: DisplayMediaStreamOptions = {
  video: SCREEN_VIDEO,
  audio: { restrictOwnAudio: true } as MediaTrackConstraints,
};

export interface ScreenAudio {
  /** What to send in the microphone's place: the microphone and the shared sound. */
  readonly track: MediaStreamTrack;
  /** The microphone changed (another device). */
  setMic(mic: MediaStreamTrack | null): void;
  /** Stops the shared sound and the mix. The microphone is left alone. */
  close(): void;
}

/**
 * Mixes the shared screen's sound with the microphone. `null` where it can't
 * be done (no Web Audio): the screen is then shared without its sound.
 */
export function mixScreenAudio(
  mic: MediaStreamTrack | null,
  shared: MediaStreamTrack,
): ScreenAudio | null {
  if (typeof AudioContext === "undefined") return null;
  let context: AudioContext;
  let track: MediaStreamTrack | undefined;
  let micSource: MediaStreamAudioSourceNode | null = null;
  let destination: MediaStreamAudioDestinationNode;
  try {
    context = new AudioContext();
    destination = context.createMediaStreamDestination();
    context.createMediaStreamSource(new MediaStream([shared])).connect(destination);
    track = destination.stream.getAudioTracks()[0];
  } catch {
    return null;
  }
  if (!track) {
    void context.close().catch(() => {});
    return null;
  }
  const connectMic = (next: MediaStreamTrack | null) => {
    micSource?.disconnect();
    micSource = null;
    if (!next) return;
    try {
      micSource = context.createMediaStreamSource(new MediaStream([next]));
      micSource.connect(destination);
    } catch {
      micSource = null; // the shared sound still goes out
    }
  };
  connectMic(mic);
  // Started from a click, but a browser may still hold it back.
  if (context.state === "suspended") void context.resume().catch(() => {});
  return {
    track,
    setMic: connectMic,
    close() {
      shared.stop();
      track.stop();
      void context.close().catch(() => {});
    },
  };
}
