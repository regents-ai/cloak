import { useEffect, useRef, useState } from "react";
import { rpc } from "../lib/rpc";
import { errText } from "../lib/format";
import type { RagFolderDto } from "../types/cloak";

type Hit = { path: string; digest: string; score: number };
export default function WindowsMediaSearch({ folders }: { folders: RagFolderDto[] }) {
  const [choice, choose] = useState(""), [query, edit] = useState("");
  const folderId = folders.find((f) => f.id === choice)?.id ?? folders[0]?.id ?? "";
  const [busy, wait] = useState(false), [error, fail] = useState(""), [message, say] = useState("");
  const [hits, rank] = useState<Hit[]>([]), [image, show] = useState<{ name: string; uri: string } | null>(null);
  const generation = useRef(0), audio = useRef<AudioContext | null>(null);

  useEffect(() => {
    generation.current++; rank([]); show(null); fail(""); say(""); wait(false);
    return () => { generation.current++; void audio.current?.close().catch(() => {}); audio.current = null; };
  }, [folderId]);

  async function run(action: (gen: number) => Promise<void>) {
    const g = generation.current; wait(true); fail(""); say("");
    try { await action(g); } catch (e) { if (g === generation.current) fail(errText(e)); }
    finally { if (g === generation.current) wait(false); }
  }
  async function preview(hit: Hit) {
    await run(async (g) => {
      show(null); await audio.current?.close().catch(() => {}); audio.current = null;
      const response = await rpc<ArrayBuffer | number[]>("open_windows_media", { folderId, path: hit.path, expected: hit.digest });
      if (g !== generation.current) return;
      const data = Array.isArray(response) ? Uint8Array.from(response).buffer : response;
      if (hit.path.toLowerCase().endsWith(".wav")) {
        const ctx = new AudioContext(); audio.current = ctx;
        const wav = await ctx.decodeAudioData(data);
        if (g !== generation.current || ctx.state === "closed") return;
        const player = ctx.createBufferSource(); player.buffer = wav; player.connect(ctx.destination); await ctx.resume(); player.start();
        say(`Playing ${hit.path}`);
      } else {
        const reader = new FileReader();
        reader.onload = () => { if (g === generation.current && typeof reader.result === "string") show({ name: hit.path, uri: reader.result }); };
        reader.readAsDataURL(new Blob([data], { type: "image/png" }));
      }
    });
  }

  return (
    <section aria-label="Media search" className="space-y-3">
      <h2 className="text-xl font-semibold">Media search</h2>
      <p>Find PNG screenshots and WAV recordings up to 10 seconds in an approved Library folder.</p>
      <button className="cloak-btn-secondary" disabled={busy} onClick={() => void run(async (g) => {
        if ((await rpc<boolean>("choose_windows_media_pack")) && g === generation.current) say("Offline media pack verified.");
      })}>Choose offline media pack</button>
      <form className="space-y-3" onSubmit={(e) => {
        e.preventDefault();
        void run(async (g) => {
          rank([]); show(null);
          const result = await rpc<{ matches: Hit[]; skipped: number }>("search_windows_media", { folderId, query });
          if (g === generation.current) { rank(result.matches); say(`${result.matches.length} ranked sources. ${result.skipped} skipped.`); }
        });
      }}>
        <label className="block">Media collection
          <select className="cloak-input block w-full" value={folderId} onChange={(e) => choose(e.target.value)}>
            {!folders.length && <option value="">Approve a folder in Library first</option>}
            {folders.map((f) => <option key={f.id} value={f.id}>{f.name}</option>)}
          </select>
        </label>
        <label className="block">Describe the screenshot or sound<input className="cloak-input w-full" value={query} onChange={(e) => edit(e.target.value)} /></label>
        <button type="submit" className="cloak-btn-primary" disabled={busy || !folderId || !query.trim()}>{busy ? "Working…" : "Search media"}</button>
      </form>
      {error && <p role="alert">{error}</p>}{message && <p role="status">{message}</p>}
      {hits.length > 0 && <ol className="space-y-1">{hits.map((hit) => <li key={hit.path}><button className="cloak-btn-secondary" disabled={busy} onClick={() => void preview(hit)}>{hit.path}</button></li>)}</ol>}
      {image && <figure><img src={image.uri} alt={image.name} className="max-h-[400px] max-w-full" /><figcaption>{image.name}</figcaption></figure>}
    </section>
  );
}
