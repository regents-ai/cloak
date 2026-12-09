const WORD = String.raw`[\p{Alphabetic}\p{M}\p{Nd}\p{Pc}‌‍]`;
const RULES: ReadonlyArray<[RegExp, string]> = [
  [/\r\n/gu, "\n"], [/<think>.*?<\/think>/gsu, " "], [/```[^\n]*\n?.*?```/gsu, " Code block omitted. "],
  [/!\[([^\]]*)\]\([^\)]+\)/gu, "$1"], [/\[([^\]]+)\]\([^\)]+\)/gu, "$1"], [/https?:\/\/\S+/gu, "link"], [/`([^`]+)`/gu, "$1"],
  [/^\s{0,3}#{1,6}\s+/gmu, ""], [/^\s*>\s?/gmu, ""], [/^\s*[-*+]\s+/gmu, ""], [/^\s*([-*_]){3,}\s*$/gmu, " "],
  [/\*\*([^\*]+)\*\*/gu, "$1"], [/__([^_]+)__/gu, "$1"], [/~~([^~]+)~~/gu, "$1"],
  [new RegExp(String.raw`(?<!${WORD})\*([^\*\n]+)\*(?!${WORD})`, "gu"), "$1"],
  [new RegExp(String.raw`(?<!${WORD})_([^_\n]+)_(?!${WORD})`, "gu"), "$1"],
  [/\s*\n+\s*/gu, ". "], [/\.\s*\./gu, "."], [/[ \t]{2,}/gu, " "],
];

export const spokenText = (markdown: string): string => RULES.reduce((s, [re, rep]) => s.replace(re, rep), markdown).trim();
export const mergeDictation = (prefix: string, transcript: string): string => {
  const spoken = transcript.trim();
  return !spoken ? prefix : !prefix ? spoken : /\s$/u.test(prefix) ? `${prefix}${spoken}` : `${prefix} ${spoken}`;
};
