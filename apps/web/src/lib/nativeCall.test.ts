// @vitest-environment jsdom
import type { ServerEvent } from "@mindfultech/shared";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { FromApp, ToApp } from "./nativeCall";

const sent: ToApp[] = [];
let toPage: (message: FromApp) => void = () => {};

beforeEach(() => {
  vi.resetModules();
  sent.length = 0;
  // The call itself has its own tests: here it only has to start.
  vi.stubGlobal(
    "MediaStream",
    class {
      getTracks = () => [];
      getAudioTracks = () => [];
      getVideoTracks = () => [];
    },
  );
  vi.stubGlobal("chrome", {
    webview: {
      postMessage: (message: ToApp) => sent.push(message),
      addEventListener: (_: string, listener: (event: { data: FromApp }) => void) => {
        toPage = (data) => listener({ data });
      },
    },
  });
});

const ME = { userId: "yo", email: "yo@example.test", role: "member" as const };

describe("the native app's call window", () => {
  it("talks through the app's connection, and only about the call", async () => {
    const { startNativeCall } = await import("./nativeCall");
    expect(startNativeCall()).toBe(true);
    expect(sent).toEqual([{ kind: "ready" }]);

    toPage({ kind: "open" });
    toPage({
      kind: "start",
      me: ME,
      call: { type: "out", channelId: "dm_ana_yo", peerId: "ana", media: "audio" },
    });
    // The socket asks for a token: it is the app's.
    await vi.waitFor(() => expect(sent).toContainEqual({ kind: "token" }));
    toPage({ kind: "token", token: "del.app.nativa" });
    await vi.waitFor(() =>
      expect(sent.some((m) => m.kind === "frame" && m.data.includes('"op":"list"'))).toBe(true),
    );
    const actions = sent.flatMap((m) =>
      m.kind === "frame" ? [(JSON.parse(m.data) as { action: string }).action] : [],
    );
    // Neither the heartbeat nor anyone's history: those are the app's.
    expect(actions).not.toContain("ping");
    expect(actions).not.toContain("history");
  });

  it("hears its call and its own messages, not everyone else's", async () => {
    const { isForTheCall } = await import("./nativeCall");
    const event = (e: unknown) => isForTheCall(e as ServerEvent, "yo");
    expect(event({ type: "call.answer" })).toBe(true);
    expect(event({ type: "message.new", message: { userId: "yo" } })).toBe(true);
    expect(event({ type: "message.new", message: { userId: "ana" } })).toBe(false);
    expect(event({ type: "user.typing" })).toBe(false);
  });

  it("is nothing in a browser", async () => {
    vi.stubGlobal("chrome", undefined);
    const { startNativeCall } = await import("./nativeCall");
    expect(startNativeCall()).toBe(false);
  });
});
