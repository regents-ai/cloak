import { useEffect, useMemo, useRef, useState } from "react";
import { AudioWaveform, CircleCheck, Image as ImageIcon, Mic } from "lucide-react";
import type { RagFolderDto, VoiceNoteDto, VoiceNoteSource } from "../types/cloak";
import { StatusPill } from "../components/Controls";
import { CopyButton, FormRow, ShowMoreFooter, SubtlePanel } from "../components/primitives";
import type { CloakPlatform } from "../lib/platform";
import { decodeAudioFileToWav, recordVoice } from "../lib/voiceCapture";
import { cloakIpc, isTauriRuntime, plural } from "../lib/ipc";
import { rpc } from "../lib/rpc";
import { errText, formatDateTime, formatInt } from "../lib/format";
import { useAsyncAction, useKeyedAsync } from "../lib/hooks";
import { startAnswerModel } from "../lib/answerModel";

const LANGUAGES = ["English", "French", "Spanish", "German", "Italian", "Portuguese"];
const NO_LOCAL_MODEL = "Download a local model in Local Models to summarize offline.";
const shortDate = (iso: string) => formatDateTime(iso, { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" });
const formatDuration = (s: number) => { const t = Math.max(0, Math.round(s)), p = (n: number) => String(n).padStart(2, "0"), h = Math.floor(t / 3600), m = Math.floor((t % 3600) / 60); return h > 0 ? `${h}:${p(m)}:${p(t % 60)}` : `${m}:${p(t % 60)}`; };
const wavSeconds = (wav: Uint8Array) => Math.max(0, wav.byteLength - 44) / new DataView(wav.buffer, wav.byteOffset, wav.byteLength).getUint32(28, true);
const formatNoteMd = (n: VoiceNoteDto) => [`# ${n.title}`, ...(n.localSummary ? [`## Summary\n${n.localSummary}`] : []), ...(n.actionItems.length ? [`## Action Items\n${n.actionItems.map((i) => `- ${i}`).join("\n")}`] : []), `## Transcript\n${n.transcript}`].join("\n\n");

function VoiceInbox({ onOpenInChat }: { onOpenInChat?: (text: string) => void }) {
  const [notes, setNotes] = useState<VoiceNoteDto[]>([]), [search, setSearch] = useState(""), [selected, select] = useState(""), [noteLimit, setNoteLimit] = useState(50);
  const [recording, setRecording] = useState(false), [ready, setReady] = useState<boolean | null>(null), [status, setStatus] = useState("");
  const stop = useRef<((keep: boolean) => void) | null>(null), startingRecRef = useRef(false), input = useRef<HTMLInputElement>(null), op = useKeyedAsync();

  const checkReady = () => Promise.all([cloakIpc.getProviderCredentialsStatus(), cloakIpc.listGgufCatalog()]).then(([c, cat]) => setReady(c.activeLocalServerUrl !== null || cat.models.some((m) => m.installed)), (e) => op.setError(errText(e)));
  useEffect(() => { void cloakIpc.listVoiceNotes().then((rows) => { setNotes(rows); select(rows[0]?.id ?? ""); }, (e) => op.setError(errText(e))); void checkReady(); return () => { stop.current?.(false); }; }, []);

  const filtered = useMemo(() => { const terms = search.trim().toLowerCase().split(/\s+/).filter(Boolean); return !terms.length ? notes : notes.filter((n) => terms.every((t) => [n.title, n.transcript, n.localSummary ?? "", ...n.actionItems].join("\n").toLowerCase().includes(t))); }, [notes, search]);
  const active = filtered.find((n) => n.id === selected) ?? filtered[0], transcribing = op.isBusy("transcribe"), summarizing = Boolean(active && op.isBusy(`sum:${active.id}`)), deleting = Boolean(active && op.isBusy(`del:${active.id}`));

  const saveNote = (audio: () => Promise<Uint8Array>, title: string, source: VoiceNoteSource, saved: string) => {
    setStatus("");
    void op.run("transcribe", async () => { const wav = await audio(), note = await cloakIpc.saveVoiceTranscript({ id: crypto.randomUUID(), title, durationSeconds: wavSeconds(wav), source, transcript: await cloakIpc.transcribeVoiceWav(wav) }); setNotes((p) => [note, ...p]); select(note.id); setSearch(""); setStatus(saved); });
  };
  async function toggleRec() {
    if (recording) return stop.current?.(true);
    if (startingRecRef.current) return;
    startingRecRef.current = true; op.clearError(); setStatus("");
    try {
      stop.current = await recordVoice((wav) => { stop.current = null; setRecording(false); const when = formatDateTime(Date.now(), { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit", hourCycle: "h23" }); saveNote(async () => wav, `Voice Note · ${when}`, "liveMic", "Saved offline voice note locally."); }, (e) => { stop.current = null; setRecording(false); if (e) op.setError(e); });
      setRecording(true);
    } catch (e) { op.setError(errText(e)); }
    finally { startingRecRef.current = false; }
  }

  return (
    <section aria-label="Voice Inbox" className="space-y-4">
      <h2 className="text-xl font-semibold">Voice Inbox</h2>
      <div className="flex flex-wrap gap-2">
        <button className={recording ? "cloak-btn-danger" : "cloak-btn-secondary"} disabled={transcribing} onClick={() => void toggleRec()}>{recording ? "Stop & Save Note" : "Record Offline Voice Note"}</button>
        <button className="cloak-btn-secondary" disabled={recording || transcribing} onClick={() => input.current?.click()}>Import Audio / Video</button>
        <input ref={input} type="file" accept=".wav,.mp3,.m4a,.ogg,.webm,.mp4,.mov,audio/*,video/*" hidden aria-label="Audio or video recording" onChange={(e) => { const f = e.target.files?.[0]; e.target.value = ""; if (!f) return; if (f.size > 64 * 1024 * 1024) return op.setError("Choose an audio or video file under 64 MB."); const dot = f.name.lastIndexOf("."), title = dot > 0 ? f.name.slice(0, dot) : f.name; saveNote(() => decodeAudioFileToWav(f), title, "importedAudio", `Transcribed "${title}" offline on this PC.`); }} />
      </div>
      <p role={op.error ? "alert" : "status"} className={`min-h-10 overflow-y-auto text-[12.5px] ${op.error ? "text-warn" : "text-sec"}`}>{op.error || (transcribing ? "Transcribing offline on this PC…" : status)}</p>
      {notes.length > 0 && (
        <div className="space-y-2">
          <FormRow label="Search notes" htmlFor="voice-search"><input id="voice-search" type="search" className="cloak-input w-full" value={search} onChange={(e) => { setSearch(e.target.value); setNoteLimit(50); }} placeholder="Search transcripts, summaries, and action items…" /></FormRow>
          {!filtered.length ? <p className="text-[12.5px] text-sec">No voice notes match "{search.trim()}".</p> : (
            <>
              <FormRow label={`Voice note (${formatInt(filtered.length)})`} htmlFor="voice-select"><select id="voice-select" className="cloak-input w-full" value={active?.id ?? ""} onChange={(e) => select(e.target.value)}>{filtered.slice(0, noteLimit).map((n) => <option value={n.id} key={n.id}>{n.title} · {shortDate(n.created)}</option>)}</select></FormRow>
              <ShowMoreFooter shown={Math.min(noteLimit, filtered.length)} total={filtered.length} onMore={() => setNoteLimit((n) => n + 50)} />
            </>
          )}
        </div>
      )}
      {active && (
        <article aria-label={active.title} className="cloak-card space-y-3 p-5">
          <header className="flex items-center gap-3">{active.source === "liveMic" ? <Mic size={18} aria-hidden className="shrink-0 text-sec" /> : <AudioWaveform size={18} aria-hidden className="shrink-0 text-sec" />}<div className="min-w-0"><h3 className="truncate font-semibold" title={active.title}>{active.title}</h3><p className="truncate text-[12px] tabular-nums text-sec">{[shortDate(active.created), active.source === "liveMic" ? "Live Mic" : "Imported Audio", active.durationSeconds > 0 && formatDuration(active.durationSeconds)].filter(Boolean).join(" · ")}</p></div></header>
          <div className="flex flex-wrap items-center gap-2">
            <button type="button" className="cloak-btn-primary min-w-[164px]" disabled={summarizing || ready === false} title={ready === false ? NO_LOCAL_MODEL : "Generate a summary and action items on this PC."} onClick={() => { setStatus(""); void op.run(`sum:${active.id}`, async () => { try { await startAnswerModel(); const note = await cloakIpc.summarizeVoiceNote(active.id); setNotes((p) => p.map((n) => (n.id === note.id ? note : n))); setStatus(`Summarized locally with ${note.modelUsed}.`); } finally { void checkReady(); } }); }}>{summarizing ? "Summarizing…" : active.localSummary === null ? "Summarize Locally" : "Re-summarize"}</button>
            {onOpenInChat && <button type="button" className="cloak-btn-secondary" onClick={() => onOpenInChat(`Here is my offline voice note transcript ("${active.title}"):\n\n${active.transcript}\n\n`)}>Open in Chat</button>}
            <CopyButton value={formatNoteMd(active)} label="Copy Markdown" className="cloak-btn-secondary min-w-[140px] justify-center" />
            <button type="button" className="cloak-btn-danger" disabled={deleting || summarizing} onClick={() => void op.run(`del:${active.id}`, async () => { await cloakIpc.deleteVoiceNote(active.id); setNotes((p) => p.filter((n) => n.id !== active.id)); })}>{deleting ? "Deleting…" : "Delete"}</button>
          </div>
          <p className="min-h-5 truncate text-[12.5px] text-sec">{summarizing ? "Summarizing locally on this PC…" : ready === false ? NO_LOCAL_MODEL : ""}</p>
          <section aria-label="Local Summary" className="h-48 space-y-2 overflow-y-auto rounded-lg border border-hairline bg-subtle p-3">
            {active.localSummary ? (
              <>
                <div className="flex min-w-0 items-center gap-2"><StatusPill tone="green">Local Summary</StatusPill>{active.modelUsed && <span className="truncate text-[12px] text-sec" title={active.modelUsed}>· {active.modelUsed}</span>}</div>
                <p className="whitespace-pre-wrap break-words text-sm">{active.localSummary}</p>
                {active.actionItems.length > 0 && (<><h4 className="pt-1 text-[12.5px] font-semibold">Action Items</h4><ul className="space-y-1">{active.actionItems.map((i, k) => <li key={k} className="flex items-start gap-2 text-[13px]"><CircleCheck size={14} aria-hidden className="mt-0.5 shrink-0 text-sec" /><span className="break-words">{i}</span></li>)}</ul></>)}
              </>
            ) : <p className="text-sm text-muted">No summary yet.</p>}
          </section>
          <section aria-label="Transcript" className="space-y-1"><h4 className="text-[12.5px] font-semibold">Transcript</h4><p className="h-32 overflow-y-auto whitespace-pre-wrap break-words rounded-lg border border-hairline p-3 text-[13px]">{active.transcript}</p></section>
        </article>
      )}
    </section>
  );
}

function Translate() {
  const [from, setFrom] = useState("English"), [to, setTo] = useState("French"), [text, edit] = useState(""), [result, show] = useState("");
  const act = useAsyncAction(async () => { show(""); show(isTauriRuntime() ? await rpc<string>("translate_workspace_text", { text, from, to }) : `[${from} → ${to} preview] ${text}`); });
  return (
    <section aria-label="Offline translation" className="space-y-3">
      <h2 className="text-xl font-semibold">Offline translation</h2>
      <p><bdi>Uses the instruction model running in Local Models.</bdi></p>
      <div className="flex flex-wrap gap-3">{(["From", "To"] as const).map((k) => <FormRow key={k} label={k} htmlFor={`tr-${k}`}><select id={`tr-${k}`} className="cloak-input block" disabled={act.busy} value={k === "From" ? from : to} onChange={(e) => { (k === "From" ? setFrom : setTo)(e.target.value); show(""); act.clearError(); }}>{LANGUAGES.map((l) => <option key={l}>{l}</option>)}</select></FormRow>)}</div>
      <FormRow label="Text to translate" htmlFor="tr-text"><textarea id="tr-text" dir="auto" className="cloak-input w-full" rows={4} disabled={act.busy} value={text} onChange={(e) => { edit(e.target.value); show(""); act.clearError(); }} /></FormRow>
      <button dir="auto" className="cloak-btn-primary" disabled={act.busy || !text.trim() || from === to} onClick={() => void act.run()}>{act.busy ? "Translating…" : "Translate offline"}</button>
      {result && <section aria-label="Translation" dir="auto" className="whitespace-pre-wrap [unicode-bidi:plaintext] [overflow-wrap:anywhere] rounded border p-3">{result}</section>}
      {act.error && <p role="alert"><bdi>{act.error}</bdi></p>}
    </section>
  );
}

function MediaSearch({ folders }: { folders: RagFolderDto[] }) {
  type Hit = { path: string; digest: string; score: number };
  const [choice, choose] = useState(""), [query, edit] = useState(""), [message, say] = useState(""), [hits, rank] = useState<Hit[]>([]), [image, show] = useState<{ name: string; uri: string } | null>(null), [failedUri, setFailedUri] = useState<string | null>(null);
  const folderId = folders.find((f) => f.id === choice)?.id ?? folders[0]?.id ?? "", gen = useRef(0), audio = useRef<AudioContext | null>(null);
  const act = useAsyncAction(async (fn: (g: number) => Promise<void>) => { const g = gen.current; say(""); await fn(g); });
  useEffect(() => { gen.current++; rank([]); show(null); act.clearError(); say(""); return () => { gen.current++; void audio.current?.close().catch(() => {}); audio.current = null; }; }, [folderId]);

  const preview = (hit: Hit) => void act.run(async (g) => {
    show(null); await audio.current?.close().catch(() => {}); audio.current = null;
    const res = await rpc<ArrayBuffer | number[]>("open_windows_media", { folderId, path: hit.path, expected: hit.digest }); if (g !== gen.current) return;
    const data = Array.isArray(res) ? Uint8Array.from(res).buffer : res;
    if (hit.path.toLowerCase().endsWith(".wav")) {
      const ctx = new AudioContext(); audio.current = ctx; const wav = await ctx.decodeAudioData(data); if (g !== gen.current || ctx.state === "closed") return;
      const player = ctx.createBufferSource(); player.buffer = wav; player.connect(ctx.destination); await ctx.resume(); player.start(); say(`Playing ${hit.path}`);
    } else { const r = new FileReader(); r.onload = () => { if (g === gen.current && typeof r.result === "string") show({ name: hit.path, uri: r.result }); }; r.readAsDataURL(new Blob([data], { type: "image/png" })); }
  });

  return (
    <section aria-label="Media search" className="space-y-3">
      <h2 className="text-xl font-semibold">Media search</h2><p>Find PNG screenshots and WAV recordings up to 10 seconds in an approved Library folder.</p>
      <button className="cloak-btn-secondary" disabled={act.busy} onClick={() => void act.run(async (g) => { if ((await rpc<boolean>("choose_windows_media_pack")) && g === gen.current) say("Offline media pack verified."); })}>Choose offline media pack</button>
      <form className="space-y-3" onSubmit={(e) => { e.preventDefault(); void act.run(async (g) => { rank([]); show(null); const r = await rpc<{ matches: Hit[]; skipped: number }>("search_windows_media", { folderId, query }); if (g === gen.current) { rank(r.matches); say(`${plural(r.matches.length, "ranked source", "ranked sources")}. ${formatInt(r.skipped)} skipped.`); } }); }}>
        <FormRow label="Media collection" htmlFor="media-folder"><select id="media-folder" className="cloak-input block w-full" value={folderId} onChange={(e) => choose(e.target.value)}>{!folders.length && <option value="">Approve a folder in Library first</option>}{folders.map((f) => <option key={f.id} value={f.id}>{f.name}</option>)}</select></FormRow>
        <FormRow label="Describe the screenshot or sound" htmlFor="media-query"><input id="media-query" className="cloak-input w-full" value={query} onChange={(e) => edit(e.target.value)} /></FormRow>
        <button type="submit" className="cloak-btn-primary" disabled={act.busy || !folderId || !query.trim()}>{act.busy ? "Working…" : "Search media"}</button>
      </form>
      {act.error && <p role="alert">{act.error}</p>}{message && <p role="status">{message}</p>}
      {hits.length > 0 && <ol className="space-y-1">{hits.map((h) => <li key={h.path}><button className="cloak-btn-secondary max-w-full text-left [overflow-wrap:anywhere]" disabled={act.busy} onClick={() => preview(h)}>{h.path}</button></li>)}</ol>}
      {image && (
        <figure className="space-y-1.5">
          {failedUri === image.uri ? (
            <div className="flex items-center gap-2 rounded-[8px] border border-hairline bg-subtle px-3 py-4 text-[12.5px] text-sec"><ImageIcon aria-hidden="true" className="h-4 w-4 shrink-0 text-muted" /><span className="[overflow-wrap:anywhere]">{image.name} (preview unavailable)</span></div>
          ) : (
            <img src={image.uri} alt={image.name} onError={() => setFailedUri(image.uri)} className="max-h-[400px] max-w-full" />
          )}
          <figcaption className="text-[12px] text-sec [overflow-wrap:anywhere]">{image.name}</figcaption>
        </figure>
      )}
    </section>
  );
}

export default function WindowsWorkspaceTools({ platform = "windows", folders, onOpenInChat }: { platform?: CloakPlatform; folders: RagFolderDto[]; onOpenInChat?: (text: string) => void }) {
  const isWindows = platform === "windows", tabs = ["Voice Inbox", "Translate", "Media Search"] as const, [current, select] = useState<(typeof tabs)[number]>(isWindows ? "Voice Inbox" : "Translate");
  if (!isWindows) {
    return (
      <div className="mx-auto max-w-[820px] space-y-5 pb-8">
        <h1 className="text-2xl font-semibold">Workspace tools</h1>
        <SubtlePanel className="text-[12.5px] text-sec">Voice Inbox transcription and offline Media Search require Windows and are not available on Linux.</SubtlePanel>
        <Translate />
      </div>
    );
  }
  return (
    <div className="mx-auto max-w-[820px] space-y-5 pb-8">
      <h1 className="text-2xl font-semibold">Workspace tools</h1>
      <nav aria-label="Workspace tools" className="flex flex-wrap gap-2">{tabs.map((tab) => <button key={tab} className={current === tab ? "cloak-btn-primary" : "cloak-btn-secondary"} aria-pressed={current === tab} onClick={() => select(tab)}>{tab}</button>)}</nav>
      {current === "Voice Inbox" ? <VoiceInbox onOpenInChat={onOpenInChat} /> : current === "Translate" ? <Translate /> : <MediaSearch folders={folders} />}
    </div>
  );
}
