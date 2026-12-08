import { memo, useEffect, useRef, useState, type ReactNode } from "react";
import Markdown, { type Components, type Options } from "react-markdown";
import remarkGfm from "remark-gfm";
import remarkMath from "remark-math";
import rehypeKatex from "rehype-katex";
import { Check, Copy } from "lucide-react";
import "katex/dist/katex.min.css";

// A single $ stays a dollar sign, so prices are never read as math.
const remarkPlugins: Options["remarkPlugins"] = [remarkGfm, [remarkMath, { singleDollarTextMath: false }]];
const rehypePlugins: Options["rehypePlugins"] = [rehypeKatex];

function Address({ words, address }: { words: ReactNode; address: string }) {
  const plain = typeof words === "string" ? words : null;
  if (!address || address.startsWith("#")) return <>{words}</>;
  if (plain === "" || plain === address) return <span className="answer-address">{address}</span>;
  return <>{words} <span className="answer-address">({address})</span></>;
}

function CodeBlock({ children }: { children?: ReactNode }) {
  const pre = useRef<HTMLPreElement>(null), timer = useRef<number>(undefined);
  const [copied, setCopied] = useState(false);
  useEffect(() => () => window.clearTimeout(timer.current), []);
  const copy = () => {
    void navigator.clipboard.writeText((pre.current?.textContent ?? "").replace(/\n$/, "")).then(() => {
      setCopied(true); window.clearTimeout(timer.current);
      timer.current = window.setTimeout(() => setCopied(false), 1500);
    }, () => {});
  };
  return (
    <div className="answer-code">
      <pre ref={pre} tabIndex={0}>{children}</pre>
      <button type="button" onClick={copy} aria-label={copied ? "Copied" : "Copy code"} title={copied ? "Copied" : "Copy code"} data-copied={copied || undefined}>
        {copied ? <><Check aria-hidden="true" className="h-3 w-3" /><span>Copied</span></> : <Copy aria-hidden="true" className="h-3 w-3" />}
      </button>
    </div>
  );
}

const showAsWritten = (url: string) => url;
const components: Components = {
  a: ({ href, children }) => <Address words={children} address={href ?? ""} />,
  img: ({ src, alt }) => <Address words={alt ?? ""} address={src ?? ""} />,
  pre: ({ children }) => <CodeBlock>{children}</CodeBlock>,
  table: ({ children }) => <div className="answer-table"><table>{children}</table></div>,
};

function dollarMath(markdown: string): string {
  let fence: string | null = null;
  return markdown.split("\n").map((line) => {
    const [, marker, info] = /^\s*(`{3,}|~{3,})(.*)$/.exec(line) ?? [];
    if (fence) { if (marker?.startsWith(fence) && !info.trim()) fence = null; return line; }
    if (marker) { fence = marker; return line; }
    const display = /^(\s*)\\\[((?:(?!\\\]).)*)\\\]\s*$/.exec(line);
    if (display) return `${display[1]}$$\n${display[1]}${display[2]}\n${display[1]}$$`;
    if (/^\s*\\[[\]]\s*$/.test(line)) return line.replace(/\\[[\]]/, () => "$$");
    return line.replace(/(`+).*?\1|\\\((.+?)\\\)|\\\[(.+?)\\\]/g, (m, ticks, inline, block) => (ticks ? m : `$$${inline ?? block}$$`));
  }).join("\n");
}

export const AnswerText = memo(function AnswerText({ text }: { text: string }) {
  return (
    <div className="answer-text">
      <Markdown remarkPlugins={remarkPlugins} rehypePlugins={rehypePlugins} components={components} urlTransform={showAsWritten}>{dollarMath(text)}</Markdown>
    </div>
  );
});
