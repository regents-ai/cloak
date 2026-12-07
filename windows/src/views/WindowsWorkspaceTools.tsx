import { useEffect, useMemo, useRef, useState } from "react";
import { AudioWaveform, CircleCheck, Mic } from "lucide-react";
import type { RagFolderDto, VoiceNoteDto, VoiceNoteSource } from "../types/cloak";
import { StatusPill } from "../components/Controls";
import { decodeAudioFileToWav, recordVoice } from "../lib/voiceCapture";
import { cloakIpc, isTauriRuntime } from "../lib/ipc";
import { rpc } from "../lib/rpc";
import { errText } from "../lib/format";
import { useCopyText } from "../lib/hooks";
import { startAnswerModel } from "../lib/answerModel";

const LANGUAGES = ["English", "French", "Spanish", "German", "Italian", "Portuguese"];
const NO_LOCAL_MODEL = "Download a local model in Local Models to summarize offline.";
const shortDate = (iso: string) => new Date(iso).toLocaleString(undefined, { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" });
const formatDuration = (seconds: number) => {
  const total = Math.max(0, Math.round(seconds)), pad = (n: number) => String(n).padStart(2, "0");
  const h = Math.floor(total / 3600), m = Math.floor((total % 3600) / 60);
  return h > 0 ? `${h}:${pad(m)}:${pad(total % 60)}` : `${m}:${pad(total % 60)}`;
};
const wavSeconds = (wav: Uint8Array) => Math.max(0, wav.byteLength - 44) / new DataView(wav.buffer, wav.byteOffset, wav.byteLength).getUint32(28, true);
const formatNoteMarkdown = (note: VoiceNoteDto) => [
  `# ${note.title}`, ...(note.localSummary ? [`## Summary\n${note.localSummary}`] : []),
  ...(note.actionItems.length ? [`## Action Items\n${note.actionItems.map((i) => `- ${i}`).join("\n")}`] : []), `## Transcript\n${note.transcript}`,
].join("\n\n");

function VoiceInbox({ onOpenInChat }: { onOpenInChat?: (text: string) => void }) {
  const [notes, setNotes] = useState<VoiceNoteDto[]>([]), [search, setSearch] = useState(""), [selected, select] = useState("");
  const [recording, setRecording] = useState(false), [transcribing, setTranscribing] = useState(false);
  const [summarizing, setSummarizing] = useState<ReadonlySet<string>>(new Set());
  const [ready, setReady] = useState<boolean | null>(null), [status, setStatus] = useState(""), [error, setError] = useState("");
  const stop = useRef<((keep: boolean) => void) | null>(null), alive = useRef(true), input = useRef<HTMLInputElement>(null);
  const { copiedKey, copy } = useCopyText();

  const fail = (e: unknown) => { if (alive.current) setError(errText(e)); };
  const begin = () => { setError(""); setStatus(""); };
  const checkReady = () => Promise.all([cloakIpc.getProviderCredentialsStatus(), cloakIpc.listGgufCatalog()]).then(
    ([creds, catalog]) => { if (alive.current) setReady(creds.activeLocalServerUrl !== null || catalog.models.some((m) => m.installed)); }, fail,
  );

  useEffect(() => {
    alive.current = true;
    cloakIpc.listVoiceNotes().then((rows) => { if (alive.current) { setNotes(rows); select(rows[0]?.id ?? ""); } }, fail);
    void checkReady();
    return () => { alive.current = false; stop.current?.(false); };
  }, []);

  const filteredNotes = useMemo(() => {
    const terms = search.trim().toLowerCase().split(/\s+/).filter(Boolean);
    return !terms.length ? notes : notes.filter((n) => {
      const hay = [n.title, n.transcript, n.localSummary ?? "", ...n.actionItems].join("\n").toLowerCase();
      return terms.every((t) => hay.includes(t));
    });
  }, [notes, search]);
  const active = filteredNotes.find((n) => n.id === selected) ?? filteredNotes[0];
  const activeSummarizing = active ? summarizing.has(active.id) : false;

  async function saveNote(audio: () => Promise<Uint8Array>, title: string, source: VoiceNoteSource, saved: string) {
    begin(); setTranscribing(true);
    try {
      const wav = await audio();
      const note = await cloakIpc.saveVoiceTranscript({ id: crypto.randomUUID(), title, durationSeconds: wavSeconds(wav), source, transcript: await cloakIpc.transcribeVoiceWav(wav) });
      if (alive.current) { setNotes((prev) => [note, ...prev]); select(note.id); setSearch(""); setStatus(saved); }
    } catch (e) { fail(e); } finally { if (alive.current) setTranscribing(false); }
  }
  async function toggleRecording() {
    if (recording) return stop.current?.(true);
    begin();
    try {
      const stopper = await recordVoice(
        (wav) => {
          stop.current = null; if (!alive.current) return; setRecording(false);
          const when = new Date().toLocaleString(undefined, { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit", hourCycle: "h23" });
          void saveNote(async () => wav, `Voice Note · ${when}`, "liveMic", "Saved offline voice note locally.");
        },
        (e) => { stop.current = null; if (!alive.current) return; setRecording(false); if (e) setError(e); },
      );
      if (!alive.current) return stopper(false);
      stop.current = stopper; setRecording(true);
    } catch (e) { fail(e); }
  }
  async function summarize(id: string) {
    begin(); setSummarizing((prev) => new Set(prev).add(id));
    try {
      await startAnswerModel();
      const note = await cloakIpc.summarizeVoiceNote(id);
      if (alive.current) { setNotes((prev) => prev.map((n) => (n.id === note.id ? note : n))); setStatus(`Summarized locally with ${note.modelUsed}.`); }
    } catch (e) { fail(e); }
    finally { if (alive.current) { setSummarizing((prev) => { const next = new Set(prev); next.delete(id); return next; }); void checkReady(); } }
  }

  return (
    <section aria-label="Voice Inbox" className="space-y-4">
      <h2 className="text-xl font-semibold">Voice Inbox</h2>
      <div className="flex flex-wrap gap-2">
        <button className={recording ? "cloak-btn-danger" : "cloak-btn-secondary"} disabled={transcribing} onClick={() => void toggleRecording()}>{recording ? "Stop & Save Note" : "Record Offline Voice Note"}</button>
        <button className="cloak-btn-secondary" disabled={recording || transcribing} onClick={() => input.current?.click()}>Import Audio / Video</button>
        <input ref={input} type="file" accept=".wav,.mp3,.m4a,.ogg,.webm,.mp4,.mov,audio/*,video/*" hidden aria-label="Audio or video recording" onChange={(e) => {
          const file = e.target.files?.[0]; e.target.value = "";
          if (!file) return;
          if (file.size > 64 * 1024 * 1024) return setError("Choose an audio or video file under 64 MB.");
          const dot = file.name.lastIndexOf("."), title = dot > 0 ? file.name.slice(0, dot) : file.name;
          void saveNote(() => decodeAudioFileToWav(file), title, "importedAudio", `Transcribed "${title}" offline on this PC.`);
        }} />
      </div>
      <p role={error ? "alert" : "status"} className={`h-10 overflow-y-auto text-[12.5px] ${error ? "text-warn" : "text-sec"}`}>{error || (transcribing ? "Transcribing offline on this PC…" : status)}</p>
      {notes.length > 0 && (
        <div className="space-y-2">
          <label className="block space-y-1"><span>Search notes</span><input type="search" className="cloak-input w-full" value={search} onChange={(e) => setSearch(e.target.value)} placeholder="Search transcripts, summaries, and action items…" /></label>
          {!filteredNotes.length ? <p className="text-[12.5px] text-sec">No voice notes match "{search.trim()}".</p> : (
            <label className="block space-y-1"><span>Voice note ({filteredNotes.length})</span>
              <select className="cloak-input w-full" value={active?.id ?? ""} onChange={(e) => select(e.target.value)}>
                {filteredNotes.map((n) => <option value={n.id} key={n.id}>{n.title} · {shortDate(n.created)}</option>)}
              </select>
            </label>
          )}
        </div>
      )}
      {active && (
        <article aria-label={active.title} className="cloak-card space-y-3 p-5">
          <header className="flex items-center gap-3">
            {active.source === "liveMic" ? <Mic size={18} aria-hidden className="shrink-0 text-sec" /> : <AudioWaveform size={18} aria-hidden className="shrink-0 text-sec" />}
            <div className="min-w-0">
              <h3 className="truncate font-semibold">{active.title}</h3>
              <p className="truncate text-[12px] tabular-nums text-sec">{[shortDate(active.created), active.source === "liveMic" ? "Live Mic" : "Imported Audio", active.durationSeconds > 0 ? formatDuration(active.durationSeconds) : null].filter(Boolean).join(" · ")}</p>
            </div>
          </header>
          <div className="flex flex-wrap items-center gap-2">
            <button type="button" className="cloak-btn-primary min-w-[164px]" disabled={activeSummarizing || ready === false} title={ready === false ? NO_LOCAL_MODEL : "Generate a summary and action items on this PC."} onClick={() => void summarize(active.id)}>
              {activeSummarizing ? "Summarizing…" : active.localSummary === null ? "Summarize Locally" : "Re-summarize"}
            </button>
            {onOpenInChat && <button type="button" className="cloak-btn-secondary" onClick={() => onOpenInChat(`Here is my offline voice note transcript ("${active.title}"):\n\n${active.transcript}\n\n`)}>Open in Chat</button>}
            <button type="button" className="cloak-btn-secondary min-w-[140px]" onClick={() => void copy(formatNoteMarkdown(active), "markdown", active.id)}>{copiedKey === active.id ? "Copied" : "Copy Markdown"}</button>
            <button type="button" className="cloak-btn-danger" onClick={async () => { const id = active.id; begin(); try { await cloakIpc.deleteVoiceNote(id); if (alive.current) setNotes((prev) => prev.filter((n) => n.id !== id)); } catch (e) { fail(e); } }}>Delete</button>
          </div>
          <p className="h-5 truncate text-[12.5px] text-sec">{activeSummarizing ? "Summarizing locally on this PC…" : ready === false ? NO_LOCAL_MODEL : ""}</p>
          <section aria-label="Local Summary" className="h-48 space-y-2 overflow-y-auto rounded-lg border border-hairline bg-subtle p-3">
            {active.localSummary ? (
              <>
                <div className="flex min-w-0 items-center gap-2"><StatusPill tone="green">Local Summary</StatusPill>{active.modelUsed && <span className="truncate text-[12px] text-sec">· {active.modelUsed}</span>}</div>
                <p className="whitespace-pre-wrap break-words text-sm">{active.localSummary}</p>
                {active.actionItems.length > 0 && (
                  <>
                    <h4 className="pt-1 text-[12.5px] font-semibold">Action Items</h4>
                    <ul className="space-y-1">{active.actionItems.map((item, i) => <li key={i} className="flex items-start gap-2 text-[13px]"><CircleCheck size={14} aria-hidden className="mt-0.5 shrink-0 text-sec" /><span className="break-words">{item}</span></li>)}</ul>
                  </>
                )}
              </>
            ) : <p className="text-sm text-muted">No summary yet.</p>}
          </section>
          <section aria-label="Transcript" className="space-y-1">
            <h4 className="text-[12.5px] font-semibold">Transcript</h4>
            <p className="h-32 overflow-y-auto whitespace-pre-wrap break-words rounded-lg border border-hairline p-3 text-[13px]">{active.transcript}</p>
          </section>
        </article>
      )}
    </section>
  );
}

function Translate() {
  const [from, setFrom] = useState("English"), [to, setTo] = useState("French"), [text, edit] = useState("");
  const [result, show] = useState(""), [error, fail] = useState(""), [busy, wait] = useState(false);
  return (
    <section aria-label="Offline translation" className="space-y-3">
      <h2 className="text-xl font-semibold">Offline translation</h2>
      <p>Uses the instruction model running in Local Models.</p>
      <div className="flex gap-3">
        {(["From", "To"] as const).map((k) => (
          <label key={k}>{k}
            <select className="cloak-input block" disabled={busy} value={k === "From" ? from : to} onChange={(e) => { (k === "From" ? setFrom : setTo)(e.target.value); show(""); fail(""); }}>
              {LANGUAGES.map((l) => <option key={l}>{l}</option>)}
            </select>
          </label>
        ))}
      </div>
      <label className="block"><span>Text to translate</span><textarea className="cloak-input w-full" rows={4} disabled={busy} value={text} onChange={(e) => { edit(e.target.value); show(""); fail(""); }} /></label>
      <button className="cloak-btn-primary" disabled={busy || !text.trim() || from === to} onClick={async () => {
        wait(true); show(""); fail("");
        try { show(isTauriRuntime() ? await rpc<string>("translate_workspace_text", { text, from, to }) : `[${from} → ${to} preview] ${text}`); }
        catch (e) { fail(errText(e)); } finally { wait(false); }
      }}>{busy ? "Translating…" : "Translate offline"}</button>
      {result && <section aria-label="Translation" className="whitespace-pre-wrap rounded border p-3">{result}</section>}
      {error && <p role="alert">{error}</p>}
    </section>
  );
}

function MediaSearch({ folders }: { folders: RagFolderDto[] }) {
  type Hit = { path: string; digest: string; score: number };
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
    try { await action(g); } catch (e) { if (g === generation.current) fail(errText(e)); } finally { if (g === generation.current) wait(false); }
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
      <button className="cloak-btn-secondary" disabled={busy} onClick={() => void run(async (g) => { if ((await rpc<boolean>("choose_windows_media_pack")) && g === generation.current) say("Offline media pack verified."); })}>Choose offline media pack</button>
      <form className="space-y-3" onSubmit={(e) => {
        e.preventDefault();
        void run(async (g) => { rank([]); show(null); const r = await rpc<{ matches: Hit[]; skipped: number }>("search_windows_media", { folderId, query }); if (g === generation.current) { rank(r.matches); say(`${r.matches.length} ranked sources. ${r.skipped} skipped.`); } });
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

export default function WindowsWorkspaceTools({ folders, onOpenInChat }: { folders: RagFolderDto[]; onOpenInChat?: (text: string) => void }) {
  const tabs = ["Voice Inbox", "Translate", "Media Search"] as const;
  const [current, select] = useState<(typeof tabs)[number]>("Voice Inbox");
  return (
    <div className="mx-auto max-w-[820px] space-y-5 pb-8">
      <h1 className="text-2xl font-semibold">Workspace tools</h1>
      <nav aria-label="Workspace tools" className="flex flex-wrap gap-2">
        {tabs.map((tab) => <button key={tab} className={current === tab ? "cloak-btn-primary" : "cloak-btn-secondary"} aria-pressed={current === tab} onClick={() => select(tab)}>{tab}</button>)}
      </nav>
      {current === "Voice Inbox" ? <VoiceInbox onOpenInChat={onOpenInChat} /> : current === "Translate" ? <Translate /> : <MediaSearch folders={folders} />}
    </div>
  );
}
