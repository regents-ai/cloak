import { useEffect, useMemo, useRef, useState, type FormEvent } from "react";
import { Channel, invoke } from "@tauri-apps/api/core";
import { ArrowLeft, BookOpen, ChevronRight, Globe, LoaderCircle } from "lucide-react";
import { AnswerText } from "../components/AnswerText";
import { SegmentedControl } from "../components/Controls";
import { FormRow, SectionCard, ShowMoreFooter } from "../components/primitives";
import { cloakIpc, isTauriRuntime, plural } from "../lib/ipc";
import { rpc } from "../lib/rpc";
import { errText, formatDateTime, formatInt } from "../lib/format";
import { useAsyncAction } from "../lib/hooks";
import { startAnswerModel } from "../lib/answerModel";

type Mode = "page" | "site" | "browse";
type Page = { url: string; title: string; text: string };
type Preview = { pages: Page[]; warnings: string[] };
type Entry = { id: string; title: string; url: string; pageCount: number; savedAt: string };
type ImportEvent = { kind: "ready" } | { kind: "preview"; preview: Preview } | { kind: "failed"; message: string };
type Job = { id?: string; cancelled: boolean };
type Phase = "idle" | "reading" | "opening" | "browsing" | "capturing";

const MODES: Array<{ value: Mode; label: string }> = [{ value: "page", label: "This page" }, { value: "site", label: "Linked pages" }, { value: "browse", label: "Interactive page" }];
const MODE_HELP: Record<Mode, string> = { page: "Connects directly to this website when you choose Preview page.", site: "Connects directly to this website to read up to 25 linked pages under this address.", browse: "Connects directly to this website in a fresh browser. Use the page, then capture its visible text." };
const PHASE_STATUS: Record<Phase, string> = { idle: "", reading: "Reading the website…", opening: "Opening a fresh browser…", browsing: "Navigate to the page you want in the browser, then return here to capture its visible text.", capturing: "Capturing the page…" };
const pageCount = (n: number) => plural(n, "page", "pages");
const stripHash = (href: string, base?: string) => { try { const u = new URL(href, base); u.hash = ""; return u.href; } catch { return null; } };
const websiteUrl = (raw: string) => { const i = raw.trim(), u = new URL(/^[a-z][a-z\d+.-]*:/i.test(i) ? i : `https://${i}`); if (!u.hostname || !["http:", "https:"].includes(u.protocol) || u.username || u.password) throw new Error("Enter an http or https address without login details."); return u.href; };
const cancelJob = (j: Job | null): Promise<void> => { if (!j) return Promise.resolve(); j.cancelled = true; return j.id ? rpc("control_website_import", { id: j.id, action: "cancel" }).then(() => undefined, () => undefined) : Promise.resolve(); };

function PageQuestion({ model, page }: { model: string; page: Page }) {
  const [prompt, setPrompt] = useState(""), [answer, setAnswer] = useState(""), [failed, setFailed] = useState(false);
  const askAct = useAsyncAction(async () => {
    setAnswer(""); setFailed(false); await startAnswerModel();
    const reply = await cloakIpc.sendChatTurn({ turnId: crypto.randomUUID(), chatId: crypto.randomUUID(), route: "local", model, useRag: false, history: [], attachments: [], prompt: `Answer the question using this saved page as reference material.\n\nQuestion: ${prompt.trim()}\n\nSaved page: ${page.title}\n${page.text}`, wording: { kind: "asWritten" } }, () => undefined);
    if (reply.blocked) throw new Error(reply.blockReason || "The local model could not answer.");
    setAnswer(reply.reply); setFailed(reply.failure !== null);
  });
  return (
    <form onSubmit={(e) => { e.preventDefault(); if (prompt.trim() && !askAct.busy) void askAct.run(); }} className="grid gap-3.5">
      <FormRow label="Ask Local AI about this page" htmlFor="web-page-q"><input id="web-page-q" className="cloak-input w-full min-w-0 font-normal" placeholder="What are the main points?" value={prompt} onChange={(e) => setPrompt(e.target.value)} required /></FormRow>
      <button type="submit" className="cloak-btn-secondary justify-self-start" disabled={!prompt.trim() || askAct.busy}>{askAct.busy ? "Asking…" : "Ask Local AI"}</button>
      {askAct.error && <p role="alert" className="text-[13px] text-err">{askAct.error}</p>}
      {answer && <div className={failed ? "text-[13px] text-err" : undefined} role={failed ? "alert" : "status"}><AnswerText text={answer} /></div>}
    </form>
  );
}

function Reader({ pages, localModel }: { pages: Page[]; localModel?: string }) {
  const [selection, select] = useState(0), safeIndex = selection >= 0 && selection < pages.length ? selection : 0, page = pages[safeIndex], heading = useRef<HTMLHeadingElement>(null);
  const linked = useMemo(() => {
    if (!page || pages.length < 2) return [];
    const addrs = pages.map((p) => stripHash(p.url)), found = new Set<number>();
    for (const m of page.text.matchAll(/\[[^\]]+\]\(([^)\s]+)\)/g)) { const idx = addrs.indexOf(stripHash(m[1], page.url)); if (idx >= 0 && idx !== safeIndex) found.add(idx); }
    return [...found];
  }, [page, pages, safeIndex]);
  if (!page) return <p role="status" className="text-[13px] text-sec">No readable pages were found for this website.</p>;
  return (
    <>
      {pages.length > 1 && <FormRow label="Page" htmlFor="web-page-select"><select id="web-page-select" className="cloak-input w-full min-w-0 font-normal" value={safeIndex} onChange={(e) => select(Number(e.target.value))}>{pages.map((item, i) => <option key={i} value={i}>{i + 1}. {item.title || item.url}</option>)}</select></FormRow>}
      <article className="cloak-card grid gap-1 p-[clamp(18px,4vw,36px)]" aria-label="Page contents">
        <h2 ref={heading} tabIndex={-1} className="text-[21px] font-semibold [overflow-wrap:anywhere]">{page.title || page.url}</h2>
        <p className="text-[13px] text-sec [overflow-wrap:anywhere]">{page.url}</p>
        {linked.length > 0 && <nav aria-label="Linked captured pages" className="mt-2 flex flex-wrap gap-1.5">{linked.map((i) => { const label = pages[i].title || pages[i].url; return <button key={i} type="button" title={label} className="cloak-btn-secondary max-w-full truncate text-[11.5px]" onClick={() => { select(i); requestAnimationFrame(() => heading.current?.focus()); }}>{label}</button>; })}</nav>}
        <div className="mt-3.5 text-[15px] leading-[1.65]"><AnswerText text={page.text} /></div>
      </article>
      {localModel !== undefined && <PageQuestion key={safeIndex} model={localModel} page={page} />}
    </>
  );
}

export default function WebsitesView({ localModel }: { localModel: string }) {
  const [entries, setEntries] = useState<Entry[]>([]), [loading, setLoading] = useState(true), [url, setUrl] = useState(""), [mode, setMode] = useState<Mode>("page"), [phase, setPhase] = useState<Phase>("idle");
  const [draft, setDraft] = useState<{ id: string; preview: Preview } | null>(null), [open, setOpen] = useState<{ entry: Entry; pages: Page[] } | null>(null), [removing, setRemoving] = useState(false), [notice, setNotice] = useState(""), [entryLimit, setEntryLimit] = useState(50);
  const job = useRef<Job | null>(null), importSeqRef = useRef(0), cancellingRef = useRef<Promise<void> | null>(null), mounted = useRef(false), title = useRef<HTMLHeadingElement>(null), field = useRef<HTMLInputElement>(null), native = isTauriRuntime(), op = useAsyncAction(async (fn: () => Promise<void>) => fn());

  useEffect(() => {
    mounted.current = true;
    if (native) void rpc<Entry[]>("list_websites").then(setEntries, (e) => op.setError(errText(e))).finally(() => setLoading(false)); else setLoading(false);
    return () => { mounted.current = false; importSeqRef.current += 1; void cancelJob(job.current); job.current = null; };
  }, [native]);
  useEffect(() => { if (open || draft) title.current?.focus(); }, [open, draft]);

  const stopActiveImport = () => {
    importSeqRef.current += 1;
    const p = cancelJob(job.current);
    cancellingRef.current = p.finally(() => { if (cancellingRef.current === p) cancellingRef.current = null; });
    job.current = null;
  };

  async function start(event: FormEvent) {
    event.preventDefault(); if (job.current || op.busy) return;
    let normalized: string; try { normalized = websiteUrl(url); } catch { op.setError("Enter an http or https website address without login details."); field.current?.focus(); return; }
    const seq = ++importSeqRef.current, current: Job = { cancelled: false }, events = new Channel<ImportEvent>();
    job.current = current; op.clearError(); setNotice(""); setPhase(mode === "browse" ? "opening" : "reading");
    events.onmessage = (msg) => {
      if (!mounted.current || job.current !== current || current.cancelled || importSeqRef.current !== seq) return;
      if (msg.kind === "ready") return setPhase("browsing");
      job.current = null; setPhase("idle");
      if (msg.kind === "preview") setDraft({ id: crypto.randomUUID(), preview: msg.preview }); else op.setError(msg.message);
    };
    try {
      if (cancellingRef.current) await cancellingRef.current;
      if (!mounted.current || job.current !== current || current.cancelled || importSeqRef.current !== seq) return;
      current.id = await invoke<string>("start_website_import", { url: normalized, mode, events });
      if (current.cancelled || importSeqRef.current !== seq) void cancelJob(current);
    } catch (err) { if (job.current === current && importSeqRef.current === seq) { job.current = null; setPhase("idle"); op.setError(errText(err)); } }
  }
  async function capture() {
    if (!job.current?.id) return; const current = job.current, seq = importSeqRef.current; setPhase("capturing");
    try { await rpc("control_website_import", { id: current.id, action: "capture" }); }
    catch (err) { if (job.current === current && importSeqRef.current === seq) { stopActiveImport(); op.setError(errText(err)); setPhase("idle"); } }
  }
  const back = () => { setDraft(null); setOpen(null); setRemoving(false); op.clearError(); setNotice(""); requestAnimationFrame(() => field.current?.focus()); };

  return (
    <div className="mx-auto grid max-w-[55rem] gap-5">
      {(draft || open) && <button className="inline-flex items-center gap-2 justify-self-start text-[13px] text-sec cursor-pointer hover:text-ink" onClick={back} disabled={op.busy}><ArrowLeft size={16} aria-hidden="true" /> Websites</button>}
      <header><h1 ref={title} tabIndex={-1} className="text-[25px] font-semibold tracking-tight">{draft ? "Import preview" : open ? "Saved website" : "Websites"}</h1><p className="mt-1 text-[13px] leading-[1.55] text-sec">{draft ? `${pageCount(draft.preview.pages.length)} ready to save on this PC.` : open ? `Saved ${formatDateTime(open.entry.savedAt, { dateStyle: "medium" })} · ${pageCount(open.pages.length)}` : "Import a readable copy to open offline or ask Local AI about it."}</p></header>
      {op.error && <p className="text-[13px] text-err" role="alert">{op.error}</p>}
      {notice && <p role="status" className="text-[13px] text-ok">{notice}</p>}
      {!native && <p role="status" className="text-[13px] text-sec">Open the Cloak desktop app to import and read websites.</p>}
      {draft ? (<>
        <div className="flex flex-wrap items-center gap-2">
          <button className="cloak-btn-primary" disabled={op.busy} onClick={() => void op.run(async () => { await rpc("save_website", { id: draft.id, preview: draft.preview }); setEntries(await rpc<Entry[]>("list_websites")); setDraft(null); setUrl(""); setNotice(`Saved ${pageCount(draft.preview.pages.length)} for offline reading.`); requestAnimationFrame(() => field.current?.focus()); })}>{op.busy ? "Saving…" : "Save website"}</button>
          <button className="cloak-btn-secondary" onClick={back} disabled={op.busy}>Discard preview</button>
        </div>
        {draft.preview.warnings.length > 0 && <details><summary>Import notes ({formatInt(draft.preview.warnings.length)})</summary><ul className="space-y-1 pt-1 [overflow-wrap:anywhere]">{draft.preview.warnings.map((w, i) => <li key={i} className="[overflow-wrap:anywhere]">{w}</li>)}</ul></details>}
        <Reader pages={draft.preview.pages} />
      </>) : open ? (<>
        <Reader pages={open.pages} localModel={localModel} />
        {removing ? <div className="flex flex-wrap items-center gap-2"><span>Remove this saved copy from this PC?</span><button className="cloak-btn-danger" disabled={op.busy} onClick={() => void op.run(async () => { await rpc("remove_website", { id: open.entry.id }); setEntries((l) => l.filter((s) => s.id !== open.entry.id)); back(); setNotice("Removed the saved copy from this PC."); })}>Remove copy</button><button className="cloak-btn-secondary" onClick={() => setRemoving(false)} disabled={op.busy}>Keep copy</button></div> : <button className="justify-self-start text-[13px] text-sec cursor-pointer hover:text-ink" onClick={() => setRemoving(true)}>Remove saved website</button>}
      </>) : (<>
        <SectionCard title="Import a website" className="p-5">
          <form className="grid gap-3.5" onSubmit={start}>
            <FormRow label="Website address" htmlFor="web-import-url"><input id="web-import-url" ref={field} className="cloak-input w-full min-w-0 font-normal" inputMode="url" autoCapitalize="none" spellCheck={false} placeholder="https://example.com/guide" value={url} disabled={phase !== "idle"} required onChange={(e) => setUrl(e.target.value)} /></FormRow>
            <fieldset disabled={phase !== "idle"} className="w-full max-w-[29rem] min-w-0"><legend className="sr-only">Import method</legend><SegmentedControl options={MODES} value={mode} onChange={setMode} ariaLabel="Import method" /></fieldset>
            <p className="text-[13px] leading-[1.55] text-sec">{MODE_HELP[mode]}</p>
            <div className="flex flex-wrap items-center gap-2">{phase === "idle" ? <button className="cloak-btn-primary" disabled={!native || !url.trim() || op.busy}>{mode === "browse" ? "Open browser" : mode === "site" ? "Preview linked pages" : "Preview page"}</button> : (<>{phase === "browsing" && <button type="button" className="cloak-btn-primary" onClick={capture}>Capture page</button>}<button type="button" className="cloak-btn-secondary" onClick={() => { stopActiveImport(); setPhase("idle"); setNotice("Import cancelled."); requestAnimationFrame(() => field.current?.focus()); }}>Cancel</button></>)}</div>
            {PHASE_STATUS[phase] && <p role="status" className="flex items-center gap-2 text-[13px]">{phase !== "browsing" && <LoaderCircle size={16} aria-hidden="true" className="motion-safe:animate-spin" />}{PHASE_STATUS[phase]}</p>}
          </form>
        </SectionCard>
        <section aria-labelledby="web-saved-title">
          <h2 id="web-saved-title" className="mb-2.5 text-[17px] font-semibold">Saved websites</h2>
          {loading ? <p role="status" className="text-[13px] text-sec">Opening your library…</p> : !entries.length ? <p className="flex items-center gap-2 py-3 text-[13px] text-sec"><BookOpen size={19} aria-hidden="true" />No saved websites yet.</p> : (
            <>
              <ul className="divide-y divide-hairline">{entries.slice(0, entryLimit).map((e) => {
                const displayTitle = e.title || e.url;
                return (
                  <li key={e.id}>
                    <button onClick={() => void op.run(async () => { setNotice(""); setOpen({ entry: e, pages: await rpc<Page[]>("read_website", { id: e.id }) }); })} disabled={phase !== "idle" || op.busy} className="flex w-full items-center gap-3 rounded-[5px] px-1.5 py-3 text-left cursor-pointer hover:bg-hover">
                      <Globe aria-hidden="true" size={18} className="shrink-0" />
                      <span className="min-w-0 flex-1"><strong className="block truncate text-[14px] font-medium" title={displayTitle}>{displayTitle}</strong><small className="block truncate text-[13px] text-sec" title={e.url}>{e.url} · {pageCount(e.pageCount)} · {formatDateTime(e.savedAt, { dateStyle: "medium" })}</small></span>
                      <ChevronRight aria-hidden="true" size={16} className="shrink-0" />
                    </button>
                  </li>
                );
              })}</ul>
              <ShowMoreFooter shown={Math.min(entryLimit, entries.length)} total={entries.length} onMore={() => setEntryLimit((n) => n + 50)} />
            </>
          )}
        </section>
      </>)}
    </div>
  );
}
