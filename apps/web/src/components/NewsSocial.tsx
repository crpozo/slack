import type { NewsSocialPost, NewsSocialSource } from "@mindfultech/shared";
import { useState } from "react";
import { CARD, KICKER, META, SectionHeader } from "./NewsDashboard";

/** The tab's id for a source (`news-social-instagram-evolving-ai`). */
export const socialSectionId = (source: Pick<NewsSocialSource, "key">) =>
  `news-social-${source.key.replace(/[^a-z0-9]+/gi, "-")}`;

/** A caption longer than this is cut, with "ver más". */
export const CAPTION_CHARS = 220;

const dateFmt = new Intl.DateTimeFormat("es", { day: "numeric", month: "short", year: "numeric" });
const countFmt = new Intl.NumberFormat("es", { notation: "compact", maximumFractionDigits: 1 });

/**
 * One Instagram account's posts as a page of AI News (Phase 82): its picture
 * (a reel's cover), the caption, the date, the account's credit and the link
 * to the post on Instagram, where a reel plays. Nothing of theirs is hosted
 * here. With no posts (the account couldn't be read, or hasn't been yet) it
 * says so kindly instead of failing.
 */
export function NewsSocialSection({
  source,
  posts,
  loadFailed = false,
}: Readonly<{ source: NewsSocialSource; posts: NewsSocialPost[]; loadFailed?: boolean }>) {
  const id = socialSectionId(source);
  const handle = `@${source.username}`;
  return (
    <section
      id={id}
      role="tabpanel"
      aria-labelledby={`${id}-title`}
      className="flex flex-col gap-7"
      data-news-social={source.key}
    >
      <SectionHeader
        id={`${id}-title`}
        kicker={
          source.followers
            ? `${handle} · ${countFmt.format(source.followers)} seguidores`
            : `${handle} en Instagram`
        }
        title={source.displayName}
      />
      {posts.length === 0 ? (
        <EmptyState source={source} loadFailed={loadFailed} />
      ) : (
        <>
          {source.status === "error" && (
            <p
              role="status"
              className="border-l-2 border-warning bg-warning/10 px-4 py-2.5 text-sm"
            >
              No pudimos leer Instagram hace un momento: estas son las últimas publicaciones que
              teníamos.
            </p>
          )}
          <ul className="grid grid-cols-[minmax(0,1fr)] gap-4 cq-sm:grid-cols-2 cq-lg:grid-cols-3">
            {posts.map((post) => (
              <li key={post.id} className="flex">
                <PostCard post={post} handle={handle} />
              </li>
            ))}
          </ul>
        </>
      )}
    </section>
  );
}

function EmptyState({
  source,
  loadFailed,
}: Readonly<{ source: NewsSocialSource; loadFailed: boolean }>) {
  let text = `Aún no hay publicaciones de @${source.username}. Las leemos cada 20 minutos: vuelve en un rato.`;
  if (loadFailed)
    text = "No pudimos cargar las publicaciones ahora. Vuelve a intentarlo en un momento.";
  else if (source.status === "error") {
    text = `Por ahora no podemos leer las publicaciones de @${source.username}. Lo seguimos intentando; mientras, puedes verlas en Instagram.`;
  }
  return (
    <div className={`flex flex-col items-start gap-3 ${CARD}`} data-news-social-empty>
      <p role="status" className="text-sm leading-[1.6] text-ink-secondary">
        {text}
      </p>
      <a
        href={`https://www.instagram.com/${encodeURIComponent(source.username)}/`}
        target="_blank"
        rel="noopener noreferrer"
        className="text-sm font-semibold text-ink underline underline-offset-4"
      >
        Abrir @{source.username} en Instagram
      </a>
    </div>
  );
}

function PostCard({ post, handle }: Readonly<{ post: NewsSocialPost; handle: string }>) {
  const [open, setOpen] = useState(false);
  const [broken, setBroken] = useState(false);
  const long = post.caption.length > CAPTION_CHARS;
  const caption =
    long && !open ? `${post.caption.slice(0, CAPTION_CHARS).trimEnd()}…` : post.caption;
  const kind = post.isVideo ? "Reel" : post.isAlbum ? "Álbum" : "Publicación";
  return (
    <article className={`flex w-full min-w-0 flex-col gap-3 ${CARD}`} data-news-social-post>
      <a
        href={post.permalink}
        target="_blank"
        rel="noopener noreferrer"
        className="group relative block aspect-square overflow-hidden rounded-xl bg-ink/[0.07] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary"
        aria-label={`Ver ${post.isVideo ? "el reel" : "la publicación"} de ${handle} en Instagram`}
      >
        {post.imageUrl && !broken ? (
          <img
            src={post.imageUrl}
            alt=""
            loading="lazy"
            decoding="async"
            referrerPolicy="no-referrer"
            onError={() => setBroken(true)}
            className="h-full w-full object-cover transition group-hover:scale-[1.02]"
          />
        ) : (
          <span className={`flex h-full w-full items-center justify-center text-center ${META}`}>
            {post.isVideo ? "Reel" : "Imagen"} · {handle}
          </span>
        )}
        {post.isVideo && (
          <span className="absolute bottom-2 left-2 rounded-full bg-black/70 px-2.5 py-1 text-[11px] font-semibold text-white">
            ▶ Ver en Instagram
          </span>
        )}
      </a>
      <p className={META}>
        <span className={KICKER}>{kind}</span>
        <span aria-hidden="true"> · </span>
        <time dateTime={post.publishedAt}>{dateFmt.format(new Date(post.publishedAt))}</time>
      </p>
      {post.caption && (
        <p className="whitespace-pre-line break-words text-sm leading-[1.6] text-ink [text-wrap:pretty]">
          {caption}{" "}
          {long && (
            <button
              type="button"
              onClick={() => setOpen(!open)}
              aria-expanded={open}
              className="font-semibold text-ink-secondary underline underline-offset-4 hover:text-ink"
            >
              {open ? "ver menos" : "ver más"}
            </button>
          )}
        </p>
      )}
      <p className="mt-auto flex flex-wrap items-center justify-between gap-x-3 gap-y-1 pt-1 text-[13px] text-ink-secondary">
        <span data-news-social-credit>
          Crédito: <span className="font-semibold text-ink">{handle}</span>
        </span>
        <a
          href={post.permalink}
          target="_blank"
          rel="noopener noreferrer"
          className="font-semibold text-ink underline underline-offset-4"
        >
          Ver en Instagram
        </a>
      </p>
    </article>
  );
}
