import { useEffect, useRef } from "react";
import { useAudioRoute } from "../lib/audioRoute";

/** `<video>`/`<audio>` bound to a MediaStream (React can't set `srcObject` as a prop). */
export function StreamMedia({
  stream,
  kind,
  muted = false,
  className,
  label,
  onVideo,
}: Readonly<{
  stream: MediaStream | null;
  kind: "video" | "audio";
  muted?: boolean;
  className?: string;
  label?: string;
  /** The `<video>` element, e.g. for native picture-in-picture. */
  onVideo?: (el: HTMLVideoElement | null) => void;
}>) {
  const ref = useRef<HTMLVideoElement & HTMLAudioElement>(null);
  useEffect(() => {
    if (kind !== "video" || !onVideo) return;
    onVideo(ref.current);
    return () => onVideo(null);
  }, [kind, onVideo]);
  useEffect(() => {
    const el = ref.current;
    if (!el || el.srcObject === stream) return;
    el.srcObject = stream;
    if (stream) void el.play().catch(() => {}); // autoplay may need a gesture; we had one
  }, [stream]);
  // On a phone the call plays on the earpiece or the loudspeaker (see `audioRoute`).
  const sinkId = useAudioRoute((s) => s.sinkId);
  useEffect(() => {
    const el = ref.current as
      (HTMLMediaElement & { setSinkId?: (id: string) => Promise<void> }) | null;
    if (kind !== "audio" || !el?.setSinkId || (sinkId === null && !el.sinkId)) return;
    void el.setSinkId(sinkId ?? "").catch(() => {});
  }, [kind, sinkId]);
  if (kind === "audio") {
    return (
      <audio ref={ref} autoPlay className="hidden">
        <track kind="captions" />
      </audio>
    );
  }
  return (
    <video ref={ref} autoPlay playsInline muted={muted} className={className} aria-label={label}>
      <track kind="captions" />
    </video>
  );
}
