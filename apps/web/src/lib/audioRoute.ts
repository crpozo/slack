import { create } from "zustand";

// ---------------------------------------------------------------------------
// Where a call sounds on a phone: the earpiece (held to the ear, like a phone
// call) or the loudspeaker. A browser on a phone plays a call on the
// loudspeaker unless told otherwise, so a voice call starts on the earpiece
// and the call's controls offer the loudspeaker.
//
// A page has two ways to say so, depending on the browser:
//   - an output device per route (`setSinkId` on the call's `<audio>`), or
//   - Android Chrome's microphones: it lists "Speakerphone" and "Headset
//     earpiece" as inputs, and capturing from one moves the output with it.
// Where the browser offers neither (Safari on iPhone), there is nothing to
// switch and no button is shown.
// ---------------------------------------------------------------------------

export interface PhoneRoute {
  /** The microphone to capture from so the output follows (Android Chrome). */
  inputId: string | null;
  /** The output to play the call on (`setSinkId`). */
  sinkId: string | null;
}

export interface PhoneRoutes {
  earpiece: PhoneRoute | null;
  speaker: PhoneRoute | null;
  /** Headphones (wired or Bluetooth) are connected: the system routes to them. */
  headset: boolean;
}

type Device = Pick<MediaDeviceInfo, "kind" | "deviceId" | "label">;

const EARPIECE = /earpiece|receiver|auricular/i;
const SPEAKER = /speaker|altavoz|altoparlante/i;
const HEADSET = /bluetooth|wired|headphone|airpods|usb|aud[ií]fonos/i;

function routeOf(devices: readonly Device[], label: RegExp): PhoneRoute | null {
  const named = devices.filter((d) => d.deviceId && label.test(d.label));
  const inputId = named.find((d) => d.kind === "audioinput")?.deviceId ?? null;
  const sinkId = named.find((d) => d.kind === "audiooutput")?.deviceId ?? null;
  return inputId || sinkId ? { inputId, sinkId } : null;
}

/** The earpiece and loudspeaker among `devices`, when the browser names them. */
export function phoneRoutes(devices: readonly Device[]): PhoneRoutes {
  return {
    earpiece: routeOf(devices, EARPIECE),
    speaker: routeOf(devices, SPEAKER),
    headset: devices.some((d) => HEADSET.test(d.label)),
  };
}

/** A phone or tablet: the devices that have an earpiece to speak of. */
export const isPhone = (): boolean =>
  typeof navigator !== "undefined" && /Android|iPhone|iPod/i.test(navigator.userAgent);

interface AudioRouteState {
  /** The call can be moved between earpiece and loudspeaker: show the button. */
  available: boolean;
  speaker: boolean;
  /** The output the call's `<audio>` elements play on (null: the default). */
  sinkId: string | null;
}

const IDLE: AudioRouteState = { available: false, speaker: false, sinkId: null };

export const useAudioRoute = create<AudioRouteState>(() => IDLE);

/** Captures from this microphone for the call in progress (without saving it as a preference). */
type SwitchMic = (deviceId: string) => Promise<void>;

let switchMic: SwitchMic | null = null;
let stopWatching: (() => void) | null = null;

async function routes(): Promise<PhoneRoutes | null> {
  try {
    return phoneRoutes(await navigator.mediaDevices.enumerateDevices());
  } catch {
    return null;
  }
}

async function apply(speaker: boolean): Promise<void> {
  const owner = switchMic;
  const found = await routes();
  if (!owner || switchMic !== owner) return; // the call ended meanwhile
  if (!found?.earpiece || found.headset) {
    // Nothing to choose, or headphones are in: leave it to the system.
    useAudioRoute.setState({ ...IDLE, speaker });
    return;
  }
  const route = speaker ? found.speaker : found.earpiece;
  const sinkId = route?.sinkId ?? null;
  // With an output per route, the `<audio>` moves; otherwise the microphone does.
  if (!found.earpiece.sinkId) {
    const inputId = route?.inputId ?? "default";
    await owner(inputId).catch(() => {});
    if (switchMic !== owner) return;
  }
  useAudioRoute.setState({ available: true, speaker, sinkId });
}

/**
 * A call got its microphone: on a phone, voice calls go to the earpiece and
 * video calls stay on the loudspeaker (the phone is held in front of you).
 * Does nothing on computers.
 */
export function startPhoneRoute(media: "audio" | "video", mic: SwitchMic): void {
  if (!isPhone() || !navigator.mediaDevices?.enumerateDevices) return;
  endPhoneRoute();
  switchMic = mic;
  void apply(media === "video");
  // Headphones plugged in or taken off: the button comes and goes with them.
  const onChange = () => void apply(useAudioRoute.getState().speaker);
  navigator.mediaDevices.addEventListener?.("devicechange", onChange);
  stopWatching = () => navigator.mediaDevices.removeEventListener?.("devicechange", onChange);
}

/** The loudspeaker button. */
export function setSpeaker(on: boolean): void {
  if (switchMic) void apply(on);
}

/** The call is over. */
export function endPhoneRoute(): void {
  switchMic = null;
  stopWatching?.();
  stopWatching = null;
  useAudioRoute.setState(IDLE);
}

/** The loudspeaker button's state, or null where there is nothing to switch. */
export function useSpeakerControl(): { on: boolean; label: string; toggle: () => void } | null {
  const available = useAudioRoute((s) => s.available);
  const on = useAudioRoute((s) => s.speaker);
  if (!available) return null;
  return {
    on,
    label: on ? "Turn speaker off" : "Turn speaker on",
    toggle: () => setSpeaker(!on),
  };
}
