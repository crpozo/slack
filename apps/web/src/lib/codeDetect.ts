// ---------------------------------------------------------------------------
// Code in a message (Phase 88). Pasted terminal output, JSON, a snippet: sent
// as plain text it lost its indentation and couldn't be copied in one go. A
// message that reads as code is shown as a code block (monospace, its spaces
// kept) with a copy button, without anyone having to type the ``` fences.
// ---------------------------------------------------------------------------

/** The fewest lines that make a paste worth treating as code. */
const MIN_LINES = 3;

/** What a line of code or of a terminal looks like. */
const CODE_LINE = new RegExp(
  [
    String.raw`^\s*[~\w./-]*\s?[$#>]\s+\S`, // a shell prompt: "~ $ aws …", "> npm i"
    String.raw`^\s*[~\w./-]*\s?[$#]\s*$`, // an empty prompt
    String.raw`^\s*[{}\[\]()]+[,;]?\s*$`, // only brackets
    String.raw`^\s*"[^"]+"\s*:\s*.+`, // "key": value
    String.raw`[{(\[;,]\s*$`, // ends opening a block, or with ; or ,
    String.raw`^\s*(const|let|var|function|import|export|return|if|else|for|while|class|def|from|async|await|public|private|package|using|#include|SELECT|INSERT|UPDATE|DELETE|CREATE|ALTER)\b`,
    String.raw`^\s*(aws|npm|pnpm|yarn|git|curl|docker|kubectl|ssh|cd|ls|sudo|pip|python3?|node|npx|brew|terraform|cdk)\s+\S`,
    String.raw`^\s*[\w.$\]\[]+\s*(=|:=|=>|\+=)\s*\S`, // an assignment
    String.raw`^\s*</?[a-zA-Z][\w-]*(\s[^>]*)?>`, // a tag
    String.raw`^\s*(//|#!|/\*|\*/|-- )`, // a comment
    String.raw`^\s{2,}\S`, // indented
  ].join("|"),
);

/** Whether a message's text reads as code or terminal output rather than prose. */
export function looksLikeCode(text: string): boolean {
  const trimmed = text.trim();
  if (!trimmed || trimmed.includes("```")) return false;
  // A whole JSON document, however short.
  if (/^[{[]/.test(trimmed) && /[}\]]$/.test(trimmed) && trimmed.length > 8) {
    try {
      const parsed: unknown = JSON.parse(trimmed);
      if (parsed && typeof parsed === "object") return true;
    } catch {
      // Not JSON: the lines decide.
    }
  }
  const lines = trimmed.split(/\r?\n/).filter((l) => l.trim());
  if (lines.length < MIN_LINES) return false;
  const code = lines.filter((l) => CODE_LINE.test(l)).length;
  return code / lines.length >= 0.6;
}

/** The code of a message's ``` blocks, joined; `null` when it has none. */
export function fencedCode(text: string): string | null {
  const blocks = [...text.matchAll(/```[^\n]*\n([\s\S]*?)```/g)].map((m) =>
    m[1]!.replace(/\n$/, ""),
  );
  return blocks.length ? blocks.join("\n\n") : null;
}

/** What the copy button of a message copies: its code, when it has or is some; else nothing. */
export function copyableCode(text: string): string | null {
  return fencedCode(text) ?? (looksLikeCode(text) ? text.trim() : null);
}
