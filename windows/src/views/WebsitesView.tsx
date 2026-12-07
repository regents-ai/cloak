import { useEffect, useRef, useState, type FormEvent } from "react";
import { Channel, invoke } from "@tauri-apps/api/core";
import { ArrowLeft, BookOpen, ChevronRight, Globe, LoaderCircle } from "lucide-react";
import Markdown from "react-markdown";
import { AnswerText } from "../components/AnswerText";
import { SegmentedControl } from "../components/Controls";
import { cloakIpc, isTauriRuntime, plural } from "../lib/ipc";
import { rpc } from "../lib/rpc";
import { errText } from "../lib/format";
import { startAnswerModel } from "../lib/answerModel";

type Mode = "page" | "site" | "browse";
type Page = { url: string; title: string; text: string };
type Preview = { pages: Page[]; warnings: string[] };
type Entry = { id: string; title: string; url: string; pageCount: number; savedAt: string };
type ImportEvent = { kind: "ready" } | { kind: "preview"; preview: Preview } | { kind: "failed"; message: string };
type Job = { id?: string; cancelled: boolean };
type Phase = "idle" | "reading" | "opening" | "browsing" | "capturing";

const MODES: Array<{ value: Mode; label: string }> = [
  { value: "page", label: "This page" }, { value: "site", label: "Linked pages" }, { value: "browse", label: "Interactive page" },
];
const PHASE_STATUS: Record<Phase, string> = {
  idle: "", reading: "Reading the website…", opening: "Opening a fresh browser…",
  browsing: "Navigate to the page you want in the browser, then return here to capture its visible text.",
  capturing: "Capturing the page…",
};
const pageCount = (n: number) => plural(n, "page", "pages");

function websiteUrl(raw: string) {
  const input = raw.trim();
  const url = new URL(/^[a-z][a-z\d+.-]*:/i.test(input) ? input : `https://${input}`);
  if (!url.hostname || !["http:", "https:"].includes(url.protocol) || url.username || url.password) {
    throw new Error("Enter an http or https address without login details.");
  }
  return url.href;
}
function cancelJob(job: Job | null) {
  if (!job) return;
  job.cancelled = true;
  if (job.id) void rpc("control_website_import", { id: job.id, action: "cancel" }).catch(() => {});
}
function addressWithoutFragment(href: string, base?: string) {
  try { const u = new URL(href, base); u.hash = ""; return u.href; } catch { return null; }
}

function Reader({ pages, localModel }: { pages: Page[]; localModel?: string }) {
  const [selection, select] = useState(0);
  const safeIndex = selection >= 0 && selection < pages.length ? selection : 0;
  const page = pages[safeIndex];
  const heading = useRef<HTMLHeadingElement>(null);
  const addresses = pages.map((item) => addressWithoutFragment(item.url));
  if (!page) return <p role="status" className="text-[13px] text-sec">No readable pages were found for this website.</p>;
  return (
    <>
      {pages.length > 1 && (
        <label className="grid gap-1.5 text-[13px] font-medium">Page
          <select className="cloak-input w-full min-w-0 font-normal" value={safeIndex} onChange={(e) => select(Number(e.target.value))}>
            {pages.map((item, i) => <option key={i} value={i}>{i + 1}. {item.title || item.url}</option>)}
          </select>
        </label>
      )}
      <article className="cloak-card grid gap-1 p-[clamp(18px,4vw,36px)]" aria-label="Page contents">
        <h2 ref={heading} tabIndex={-1} className="text-[21px] font-semibold [overflow-wrap:anywhere]">{page.title || page.url}</h2>
        <p className="text-[13px] text-sec [overflow-wrap:anywhere]">{page.url}</p>
        <div className="answer-text mt-3.5 text-[15px] leading-[1.65]">
          <Markdown skipHtml components={{
            img: ({ alt }) => (alt ? <span>{alt}</span> : null),
            a: ({ children, href }) => {
              const address = href && addressWithoutFragment(href, page.url);
              const index = address ? addresses.indexOf(address) : -1;
              if (index < 0 || index === safeIndex) return <span>{children}</span>;
              return <button className="underline underline-offset-2 cursor-pointer" onClick={() => { select(index); requestAnimationFrame(() => heading.current?.focus()); }}>{children}</button>;
            },
            pre: ({ children }) => <pre tabIndex={0} className="overflow-x-auto rounded bg-subtle p-2.5">{children}</pre>,
          }}>{page.text}</Markdown>
        </div>
      </article>
      {localModel !== undefined && <PageQuestion key={safeIndex} model={localModel} page={page} />}
    </>
  );
}

function PageQuestion({ model, page }: { model: string; page: Page }) {
  const [prompt, setPrompt] = useState("");
  const [answer, setAnswer] = useState("");
  const [failed, setFailed] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  async function ask(e: FormEvent) {
    e.preventDefault();
    if (!prompt.trim() || busy) return;
    setBusy(true); setError(""); setAnswer(""); setFailed(false);
    try {
      await startAnswerModel();
      const reply = await cloakIpc.sendChatTurn({
        turnId: crypto.randomUUID(), chatId: crypto.randomUUID(), route: "local", model, useRag: false, history: [], attachments: [],
        prompt: `Answer the question using this saved page as reference material.\n\nQuestion: ${prompt.trim()}\n\nSaved page: ${page.title}\n${page.text}`,
        wording: { kind: "asWritten" },
      }, () => undefined);
      if (reply.blocked) setError(reply.blockReason || "The local model could not answer.");
      else { setAnswer(reply.reply); setFailed(reply.failure !== null); }
    } catch (err) { setError(errText(err)); }
    finally { setBusy(false); }
  }
  return (
    <form onSubmit={ask} className="grid gap-3.5">
      <label className="grid gap-1.5 text-[13px] font-medium">Ask Local AI about this page
        <input className="cloak-input w-full min-w-0 font-normal" placeholder="What are the main points?" value={prompt} onChange={(e) => setPrompt(e.target.value)} required />
      </label>
      <button type="submit" className="cloak-btn-secondary justify-self-start" disabled={!prompt.trim() || busy}>{busy ? "Asking…" : "Ask Local AI"}</button>
      {error && <p role="alert" className="text-[13px] text-err">{error}</p>}
      {answer && <div className={failed ? "text-[13px] text-err" : undefined} role={failed ? "alert" : "status"}><AnswerText text={answer} /></div>}
    </form>
  );
}

export default function WebsitesView({ localModel }: { localModel: string }) {
  const [entries, setEntries] = useState<Entry[]>([]);
  const [loading, setLoading] = useState(true);
  const [url, setUrl] = useState("");
  const [mode, setMode] = useState<Mode>("page");
  const [phase, setPhase] = useState<Phase>("idle");
  const [draft, setDraft] = useState<{ id: string; preview: Preview } | null>(null);
  const [open, setOpen] = useState<{ entry: Entry; pages: Page[] } | null>(null);
  const [removing, setRemoving] = useState(false);
  const [working, setWorking] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const job = useRef<Job | null>(null), mounted = useRef(false), title = useRef<HTMLHeadingElement>(null), field = useRef<HTMLInputElement>(null);
  const native = isTauriRuntime();

  useEffect(() => {
    mounted.current = true;
    let alive = true;
    if (native) {
      void rpc<Entry[]>("list_websites").then((list) => { if (alive) setEntries(list); })
        .catch((err) => { if (alive) setError(errText(err)); }).finally(() => { if (alive) setLoading(false); });
    } else setLoading(false);
    return () => { alive = false; mounted.current = false; cancelJob(job.current); job.current = null; };
  }, [native]);
  useEffect(() => { if (open || draft) title.current?.focus(); }, [open, draft]);

  async function start(event: FormEvent) {
    event.preventDefault();
    if (job.current || working) return;
    let normalized: string;
    try { normalized = websiteUrl(url); } catch { setError("Enter an http or https website address without login details."); field.current?.focus(); return; }
    const current: Job = { cancelled: false }, events = new Channel<ImportEvent>();
    job.current = current; setError(""); setNotice(""); setPhase(mode === "browse" ? "opening" : "reading");
    events.onmessage = (msg) => {
      if (!mounted.current || job.current !== current || current.cancelled) return;
      if (msg.kind === "ready") return setPhase("browsing");
      job.current = null; setPhase("idle");
      if (msg.kind === "preview") setDraft({ id: crypto.randomUUID(), preview: msg.preview }); else setError(msg.message);
    };
    try {
      current.id = await invoke<string>("start_website_import", { url: normalized, mode, events });
      if (current.cancelled) cancelJob(current);
    } catch (err) {
      if (job.current === current) { job.current = null; setPhase("idle"); setError(errText(err)); }
    }
  }
  async function capture() {
    if (!job.current?.id) return;
    const current = job.current; setPhase("capturing");
    try { await rpc("control_website_import", { id: current.id, action: "capture" }); }
    catch (err) { if (job.current === current) { cancelJob(current); job.current = null; setError(errText(err)); setPhase("idle"); } }
  }
  function back() { setDraft(null); setOpen(null); setRemoving(false); setError(""); setNotice(""); requestAnimationFrame(() => field.current?.focus()); }
  async function save() {
    if (!draft || working) return;
    setWorking(true); setError("");
    try {
      await rpc("save_website", { id: draft.id, preview: draft.preview });
      setEntries(await rpc<Entry[]>("list_websites")); setDraft(null); setUrl("");
      setNotice(`Saved ${pageCount(draft.preview.pages.length)} for offline reading.`);
      requestAnimationFrame(() => field.current?.focus());
    } catch (err) { setError(errText(err)); } finally { setWorking(false); }
  }
  async function read(entry: Entry) {
    setWorking(true); setError(""); setNotice("");
    try { setOpen({ entry, pages: await rpc<Page[]>("read_website", { id: entry.id }) }); }
    catch (err) { setError(errText(err)); } finally { setWorking(false); }
  }
  async function remove() {
    if (!open || working) return;
    setWorking(true); setError("");
    try {
      await rpc("remove_website", { id: open.entry.id });
      setEntries((l) => l.filter((s) => s.id !== open.entry.id)); back(); setNotice("Removed the saved copy from this PC.");
    } catch (err) { setError(errText(err)); } finally { setWorking(false); }
  }

  return (
    <div className="mx-auto grid max-w-[55rem] gap-5">
      {(draft || open) && (
        <button className="inline-flex items-center gap-2 justify-self-start text-[13px] text-sec cursor-pointer hover:text-ink" onClick={back} disabled={working}>
          <ArrowLeft size={16} aria-hidden="true" /> Websites
        </button>
      )}
      <header>
        <h1 ref={title} tabIndex={-1} className="text-[25px] font-semibold tracking-tight">{draft ? "Import preview" : open ? "Saved website" : "Websites"}</h1>
        <p className="mt-1 text-[13px] leading-[1.55] text-sec">
          {draft ? `${pageCount(draft.preview.pages.length)} ready to save on this PC.`
            : open ? `Saved ${new Date(open.entry.savedAt).toLocaleDateString()} · ${pageCount(open.pages.length)}`
            : "Import a readable copy to open offline or ask Local AI about it."}
        </p>
      </header>
      {error && <p className="text-[13px] text-err" role="alert">{error}</p>}
      {notice && <p role="status" className="text-[13px] text-ok">{notice}</p>}
      {!native && <p role="status" className="text-[13px] text-sec">Open the Cloak desktop app to import and read websites.</p>}
      {draft ? (
        <>
          <div className="flex flex-wrap items-center gap-2">
            <button className="cloak-btn-primary" onClick={save} disabled={working}>{working ? "Saving…" : "Save website"}</button>
            <button className="cloak-btn-secondary" onClick={back} disabled={working}>Discard preview</button>
          </div>
          {draft.preview.warnings.length > 0 && <details><summary>Import notes ({draft.preview.warnings.length})</summary><ul>{draft.preview.warnings.map((w, i) => <li key={i}>{w}</li>)}</ul></details>}
          <Reader pages={draft.preview.pages} />
        </>
      ) : open ? (
        <>
          <Reader pages={open.pages} localModel={localModel} />
          {removing ? (
            <div className="flex flex-wrap items-center gap-2">
              <span>Remove this saved copy from this PC?</span>
              <button className="cloak-btn-danger" onClick={remove} disabled={working}>Remove copy</button>
              <button className="cloak-btn-secondary" onClick={() => setRemoving(false)} disabled={working}>Keep copy</button>
            </div>
          ) : <button className="justify-self-start text-[13px] text-sec cursor-pointer hover:text-ink" onClick={() => setRemoving(true)}>Remove saved website</button>}
        </>
      ) : (
        <>
          <form className="cloak-card grid gap-3.5 p-5" onSubmit={start}>
            <h2 className="text-[17px] font-semibold">Import a website</h2>
            <label className="grid gap-1.5 text-[13px] font-medium">Website address
              <input ref={field} className="cloak-input w-full min-w-0 font-normal" inputMode="url" autoCapitalize="none" spellCheck={false}
                placeholder="https://example.com/guide" value={url} disabled={phase !== "idle"} required onChange={(e) => setUrl(e.target.value)} />
            </label>
            <fieldset disabled={phase !== "idle"} className="w-full max-w-[29rem] min-w-0">
              <legend className="sr-only">Import method</legend>
              <SegmentedControl options={MODES} value={mode} onChange={setMode} ariaLabel="Import method" />
            </fieldset>
            <p className="text-[13px] leading-[1.55] text-sec">
              {mode === "page" ? "Connects directly to this website when you choose Preview page."
                : mode === "site" ? "Connects directly to this website to read up to 25 linked pages under this address."
                : "Connects directly to this website in a fresh browser. Use the page, then capture its visible text."}
            </p>
            <div className="flex flex-wrap items-center gap-2">
              {phase === "idle" ? (
                <button className="cloak-btn-primary" disabled={!native || !url.trim() || working}>
                  {mode === "browse" ? "Open browser" : mode === "site" ? "Preview linked pages" : "Preview page"}
                </button>
              ) : (
                <>
                  {phase === "browsing" && <button type="button" className="cloak-btn-primary" onClick={capture}>Capture page</button>}
                  <button type="button" className="cloak-btn-secondary" onClick={() => { cancelJob(job.current); job.current = null; setPhase("idle"); setNotice("Import cancelled."); requestAnimationFrame(() => field.current?.focus()); }}>Cancel</button>
                </>
              )}
            </div>
            {PHASE_STATUS[phase] && (
              <p role="status" className="flex items-center gap-2 text-[13px]">
                {phase !== "browsing" && <LoaderCircle size={16} aria-hidden="true" className="motion-safe:animate-spin" />}{PHASE_STATUS[phase]}
              </p>
            )}
          </form>
          <section aria-labelledby="web-saved-title">
            <h2 id="web-saved-title" className="mb-2.5 text-[17px] font-semibold">Saved websites</h2>
            {loading ? <p role="status" className="text-[13px] text-sec">Opening your library…</p>
              : !entries.length ? <p className="flex items-center gap-2 py-3 text-[13px] text-sec"><BookOpen size={19} aria-hidden="true" />No saved websites yet.</p> : (
              <ul className="divide-y divide-hairline">
                {entries.map((entry) => (
                  <li key={entry.id}>
                    <button onClick={() => void read(entry)} disabled={phase !== "idle" || working}
                      className="flex w-full items-center gap-3 rounded-[5px] px-1.5 py-3 text-left cursor-pointer hover:bg-hover">
                      <Globe aria-hidden="true" size={18} />
                      <span className="min-w-0 flex-1">
                        <strong className="block truncate text-[14px] font-medium">{entry.title || entry.url}</strong>
                        <small className="block truncate text-[13px] text-sec">{entry.url} · {pageCount(entry.pageCount)} · {new Date(entry.savedAt).toLocaleDateString()}</small>
                      </span>
                      <ChevronRight aria-hidden="true" size={16} />
                    </button>
                  </li>
                ))}
              </ul>
            )}
          </section>
        </>
      )}
    </div>
  );
}
