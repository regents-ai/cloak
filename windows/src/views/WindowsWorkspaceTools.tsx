import { useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { AudioWaveform, CircleCheck, Mic } from "lucide-react";
import type { RagFolderDto, VoiceNoteDto, VoiceNoteSource } from "../types/cloak";
import { StatusPill } from "../components/Controls";
import { decodeAudioFileToWav, recordVoice } from "../lib/voiceCapture";
import { cloakIpc, isTauriRuntime } from "../lib/ipc";
import WindowsMediaSearch from "./WindowsMediaSearch";

const languages = ["English", "French", "Spanish", "German", "Italian", "Portuguese"];
const NO_LOCAL_MODEL = "Download a local model in Local Models to summarize offline.";

/** The Mac's `VoiceNote.formattedDuration`. */
function formatDuration(seconds: number): string {
  const total = Math.max(0, Math.round(seconds));
  const pad = (n: number) => String(n).padStart(2, "0");
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  return hours > 0
    ? `${hours}:${pad(minutes)}:${pad(total % 60)}`
    : `${minutes}:${pad(total % 60)}`;
}

const shortDate = (iso: string) =>
  new Date(iso).toLocaleString(undefined, {
    month: "short",
    day: "numeric",
    hour: "numeric",
    minute: "2-digit",
  });

/** How long the 16 kHz recording plays, from its 44-byte header. */
function wavSeconds(wav: Uint8Array): number {
  const byteRate = new DataView(wav.buffer, wav.byteOffset, wav.byteLength).getUint32(28, true);
  return Math.max(0, wav.byteLength - 44) / byteRate;
}

/** The Mac's `copyNote`. */
function formatNoteMarkdown(note: VoiceNoteDto): string {
  const sections = [`# ${note.title}`];
  if (note.localSummary) sections.push(`## Summary\n${note.localSummary}`);
  if (note.actionItems.length > 0) {
    sections.push(`## Action Items\n${note.actionItems.map((item) => `- ${item}`).join("\n")}`);
  }
  sections.push(`## Transcript\n${note.transcript}`);
  return sections.join("\n\n");
}

function VoiceInbox({ onOpenInChat }: { onOpenInChat?: (text: string) => void }) {
  const [notes, setNotes] = useState<VoiceNoteDto[]>([]);
  const [search, setSearch] = useState("");
  const [selected, select] = useState("");
  const [recording, setRecording] = useState(false);
  const [transcribing, setTranscribing] = useState(false);
  const [summarizing, setSummarizing] = useState<ReadonlySet<string>>(new Set());
  const [ready, setReady] = useState<boolean | null>(null);
  const [copied, setCopied] = useState(false);
  const [status, setStatus] = useState("");
  const [error, setError] = useState("");
  const stop = useRef<((keep: boolean) => void) | null>(null);
  const alive = useRef(true);
  // One start serves every Summarize pressed while the model is still starting.
  const modelStart = useRef<Promise<unknown> | null>(null);
  const input = useRef<HTMLInputElement>(null);

  const fail = (e: unknown) => {
    if (alive.current) setError(e instanceof Error ? e.message : String(e));
  };
  const begin = () => {
    setError("");
    setStatus("");
  };
  // Summaries come from the model Chat's Local AI would answer with, or from a downloaded
  // model that Summarize starts.
  const checkReady = () =>
    Promise.all([cloakIpc.getProviderCredentialsStatus(), cloakIpc.listGgufCatalog()]).then(
      ([credentials, catalog]) => {
        if (alive.current) {
          setReady(
            credentials.activeLocalServerUrl !== null || catalog.models.some((m) => m.installed)
          );
        }
      },
      fail
    );

  useEffect(() => {
    alive.current = true;
    cloakIpc.listVoiceNotes().then((rows) => {
      if (alive.current) {
        setNotes(rows);
        select(rows[0]?.id ?? "");
      }
    }, fail);
    void checkReady();
    return () => {
      alive.current = false;
      stop.current?.(false);
    };
  }, []);

  const filteredNotes = useMemo(() => {
    const terms = search.trim().toLowerCase().split(/\s+/).filter(Boolean);
    if (terms.length === 0) return notes;
    return notes.filter((n) => {
      const hay = [n.title, n.transcript, n.localSummary ?? "", ...n.actionItems]
        .join("\n")
        .toLowerCase();
      return terms.every((t) => hay.includes(t));
    });
  }, [notes, search]);

  const active = filteredNotes.find((n) => n.id === selected) ?? filteredNotes[0];
  const activeSummarizing = active ? summarizing.has(active.id) : false;

  /** Transcribes on this PC and saves the note at once, as the Mac does. */
  async function saveNote(
    audio: () => Promise<Uint8Array>,
    title: string,
    source: VoiceNoteSource,
    saved: string
  ) {
    begin();
    setTranscribing(true);
    try {
      const wav = await audio();
      const transcript = await cloakIpc.transcribeVoiceWav(wav);
      const note = await cloakIpc.saveVoiceTranscript({
        id: crypto.randomUUID(),
        title,
        durationSeconds: wavSeconds(wav),
        source,
        transcript,
      });
      if (!alive.current) return;
      setNotes((previous) => [note, ...previous]);
      select(note.id);
      setSearch("");
      setStatus(saved);
    } catch (e) {
      fail(e);
    } finally {
      if (alive.current) setTranscribing(false);
    }
  }

  async function toggleRecording() {
    if (recording) {
      stop.current?.(true);
      return;
    }
    begin();
    try {
      const stopper = await recordVoice(
        (wav) => {
          stop.current = null;
          if (!alive.current) return;
          setRecording(false);
          const when = new Date().toLocaleString(undefined, {
            month: "short",
            day: "numeric",
            hour: "2-digit",
            minute: "2-digit",
            hourCycle: "h23",
          });
          void saveNote(
            async () => wav,
            `Voice Note · ${when}`,
            "liveMic",
            "Saved offline voice note locally."
          );
        },
        (e) => {
          stop.current = null;
          if (!alive.current) return;
          setRecording(false);
          if (e) setError(e);
        }
      );
      if (!alive.current) {
        stopper(false);
        return;
      }
      stop.current = stopper;
      setRecording(true);
    } catch (e) {
      fail(e);
    }
  }

  /** The Mac's `summarizeNote`: when the built-in model isn't running, the chosen answer
   *  model starts first, or else the first downloaded one, as Start in Local Models does.
   *  A server the person chose answers as it is and is never replaced. */
  async function summarize(id: string) {
    begin();
    setSummarizing((previous) => new Set(previous).add(id));
    try {
      const [managed, catalog, state] = await Promise.all([
        cloakIpc.getManagedLlamaStatus(),
        cloakIpc.listGgufCatalog(),
        cloakIpc.getAppState(),
      ]);
      const installed = catalog.models.filter((m) => m.installed);
      const model = installed.find((m) => m.name === state.defaultModel) ?? installed[0];
      if (state.localServerUrl === null && !managed.running && model) {
        modelStart.current ??= cloakIpc.startManagedLlama(model.id).finally(() => {
          modelStart.current = null;
        });
        await modelStart.current;
      }
      const note = await cloakIpc.summarizeVoiceNote(id);
      if (!alive.current) return;
      setNotes((previous) => previous.map((n) => (n.id === note.id ? note : n)));
      setStatus(`Summarized locally with ${note.modelUsed}.`);
    } catch (e) {
      fail(e);
    } finally {
      if (alive.current) {
        setSummarizing((previous) => {
          const next = new Set(previous);
          next.delete(id);
          return next;
        });
        void checkReady();
      }
    }
  }

  const handleCopyMarkdown = async () => {
    if (!active) return;
    try {
      await navigator.clipboard.writeText(formatNoteMarkdown(active));
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1500);
    } catch (e) {
      fail(e);
    }
  };

  const handleDelete = async () => {
    if (!active) return;
    const id = active.id;
    begin();
    try {
      await cloakIpc.deleteVoiceNote(id);
      if (alive.current) setNotes((previous) => previous.filter((n) => n.id !== id));
    } catch (e) {
      fail(e);
    }
  };

  return (
    <section aria-label="Voice Inbox" className="space-y-4">
      <h2 className="text-xl font-semibold">Voice Inbox</h2>
      <div className="flex flex-wrap gap-2">
        <button
          className={recording ? "cloak-btn-danger" : "cloak-btn-secondary"}
          disabled={transcribing}
          onClick={() => void toggleRecording()}
        >
          {recording ? "Stop & Save Note" : "Record Offline Voice Note"}
        </button>
        <button
          className="cloak-btn-secondary"
          disabled={recording || transcribing}
          onClick={() => input.current?.click()}
        >
          Import Audio / Video
        </button>
        <input
          ref={input}
          type="file"
          accept=".wav,.mp3,.m4a,.ogg,.webm,.mp4,.mov,audio/*,video/*"
          hidden
          aria-label="Audio or video recording"
          onChange={(e) => {
            const file = e.target.files?.[0];
            e.target.value = "";
            if (!file) return;
            if (file.size > 64 * 1024 * 1024) {
              setError("Choose an audio or video file under 64 MB.");
              return;
            }
            const dot = file.name.lastIndexOf(".");
            const title = dot > 0 ? file.name.slice(0, dot) : file.name;
            void saveNote(
              () => decodeAudioFileToWav(file),
              title,
              "importedAudio",
              `Transcribed "${title}" offline on this PC.`
            );
          }}
        />
      </div>
      <p
        role={error ? "alert" : "status"}
        className="h-10 overflow-y-auto text-[12.5px]"
        style={{ color: error ? "var(--status-amber)" : "var(--text-secondary)" }}
      >
        {error || (transcribing ? "Transcribing offline on this PC…" : status)}
      </p>

      {notes.length > 0 && (
        <div className="space-y-2">
          <label className="block space-y-1">
            <span>Search notes</span>
            <input
              type="search"
              className="cloak-input w-full"
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              placeholder="Search transcripts, summaries, and action items…"
            />
          </label>
          {filteredNotes.length === 0 ? (
            <p className="text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
              No voice notes match "{search.trim()}".
            </p>
          ) : (
            <label className="block space-y-1">
              <span>Voice note ({filteredNotes.length})</span>
              <select
                className="cloak-input w-full"
                value={active?.id ?? ""}
                onChange={(e) => select(e.target.value)}
              >
                {filteredNotes.map((n) => (
                  <option value={n.id} key={n.id}>
                    {n.title} · {shortDate(n.created)}
                  </option>
                ))}
              </select>
            </label>
          )}
        </div>
      )}

      {active && (
        <article aria-label={active.title} className="cloak-card space-y-3 p-5">
          <header className="flex items-center gap-3">
            {active.source === "liveMic" ? (
              <Mic
                size={18}
                aria-hidden
                className="shrink-0"
                style={{ color: "var(--text-secondary)" }}
              />
            ) : (
              <AudioWaveform
                size={18}
                aria-hidden
                className="shrink-0"
                style={{ color: "var(--text-secondary)" }}
              />
            )}
            <div className="min-w-0">
              <h3 className="truncate font-semibold">{active.title}</h3>
              <p className="truncate text-[12px] tabular-nums" style={{ color: "var(--text-secondary)" }}>
                {[
                  shortDate(active.created),
                  active.source === "liveMic" ? "Live Mic" : "Imported Audio",
                  active.durationSeconds > 0 ? formatDuration(active.durationSeconds) : null,
                ]
                  .filter(Boolean)
                  .join(" · ")}
              </p>
            </div>
          </header>
          <div className="flex flex-wrap items-center gap-2">
            <button
              type="button"
              className="cloak-btn-primary min-w-[164px]"
              disabled={activeSummarizing || ready === false}
              title={
                ready === false
                  ? NO_LOCAL_MODEL
                  : "Generate a summary and action items 100% locally on this PC."
              }
              onClick={() => void summarize(active.id)}
            >
              {activeSummarizing
                ? "Summarizing…"
                : active.localSummary === null
                  ? "Summarize Locally"
                  : "Re-summarize"}
            </button>
            {onOpenInChat && (
              <button
                type="button"
                className="cloak-btn-secondary"
                onClick={() =>
                  onOpenInChat(
                    `Here is my offline voice note transcript ("${active.title}"):\n\n${active.transcript}\n\n`
                  )
                }
              >
                Open in Chat
              </button>
            )}
            <button
              type="button"
              className="cloak-btn-secondary min-w-[140px]"
              onClick={() => void handleCopyMarkdown()}
            >
              {copied ? "Copied" : "Copy Markdown"}
            </button>
            <button type="button" className="cloak-btn-danger" onClick={() => void handleDelete()}>
              Delete
            </button>
          </div>
          <p className="h-5 truncate text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
            {activeSummarizing
              ? "Summarizing locally on this PC…"
              : ready === false
                ? NO_LOCAL_MODEL
                : ""}
          </p>
          <section
            aria-label="Local Summary"
            className="h-48 space-y-2 overflow-y-auto rounded-lg border p-3"
            style={{ borderColor: "var(--border-hairline)", background: "var(--bg-card-subtle)" }}
          >
            {active.localSummary ? (
              <>
                <div className="flex min-w-0 items-center gap-2">
                  <StatusPill tone="green">Local Summary</StatusPill>
                  {active.modelUsed && (
                    <span className="truncate text-[12px]" style={{ color: "var(--text-secondary)" }}>
                      · {active.modelUsed}
                    </span>
                  )}
                </div>
                <p className="whitespace-pre-wrap break-words text-sm">{active.localSummary}</p>
                {active.actionItems.length > 0 && (
                  <>
                    <h4 className="pt-1 text-[12.5px] font-semibold">Action Items</h4>
                    <ul className="space-y-1">
                      {active.actionItems.map((item, i) => (
                        <li key={i} className="flex items-start gap-2 text-[13px]">
                          <CircleCheck
                            size={14}
                            aria-hidden
                            className="mt-0.5 shrink-0"
                            style={{ color: "var(--text-secondary)" }}
                          />
                          <span className="break-words">{item}</span>
                        </li>
                      ))}
                    </ul>
                  </>
                )}
              </>
            ) : (
              <p className="text-sm" style={{ color: "var(--text-muted)" }}>
                No summary yet.
              </p>
            )}
          </section>
          <section aria-label="Transcript" className="space-y-1">
            <h4 className="text-[12.5px] font-semibold">Transcript</h4>
            <p
              className="h-32 overflow-y-auto whitespace-pre-wrap break-words rounded-lg border p-3 text-[13px]"
              style={{ borderColor: "var(--border-hairline)" }}
            >
              {active.transcript}
            </p>
          </section>
        </article>
      )}
    </section>
  );
}

function Translate() {
  const [from, setFrom] = useState("English"),
    [to, setTo] = useState("French");
  const [text, edit] = useState(""),
    [result, show] = useState(""),
    [error, fail] = useState(""),
    [busy, wait] = useState(false);
  return (
    <section aria-label="Offline translation" className="space-y-3">
      <h2 className="text-xl font-semibold">Offline translation</h2>
      <p>Uses the instruction model running in Local Models.</p>
      <div className="flex gap-3">
        {(["From", "To"] as const).map((k) => (
          <label key={k}>
            {k}
            <select
              className="cloak-input block"
              disabled={busy}
              value={k === "From" ? from : to}
              onChange={(e) => {
                (k === "From" ? setFrom : setTo)(e.target.value);
                show("");
                fail("");
              }}
            >
              {languages.map((l) => (
                <option key={l}>{l}</option>
              ))}
            </select>
          </label>
        ))}
      </div>
      <label className="block">
        <span>Text to translate</span>
        <textarea
          className="cloak-input w-full"
          rows={4}
          disabled={busy}
          value={text}
          onChange={(e) => {
            edit(e.target.value);
            show("");
            fail("");
          }}
        />
      </label>
      <button
        className="cloak-btn-primary"
        disabled={busy || !text.trim() || from === to}
        onClick={async () => {
          wait(true);
          show("");
          fail("");
          try {
            show(
              isTauriRuntime()
                ? await invoke<string>("translate_workspace_text", { text, from, to })
                : `[${from} → ${to} preview] ${text}`
            );
          } catch (e) {
            fail(String(e));
          } finally {
            wait(false);
          }
        }}
      >
        {busy ? "Translating…" : "Translate offline"}
      </button>
      {result && (
        <section aria-label="Translation" className="whitespace-pre-wrap rounded border p-3">
          {result}
        </section>
      )}
      {error && <p role="alert">{error}</p>}
    </section>
  );
}

export default function WindowsWorkspaceTools({
  folders,
  onOpenInChat,
}: {
  folders: RagFolderDto[];
  onOpenInChat?: (text: string) => void;
}) {
  const tabs = ["Voice Inbox", "Translate", "Media Search"] as const;
  const [current, select] = useState<(typeof tabs)[number]>("Voice Inbox");
  return (
    <div className="mx-auto max-w-[820px] space-y-5 pb-8">
      <h1 className="text-2xl font-semibold">Workspace tools</h1>
      <nav aria-label="Workspace tools" className="flex flex-wrap gap-2">
        {tabs.map((tab) => (
          <button
            key={tab}
            className={current === tab ? "cloak-btn-primary" : "cloak-btn-secondary"}
            aria-pressed={current === tab}
            onClick={() => select(tab)}
          >
            {tab}
          </button>
        ))}
      </nav>
      {current === "Voice Inbox" ? (
        <VoiceInbox onOpenInChat={onOpenInChat} />
      ) : current === "Translate" ? (
        <Translate />
      ) : (
        <WindowsMediaSearch folders={folders} />
      )}
    </div>
  );
}
