// @vitest-environment jsdom
import type { PlatformReport } from "@mindfultech/shared";
import { expect, it } from "vitest";
import { useChat } from "./index";
import { usePlatformInsights } from "./platformInsights";
import { useVault } from "./vault";

// What one person opened isn't there for the next one who signs in on the same tab.

const person = (userId: string) => ({
  userId,
  email: `${userId}@example.com`,
  role: "admin" as const,
});
const open = () => {
  useVault.setState({
    status: "ready",
    session: { token: "t", expiresAt: Date.now() + 60_000 },
    secrets: [
      {
        secretId: "vs_1",
        channelId: "ch",
        name: "DB",
        createdBy: "ana",
        allowedUserIds: [],
        createdAt: 1,
      },
    ],
  });
  usePlatformInsights.setState({
    allowed: true,
    status: "ready",
    report: { generatedAt: 1 } as PlatformReport,
  });
};

it("signing out locks the Vault and forgets the insights report", () => {
  useChat.getState().setSession(person("ana"));
  open();
  // The same person's session refreshed: nothing changes.
  useChat.getState().setSession(person("ana"));
  expect(useVault.getState().openToken()).toBe("t");
  expect(usePlatformInsights.getState().allowed).toBe(true);

  useChat.getState().setSession(null);
  expect(useVault.getState()).toMatchObject({ status: "locked", session: null, secrets: [] });
  expect(usePlatformInsights.getState()).toMatchObject({
    allowed: null,
    status: "idle",
    report: null,
  });
});
