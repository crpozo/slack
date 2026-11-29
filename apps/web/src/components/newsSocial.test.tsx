// @vitest-environment jsdom
import type { NewsSocialPost, NewsSocialSource } from "@mindfultech/shared";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { createNewsSocialStore } from "../store/newsSocial";
import { NewsDashboard } from "./NewsDashboard";
import { CAPTION_CHARS, NewsSocialSection, socialSectionId } from "./NewsSocial";

// Phase 82: an Instagram account's posts as a page of AI News.

const source: NewsSocialSource = {
  key: "instagram#evolving.ai",
  type: "instagram",
  username: "evolving.ai",
  displayName: "Evolving AI",
  active: true,
  status: "ok",
  followers: 4_900_000,
};
const post = (id: string, extra: Partial<NewsSocialPost> = {}): NewsSocialPost => ({
  id,
  sourceKey: source.key,
  caption: `Caption ${id}`,
  isVideo: false,
  isAlbum: false,
  permalink: `https://www.instagram.com/p/${id}/`,
  publishedAt: "2026-11-28T10:00:00.000Z",
  imageUrl: `https://cdn.example/${id}.jpg`,
  ...extra,
});

afterEach(cleanup);

describe("a social source's page in AI News", () => {
  it("is a tab of its own, after the analysis's", () => {
    render(
      <NewsDashboard
        dateLabel="Dom 29 nov 2026"
        storyCount={1}
        stories={[
          {
            headline: "OpenAI lanza agentes",
            summary: "Resumen.",
            sourceName: "TechCrunch",
            link: "https://e.com/a",
            thumbnailUrl: null,
            pubDate: null,
          },
        ]}
        trends={[]}
        takeaways={[]}
        extraSections={[
          {
            id: socialSectionId(source),
            label: source.displayName,
            content: <NewsSocialSection source={source} posts={[post("a")]} />,
          },
        ]}
        now={0}
        refreshing={false}
        onRefresh={() => {}}
      />,
    );
    expect(screen.queryByText("Caption a")).toBeNull();
    fireEvent.click(screen.getByRole("tab", { name: "Evolving AI" }));
    expect(screen.getByRole("tabpanel").id).toBe("news-social-instagram-evolving-ai");
    expect(screen.getByText("Caption a")).toBeTruthy();
    expect(screen.queryByText("OpenAI lanza agentes")).toBeNull();
  });

  it("shows each post's picture, date, credit and link to the original", () => {
    render(
      <NewsSocialSection
        source={source}
        posts={[
          post("pic"),
          post("reel", { isVideo: true, imageUrl: "https://cdn.example/cover.jpg" }),
          post("bare", { isVideo: true, imageUrl: null }),
        ]}
      />,
    );
    expect(screen.getByText(/@evolving\.ai · .*seguidores/)).toBeTruthy();
    const cards = screen.getAllByRole("article");
    expect(cards).toHaveLength(3);
    const [pic, reel, bare] = cards as [HTMLElement, HTMLElement, HTMLElement];
    expect(pic.querySelector("img")?.getAttribute("src")).toBe("https://cdn.example/pic.jpg");
    expect(within(pic).getByText("28 nov 2026")).toBeTruthy();
    expect(pic.querySelector("[data-news-social-credit]")?.textContent).toBe(
      "Crédito: @evolving.ai",
    );
    const link = within(pic).getByRole("link", { name: "Ver en Instagram" });
    expect(link.getAttribute("href")).toBe("https://www.instagram.com/p/pic/");
    expect(link.getAttribute("target")).toBe("_blank");
    expect(link.getAttribute("rel")).toContain("noopener");
    // A reel shows its cover and plays on Instagram: no video of theirs is ever on our page.
    expect(reel.querySelector("img")?.getAttribute("src")).toBe("https://cdn.example/cover.jpg");
    expect(within(reel).getByText("▶ Ver en Instagram")).toBeTruthy();
    expect(document.querySelector("video")).toBeNull();
    // No picture came: a placeholder, and the link still works.
    expect(bare.querySelector("img")).toBeNull();
    expect(within(bare).getByText("Reel · @evolving.ai")).toBeTruthy();
    // A picture whose address expired falls back to the placeholder too.
    fireEvent.error(pic.querySelector("img")!);
    expect(pic.querySelector("img")).toBeNull();
    expect(within(pic).getByText("Imagen · @evolving.ai")).toBeTruthy();
  });

  it("cuts a long caption, with ver más", () => {
    const long = `${"palabra ".repeat(60)}FIN`;
    render(<NewsSocialSection source={source} posts={[post("a", { caption: long })]} />);
    expect(screen.queryByText(/FIN/)).toBeNull();
    const shown = screen.getByRole("article").querySelector("p.whitespace-pre-line")!;
    expect(shown.textContent!.length).toBeLessThan(CAPTION_CHARS + 20);
    fireEvent.click(screen.getByRole("button", { name: "ver más" }));
    expect(screen.getByText(/FIN/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "ver menos" }));
    expect(screen.queryByText(/FIN/)).toBeNull();
    // A short one has no button.
    cleanup();
    render(<NewsSocialSection source={source} posts={[post("b")]} />);
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("is kindly empty when the account couldn't be read, with a way to Instagram", () => {
    render(<NewsSocialSection source={{ ...source, status: "error" }} posts={[]} />);
    expect(screen.getByRole("status").textContent).toMatch(/no podemos leer/i);
    expect(
      screen.getByRole("link", { name: "Abrir @evolving.ai en Instagram" }).getAttribute("href"),
    ).toBe("https://www.instagram.com/evolving.ai/");
    cleanup();
    render(<NewsSocialSection source={{ ...source, status: "pending" }} posts={[]} />);
    expect(screen.getByRole("status").textContent).toMatch(/Aún no hay publicaciones/);
    cleanup();
    // What we had stays, with a note, when only the last read failed.
    render(<NewsSocialSection source={{ ...source, status: "error" }} posts={[post("a")]} />);
    expect(screen.getByRole("status").textContent).toMatch(/últimas publicaciones que/);
    expect(screen.getByText("Caption a")).toBeTruthy();
  });
});

describe("the social news store", () => {
  it("loads once, keeps it for five minutes, and survives a failure", async () => {
    let at = 1_000_000;
    const list = vi.fn().mockResolvedValue({ sources: [source], posts: [post("a")] });
    const store = createNewsSocialStore({ list }, () => at);
    await store.getState().load();
    await store.getState().load();
    expect(list).toHaveBeenCalledTimes(1);
    expect(store.getState()).toMatchObject({ status: "ready" });
    at += 5 * 60_000 + 1;
    list.mockRejectedValueOnce(new Error("offline"));
    await store.getState().load();
    // What we had stays on screen.
    expect(store.getState().status).toBe("ready");
    expect(store.getState().data?.posts).toHaveLength(1);
    // Nothing yet and it fails: an error the tab can show, never thrown.
    const failing = createNewsSocialStore({ list: vi.fn().mockRejectedValue(new Error("x")) });
    await failing.getState().load();
    expect(failing.getState()).toMatchObject({ status: "error", data: null });
  });
});
