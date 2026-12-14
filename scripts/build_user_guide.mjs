#!/usr/bin/env node
/** Render the captured canonical documentation. Never used by app startup/builds. */
import { readFile, writeFile, mkdir, cp } from "node:fs/promises";
import { createHash } from "node:crypto";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { Marked } from "./user-guide/node_modules/marked/lib/marked.esm.js";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const args = process.argv.slice(2);
const option = (name, fallback) => args.includes(name) ? args[args.indexOf(name) + 1] : fallback;
const sourceFile = path.resolve(option("--source", path.join(root, "reference/user-guide-source.json")));
const regents = path.resolve(option("--regents-dir", path.join(root, "../regents")));
const output = path.resolve(option("--output", path.join(root, "reference/user-guide")));
const source = JSON.parse(await readFile(sourceFile, "utf8"));
const sha = bytes => createHash("sha256").update(bytes).digest("hex");
const escape = text => String(text).replace(/[&<>"']/g, char => ({ "&":"&amp;", "<":"&lt;", ">":"&gt;", '"':"&quot;", "'":"&#39;" })[char]);
const slug = text => text.toLowerCase().replace(/[^\p{L}\p{N}]+/gu, "-").replace(/^-|-$/g, "") || "section";
const pageIDs = new Set(source.pages.map(page => page.id));
if (pageIDs.size !== source.pages.length || !pageIDs.has("/docs/cloak/inference")) throw new Error("Incomplete or duplicate page catalog");
const assetMap = new Map((source.assets ?? []).map(asset => [asset.source_path.replace(/^platform\/priv\/static/, ""), asset.path]));
const localLinks = [];
const brokenLinks = [];

function routeURL(raw, page) {
  let url;
  try { url = new URL(raw, `https://regents.sh${page.id}`); } catch { return null; }
  const canonicalHost = url.protocol === "https:" && url.hostname === "regents.sh";
  if (canonicalHost) {
    const asset = assetMap.get(url.pathname);
    if (asset) return { url: asset, asset: true };
    let route = url.pathname.replace(/\.md$/, "").replace(/\/$/, "");
    if (route === "/cloak/install") route = "/docs/cloak/install";
    // Older public walkthroughs link the former installer verification anchor.
    if (route === "/docs/cloak/install" && url.hash === "#verify") url.hash = "signed-disk-image";
    if (route === "/cloak/guides") route = "/docs/cloak/inference";
    if (pageIDs.has(route)) {
      // A captured configurator includes the default and all readable option branches.
      localLinks.push({ from: page.id, to: route, fragment: url.hash.slice(1) });
      return { url: `#${route}${url.hash}`, local: true };
    }
    if (route.startsWith("/docs/cloak") || route.startsWith("/cloak/guides/")) brokenLinks.push({ from: page.id, target: raw });
  }
  if (["https:", "http:"].includes(url.protocol) && !url.username && !url.password) return { url: url.href, external: true };
  return null;
}

const pages = source.pages.map(page => {
  const ids = new Set(["page-title"]);
  const renderer = {
    heading({ tokens, depth }) {
      const html = this.parser.parseInline(tokens);
      const plain = html.replace(/<[^>]*>/g, "").replace(/&amp;/g, "&");
      let id = slug(plain), n = 1;
      const base = id;
      while (ids.has(id)) id = `${base}-${++n}`;
      ids.add(id);
      return `<h${depth} id="${escape(id)}">${html}</h${depth}>\n`;
    },
    html({ text }) {
      // Preserve authored disclosure sections; raw HTML cannot add scripts, frames or network assets.
      return text.replace(/<[^>]*>/g, tag => /^<\/?(?:details|summary)(?:\s+class="docs-agent-details")?\s*>$/i.test(tag) ? tag : escape(tag));
    },
    link({ href, title, tokens }) {
      const label = this.parser.parseInline(tokens);
      const target = routeURL(href, page);
      if (!target) return label;
      if (target.asset && /\.mp4$/i.test(target.url)) return `<video controls preload="none" aria-label="Demo video" src="${escape(target.url)}"></video>${label}`;
      return `<a href="${escape(target.url)}"${target.external ? ' class="external" rel="noopener noreferrer"' : ""}${title ? ` title="${escape(title)}"` : ""}>${label}</a>`;
    },
    image({ href, text }) {
      const target = routeURL(href, page);
      if (!target?.asset) throw new Error(`Unbundled image in ${page.id}: ${href}`);
      return `<img src="${escape(target.url)}" alt="${escape(text)}" loading="lazy">`;
    }
  };
  const markdown = page.markdown.replace(/^---\r?\n[\s\S]*?\r?\n---\r?\n/, "").trimStart().replace(/^# [^\n]+\n/, "");
  const body = new Marked({ gfm: true, renderer }).parse(markdown).replace(/<table>/g, '<div class="table-scroll" tabindex="0" role="region" aria-label="Scrollable table"><table>').replace(/<\/table>/g, "</table></div>");
  return { id: page.id, title: page.title, group: page.group, html: `<h1 id="page-title">${escape(page.title)}</h1>\n${body}`, text: markdown.replace(/<[^>]*>/g, " ").replace(/[#*_`|>\[\]]/g, " ").replace(/\s+/g, " ").trim(), anchors: [...ids] };
});

// Old public content can contain outdated heading fragments. Keep the chapter local,
// report those fragments for source correction, and never turn them into online links.
const anchorSets = new Map(pages.map(page => [page.id, new Set(page.anchors)]));
const staleFragments = localLinks.filter(link => link.fragment && !anchorSets.get(link.to)?.has(decodeURIComponent(link.fragment)));
if (brokenLinks.length) throw new Error(`Unresolved documentation routes:\n${JSON.stringify(brokenLinks, null, 2)}`);
const provenance = `Canonical documentation: regents-ai/regents. Source ${source.source.revision}${source.source.dirty ? " with recorded source changes" : ""}. Walkthrough exports are separately dated published snapshots. The Privacy Pools walkthrough includes labelled alternative instructions; it does not execute transactions or provide a live configurator.`;
const data = { entry: "/docs/cloak/inference", docs_release: source.docs_release, snapshot_date: source.snapshot_date, provenance, pages: pages.map(({ anchors, ...page }) => page) };
await mkdir(output, { recursive: true });
for (const filename of ["index.html", "guide.css", "guide.js"]) await cp(path.join(root, "scripts/user-guide", filename), path.join(output, filename));
await writeFile(path.join(output, "content.js"), `// Generated by scripts/build_user_guide.mjs; edit the website sources.\nwindow.CLOAK_GUIDE = ${JSON.stringify(data).replace(/</g, "\\u003c")};\n`);
for (const asset of source.assets ?? []) {
  if (!/^assets\/[a-zA-Z0-9_./-]+$/.test(asset.path) || asset.path.split("/").includes("..")) throw new Error("Invalid asset path");
  const src = path.resolve(regents, asset.source_path);
  if (!src.startsWith(regents + path.sep)) throw new Error("Asset outside source checkout");
  const capturedAsset = await readFile(src);
  if (capturedAsset.length !== asset.size || sha(capturedAsset) !== asset.source_sha256) throw new Error(`Source media changed after capture: ${asset.source_path}`);
  const destination = path.join(output, asset.path);
  await mkdir(path.dirname(destination), { recursive: true });
  await writeFile(destination, capturedAsset);
}
const filenames = ["index.html", "guide.css", "guide.js", "content.js", ...(source.assets ?? []).map(asset => asset.path)].sort();
const files = [];
for (const name of filenames) {
  const bytes = await readFile(path.join(output, name));
  files.push({ path: name, sha256: sha(bytes), bytes: bytes.length });
}
const generatorInputs = {};
for (const name of ["scripts/build_user_guide.mjs", "scripts/capture_user_guide.py", "scripts/user-guide/index.html", "scripts/user-guide/guide.css", "scripts/user-guide/guide.js", "scripts/user-guide/package.json", "scripts/user-guide/package-lock.json"]) generatorInputs[name] = sha(await readFile(path.join(root, name)));
const manifest = {
  schema_version: 1, generated_by: "cloak-user-guide-v1", entry: data.entry,
  docs_release: source.docs_release, snapshot_date: source.snapshot_date,
  source: source.source, source_sha256: sha(await readFile(sourceFile)),
  generator_inputs: generatorInputs,
  pages: source.pages.map(page => ({ id: page.id, title: page.title, group: page.group, source_url: page.source_url, source_kind: page.source_kind, sha256: page.source_sha256 })),
  stale_fragments: staleFragments, files
};
await writeFile(path.join(output, "manifest.json"), JSON.stringify(manifest, null, 2) + "\n");
console.log(`USER_GUIDE_BUILT: ${pages.length} pages, ${source.assets?.length ?? 0} assets, ${files.reduce((total, file) => total + file.bytes, 0)} bytes; ${staleFragments.length} existing heading fragments need source review.`);
