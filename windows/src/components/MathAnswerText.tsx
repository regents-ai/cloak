import Markdown, { type Components, type Options } from "react-markdown";
import remarkGfm from "remark-gfm";
import remarkMath from "remark-math";
import rehypeKatex from "rehype-katex";
import "katex/dist/katex.min.css";

// A single $ stays a dollar sign, so prices are never read as math.
const remarkPlugins: Options["remarkPlugins"] = [remarkGfm, [remarkMath, { singleDollarTextMath: false }]];
const rehypePlugins: Options["rehypePlugins"] = [rehypeKatex];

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

export default function MathAnswerText({ text, components, urlTransform }: { text: string; components: Components; urlTransform: (u: string) => string }) {
  return <Markdown remarkPlugins={remarkPlugins} rehypePlugins={rehypePlugins} components={components} urlTransform={urlTransform}>{dollarMath(text)}</Markdown>;
}
