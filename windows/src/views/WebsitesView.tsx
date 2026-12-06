import { useEffect, useRef, useState, type FormEvent } from "react";
import { Channel, invoke } from "@tauri-apps/api/core";
import { ArrowLeft, BookOpen, ChevronRight, Globe, LoaderCircle } from "lucide-react";
import Markdown from "react-markdown";
import { AnswerText } from "../components/AnswerText";
import { SegmentedControl } from "../components/Controls";
import { cloakIpc, isTauriRuntime } from "../lib/ipc";
import { startAnswerModel } from "../lib/answerModel";

type Mode = "page" | "site" | "browse";
type Page = { url: string; title: string; text: string };
type Preview = { pages: Page[]; warnings: string[] };
type Entry = { id: string; title: string; url: string; pageCount: number; savedAt: string };
type ImportEvent = { kind: "ready" } | { kind: "preview"; preview: Preview } | { kind: "failed"; message: string };
type Draft = { id: string; preview: Preview };
type Job = { id?: string; cancelled: boolean };
type Phase = "idle" | "reading" | "opening" | "browsing" | "capturing";
const modes: Array<{ value: Mode; label: string }> = [
  { value: "page", label: "This page" }, { value: "site", label: "Linked pages" }, { value: "browse", label: "Interactive page" },
];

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
  if (job.id) void invoke("control_website_import", { id: job.id, action: "cancel" }).catch(() => {});
}

function textError(error: unknown) {
  return error instanceof Error ? error.message : String(error);
}

function pageCount(n: number) { return n === 1 ? "1 page" : `${n} pages`; }

function addressWithoutFragment(href: string, base?: string) {
  try {
    const url = new URL(href, base);
    url.hash = "";
    return url.href;
  } catch { return null; }
}

function Reader({ pages, localModel }: { pages: Page[]; localModel?: string }) {
  const [selection, select] = useState(0);
  const safeIndex = selection >= 0 && selection < pages.length ? selection : 0;
  const page = pages[safeIndex];
  const heading = useRef<HTMLHeadingElement>(null);
  const addresses = pages.map(item => addressWithoutFragment(item.url));
  if (!page) {
    return (
      <p role="status" className="web-muted">
        No readable pages were found for this website.
      </p>
    );
  }
  return <>
    {pages.length > 1 && <label className="web-field">Page
      <select className="cloak-input" value={safeIndex} onChange={(e) => select(Number(e.target.value))}>
        {pages.map((item, i) => <option key={i} value={i}>{i + 1}. {item.title || item.url}</option>)}
      </select>
    </label>}
    <article className="web-reader" aria-label="Page contents">
      <h2 ref={heading} tabIndex={-1}>{page.title || page.url}</h2>
      <p className="web-source">{page.url}</p>
      <div className="web-markdown">
        <Markdown skipHtml components={{
          img: ({ alt }) => alt ? <span>{alt}</span> : null,
          a: ({ children, href }) => {
            const address = href && addressWithoutFragment(href, page.url);
            const index = address ? addresses.indexOf(address) : -1;
            if (index < 0 || index === safeIndex) return <span>{children}</span>;
            return <button className="web-page-link" onClick={() => {
              select(index);
              requestAnimationFrame(() => heading.current?.focus());
            }}>{children}</button>;
          },
          pre: ({ children }) => <pre tabIndex={0}>{children}</pre>,
        }}>{page.text}</Markdown>
      </div>
    </article>
    {localModel !== undefined && <PageQuestion key={safeIndex} model={localModel} page={page} />}
  </>;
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
    } catch (err) { setError(textError(err)); }
    finally { setBusy(false); }
  }
  return <form onSubmit={ask} className="web-question">
    <label className="web-field">Ask Local AI about this page
      <input className="cloak-input" placeholder="What are the main points?" value={prompt}
        onChange={e => setPrompt(e.target.value)} required />
    </label>
    <button type="submit" className="cloak-btn-secondary" disabled={!prompt.trim() || busy}>{busy ? "Asking…" : "Ask Local AI"}</button>
    {error && <p role="alert" className="web-error">{error}</p>}
    {answer && <div className={failed ? "web-error" : undefined} role={failed ? "alert" : "status"}><AnswerText text={answer} /></div>}
  </form>;
}

export default function WebsitesView({ localModel }: { localModel: string }) {
  const [entries, setEntries] = useState<Entry[]>([]);
  const [loading, setLoading] = useState(true);
  const [url, setUrl] = useState("");
  const [mode, setMode] = useState<Mode>("page");
  const [phase, setPhase] = useState<Phase>("idle");
  const [draft, setDraft] = useState<Draft | null>(null);
  const [open, setOpen] = useState<{ entry: Entry; pages: Page[] } | null>(null);
  const [removing, setRemoving] = useState(false);
  const [working, setWorking] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const job = useRef<Job | null>(null);
  const mounted = useRef(false);
  const title = useRef<HTMLHeadingElement>(null);
  const field = useRef<HTMLInputElement>(null);
  const native = isTauriRuntime();
  useEffect(() => {
    mounted.current = true;
    let alive = true;
    if (native) {
      void invoke<Entry[]>("list_websites").then(list => {
        if (alive) setEntries(list);
      }).catch(err => { if (alive) setError(textError(err)); })
        .finally(() => { if (alive) setLoading(false); });
    } else { setLoading(false); }
    return () => { alive = false; mounted.current = false; cancelJob(job.current); job.current = null; };
  }, [native]);

  useEffect(() => {
    if (open || draft) title.current?.focus();
  }, [open, draft]);

  async function start(event: FormEvent) {
    event.preventDefault();
    if (job.current || working) return;
    let normalized: string;
    try { normalized = websiteUrl(url); }
    catch { setError("Enter an http or https website address without login details."); field.current?.focus(); return; }
    const current: Job = { cancelled: false };
    const events = new Channel<ImportEvent>();
    job.current = current;
    setError(""); setNotice(""); setPhase(mode === "browse" ? "opening" : "reading");
    events.onmessage = message => {
      if (!mounted.current || job.current !== current || current.cancelled) return;
      if (message.kind === "ready") { setPhase("browsing"); return; }
      job.current = null; setPhase("idle");
      if (message.kind === "preview") setDraft({ id: crypto.randomUUID(), preview: message.preview });
      else setError(message.message);
    };
    try {
      current.id = await invoke<string>("start_website_import", { url: normalized, mode, events });
      if (current.cancelled) cancelJob(current);
    } catch (err) {
      if (job.current === current) { job.current = null; setPhase("idle"); setError(textError(err)); }
    }
  }

  async function capture() {
    if (!job.current?.id) return;
    const current = job.current;
    setPhase("capturing");
    try { await invoke("control_website_import", { id: current.id, action: "capture" }); }
    catch (err) { if (job.current === current) { cancelJob(current); job.current = null; setError(textError(err)); setPhase("idle"); } }
  }

  function back() {
    setDraft(null); setOpen(null); setRemoving(false); setError(""); setNotice("");
    requestAnimationFrame(() => field.current?.focus());
  }

  async function save() {
    if (!draft || working) return;
    setWorking(true); setError("");
    try {
      await invoke("save_website", { id: draft.id, preview: draft.preview });
      const list = await invoke<Entry[]>("list_websites");
      setEntries(list); setDraft(null); setUrl("");
      setNotice(`Saved ${pageCount(draft.preview.pages.length)} for offline reading.`);
      requestAnimationFrame(() => field.current?.focus());
    } catch (err) { setError(textError(err)); }
    finally { setWorking(false); }
  }

  async function read(entry: Entry) {
    setWorking(true); setError(""); setNotice("");
    try { const pages = await invoke<Page[]>("read_website", { id: entry.id }); setOpen({ entry, pages }); }
    catch (err) { setError(textError(err)); }
    finally { setWorking(false); }
  }

  async function remove() {
    if (!open || working) return;
    setWorking(true); setError("");
    try {
      await invoke("remove_website", { id: open.entry.id });
      setEntries(list => list.filter(s => s.id !== open.entry.id)); back();
      setNotice("Removed the saved copy from this PC.");
    } catch (err) { setError(textError(err)); }
    finally { setWorking(false); }
  }

  const status = { idle: "", reading: "Reading the website…", opening: "Opening a fresh browser…",
    browsing: "Navigate to the page you want in the browser, then return here to capture its visible text.",
    capturing: "Capturing the page…" }[phase];
  const inReader = !!(draft || open);
  return <div className="web-library">
    {inReader && <button className="web-back" onClick={back} disabled={working}><ArrowLeft size={16} aria-hidden="true" /> Websites</button>}
    <header>
      <h1 ref={title} tabIndex={-1}>{draft ? "Import preview" : open ? "Saved website" : "Websites"}</h1>
      <p className="web-muted">{draft ? `${pageCount(draft.preview.pages.length)} ready to save on this PC.` : open ?
        `Saved ${new Date(open.entry.savedAt).toLocaleDateString()} · ${pageCount(open.pages.length)}` :
        "Import a readable copy to open offline or ask Local AI about it."}</p>
    </header>
    {error && <p className="web-error" role="alert">{error}</p>}
    {notice && <p role="status" className="web-notice">{notice}</p>}
    {!native && <p role="status" className="web-muted">Open the Cloak desktop app to import and read websites.</p>}
    {draft ? <>
      <div className="web-actions"><button className="cloak-btn-primary" onClick={save} disabled={working}>{working ? "Saving…" : "Save website"}</button>
        <button className="cloak-btn-secondary" onClick={back} disabled={working}>Discard preview</button></div>
      {draft.preview.warnings.length > 0 && <details><summary>Import notes ({draft.preview.warnings.length})</summary>
        <ul>{draft.preview.warnings.map((w, i) => <li key={i}>{w}</li>)}</ul></details>}
      <Reader pages={draft.preview.pages} />
    </> : open ? <>
      <Reader pages={open.pages} localModel={localModel} />
      {removing ? <div className="web-actions"><span>Remove this saved copy from this PC?</span>
        <button className="cloak-btn-danger" onClick={remove} disabled={working}>Remove copy</button>
        <button className="cloak-btn-secondary" onClick={() => setRemoving(false)} disabled={working}>Keep copy</button></div> :
        <button className="web-remove" onClick={() => setRemoving(true)}>Remove saved website</button>}
    </> : <>
      <form className="cloak-card web-import" onSubmit={start}>
        <h2>Import a website</h2>
        <label className="web-field">Website address
          <input ref={field} className="cloak-input" inputMode="url" autoCapitalize="none" spellCheck={false} placeholder="https://example.com/guide"
            value={url} disabled={phase !== "idle"} required onChange={e => setUrl(e.target.value)} />
        </label>
        <fieldset disabled={phase !== "idle"}>
          <legend className="sr-only">Import method</legend>
          <SegmentedControl options={modes} value={mode} onChange={setMode} ariaLabel="Import method" />
        </fieldset>
        <p className="web-muted">{mode === "page" ? "Connects directly to this website when you choose Preview page." :
          mode === "site" ? "Connects directly to this website to read up to 25 linked pages under this address." :
          "Connects directly to this website in a fresh browser. Use the page, then capture its visible text."}</p>
        <div className="web-actions">
          {phase === "idle" ? <button className="cloak-btn-primary" disabled={!native || !url.trim() || working}>
            {mode === "browse" ? "Open browser" : mode === "site" ? "Preview linked pages" : "Preview page"}</button> :
          <>
            {phase === "browsing" && <button type="button" className="cloak-btn-primary" onClick={capture}>Capture page</button>}
            <button type="button" className="cloak-btn-secondary" onClick={() => { cancelJob(job.current); job.current = null; setPhase("idle"); setNotice("Import cancelled."); requestAnimationFrame(() => field.current?.focus()); }}>Cancel</button>
          </>}
        </div>
        {status && <p role="status" className="web-progress">{phase !== "browsing" && <LoaderCircle size={16} aria-hidden="true" className="motion-safe:animate-spin" />}{status}</p>}
      </form>
      <section className="web-saved" aria-labelledby="web-saved-title">
        <h2 id="web-saved-title">Saved websites</h2>
        {loading ? <p role="status" className="web-muted">Opening your library…</p> :
        !entries.length ? <p className="web-muted web-empty"><BookOpen size={19} aria-hidden="true" />No saved websites yet.</p> :
        <ul>{entries.map(entry => <li key={entry.id}><button onClick={() => read(entry)} disabled={phase !== "idle" || working}>
          <Globe aria-hidden="true" size={18} /><span><strong>{entry.title || entry.url}</strong><small>{entry.url} · {pageCount(entry.pageCount)} · {new Date(entry.savedAt).toLocaleDateString()}</small></span>
          <ChevronRight aria-hidden="true" size={16} /></button></li>)}</ul>}
      </section>
    </>}
  </div>;
}
