const WORD = String.raw`[\p{Alphabetic}\p{M}\p{Nd}\p{Pc}‌‍]`;

export const spokenText = (markdown: string): string =>
  markdown
    .replace(/\r\n/gu, "\n")
    .replace(/<think>.*?<\/think>/gsu, " ")
    .replace(/```[^\n]*\n?.*?```/gsu, " Code block omitted. ")
    .replace(/!\[([^\]]*)\]\([^\)]+\)/gu, "$1")
    .replace(/\[([^\]]+)\]\([^\)]+\)/gu, "$1")
    .replace(/https?:\/\/\S+/gu, "link")
    .replace(/`([^`]+)`/gu, "$1")
    .replace(/^\s{0,3}#{1,6}\s+/gmu, "")
    .replace(/^\s*>\s?/gmu, "")
    .replace(/^\s*[-*+]\s+/gmu, "")
    .replace(/^\s*([-*_]){3,}\s*$/gmu, " ")
    .replace(/\*\*([^\*]+)\*\*/gu, "$1").replace(/__([^_]+)__/gu, "$1").replace(/~~([^~]+)~~/gu, "$1")
    .replace(new RegExp(String.raw`(?<!${WORD})\*([^\*\n]+)\*(?!${WORD})`, "gu"), "$1")
    .replace(new RegExp(String.raw`(?<!${WORD})_([^_\n]+)_(?!${WORD})`, "gu"), "$1")
    .replace(/\s*\n+\s*/gu, ". ").replace(/\.\s*\./gu, ".").replace(/[ \t]{2,}/gu, " ").trim();

export function mergeDictation(prefix: string, transcript: string): string {
  const spoken = transcript.trim();
  if (!spoken) return prefix;
  if (!prefix) return spoken;
  return /\s$/u.test(prefix) ? `${prefix}${spoken}` : `${prefix} ${spoken}`;
}
