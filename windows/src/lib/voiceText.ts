/** A word character as the Mac's `NSRegularExpression` reads `\w`; JavaScript's `\w` is ASCII only. */
const WORD = String.raw`[\p{Alphabetic}\p{M}\p{Nd}\p{Pc}‌‍]`;

/**
 * Turns a Markdown reply into plain text to speak, rule for rule as the Mac's
 * `VoiceText.spoken(from:)`.
 */
export function spokenText(markdown: string): string {
  return (
    markdown
      // The Mac reads a Windows line ending as one line break; JavaScript's `^` also matches inside it.
      .replace(/\r\n/gu, "\n")
      // Drop reasoning tags if present.
      .replace(/<think>.*?<\/think>/gsu, " ")
      // Replace fenced code blocks with a brief spoken cue.
      .replace(/```[^\n]*\n?.*?```/gsu, " Code block omitted. ")
      // Replace Markdown images ![alt](url) with alt text.
      .replace(/!\[([^\]]*)\]\([^\)]+\)/gu, "$1")
      // Replace Markdown links [label](url) with label text.
      .replace(/\[([^\]]+)\]\([^\)]+\)/gu, "$1")
      // Replace bare URLs with a short spoken cue.
      .replace(/https?:\/\/\S+/gu, "link")
      // Strip inline code backticks while keeping the identifier inside.
      .replace(/`([^`]+)`/gu, "$1")
      // Strip heading markers, blockquotes, and list bullets at line starts.
      .replace(/^\s{0,3}#{1,6}\s+/gmu, "")
      .replace(/^\s*>\s?/gmu, "")
      .replace(/^\s*[-*+]\s+/gmu, "")
      // Strip horizontal rules.
      .replace(/^\s*([-*_]){3,}\s*$/gmu, " ")
      // Strip emphasis markers (**bold**, __bold__, *italic*, _italic_, ~~strike~~).
      .replace(/\*\*([^\*]+)\*\*/gu, "$1")
      .replace(/__([^_]+)__/gu, "$1")
      .replace(/~~([^~]+)~~/gu, "$1")
      .replace(new RegExp(String.raw`(?<!${WORD})\*([^\*\n]+)\*(?!${WORD})`, "gu"), "$1")
      .replace(new RegExp(String.raw`(?<!${WORD})_([^_\n]+)_(?!${WORD})`, "gu"), "$1")
      // Collapse newlines and repeated whitespace cleanly.
      .replace(/\s*\n+\s*/gu, ". ")
      .replace(/\.\s*\./gu, ".")
      .replace(/[ \t]{2,}/gu, " ")
      .trim()
  );
}

/**
 * Merges a dictated utterance onto existing composer text (`VoiceText.mergeDictation` on the Mac).
 * Inserts a space unless the prefix is empty or already ends with whitespace.
 */
export function mergeDictation(prefix: string, transcript: string): string {
  const spoken = transcript.trim();
  if (!spoken) return prefix;
  if (!prefix) return spoken;
  return /\s$/u.test(prefix) ? `${prefix}${spoken}` : `${prefix} ${spoken}`;
}
