import { lazy, Suspense, useEffect, useState } from "react";
import { cloakIpc, isTauriRuntime, pickFolderDialog } from "../lib/ipc";
import { rpc } from "../lib/rpc";
import { errText } from "../lib/format";
import type { RagFolderDto, RagHitDto } from "../types/cloak";
import OfflineData from "../components/OfflineData";
import { Disclosure, SegmentedControl } from "../components/Controls";
import { PrivateInboxPanel } from "../components/PrivateInboxPanel";
import { AiProfilePanel } from "../components/AiProfilePanel";

const WebsitesView = lazy(() => import("./WebsitesView"));
const WindowsWorkspaceTools = lazy(() => import("./WindowsWorkspaceTools"));

export type LibraryTab = "library" | "websites" | "voice" | "inbox" | "profile" | "offline";
type Recipe = { title: string; phrases: string[] };
type RecipePreview = { id: string; message: string; model: string; tor: boolean; requireSignature: boolean };
type Passage = { citation: string; text: string };
type ReportRow = { document: { relativePath: string; passages: Passage[] }; hadText: boolean };
type LibraryAnswer = { method: "textSearch" | "modelSelection"; passages: RagHitDto[] };

const LIBRARY_TABS: Array<{ value: LibraryTab; label: string }> = [
  { value: "library", label: "Library" }, { value: "websites", label: "Websites" }, { value: "voice", label: "Voice & Media" },
  { value: "inbox", label: "Private Inbox" }, { value: "profile", label: "AI Profile" }, { value: "offline", label: "Offline Packs" },
];

function RecipeDraftSection({ onSaved }: { onSaved: (recipe: Recipe) => Promise<void> }) {
  const [brief, setBrief] = useState(""), [preview, setPreview] = useState<RecipePreview | null>(null);
  const [draft, setDraft] = useState<Recipe | null>(null), [busy, setBusy] = useState(false), [message, setMessage] = useState("");
  async function run(job: () => Promise<void>) {
    setBusy(true); setMessage("");
    try { await job(); } catch (error) { setMessage(String(error)); } finally { setBusy(false); }
  }
  return (
    <details className="cloak-card space-y-3 p-5">
      <summary className="cursor-pointer font-semibold">Draft a recipe with NEAR</summary>
      <label className="block space-y-1"><span>Recipe brief</span>
        <textarea className="cloak-input" value={brief} disabled={busy} maxLength={2000} onChange={(e) => { setBrief(e.target.value); setPreview(null); setDraft(null); setMessage(""); }} />
      </label>
      <button className="cloak-btn-secondary" disabled={busy || !brief.trim()} onClick={() => void run(async () => { setDraft(null); setPreview(null); setPreview(await rpc<RecipePreview>("recipe_review", { brief })); })}>Review outgoing message</button>
      {preview && (
        <section aria-label="Outgoing recipe request" className="space-y-2">
          <p>NEAR · {preview.model} · {preview.tor ? "Through Tor" : "Direct connection"}{preview.requireSignature ? " · Signature required" : ""}</p>
          <pre className="whitespace-pre-wrap break-words text-sm">{preview.message}</pre>
          <button className="cloak-btn-primary" disabled={busy} onClick={() => void run(async () => { setPreview(null); setDraft(await rpc<Recipe>("recipe_send", { id: preview.id, brief })); })}>Send reviewed message</button>
        </section>
      )}
      {draft && (
        <section aria-label="Review recipe" className="space-y-2">
          <label className="block"><span>Recipe title</span><input className="cloak-input" value={draft.title} maxLength={80} onChange={(e) => setDraft({ ...draft, title: e.target.value })} /></label>
          <label className="block"><span>Search phrases, one per line</span><textarea className="cloak-input" value={draft.phrases.join("\n")} onChange={(e) => setDraft({ ...draft, phrases: e.target.value.split("\n") })} /></label>
          <button className="cloak-btn-primary" disabled={busy} onClick={() => void run(async () => { await rpc("recipe_save", { recipe: draft }); await onSaved(draft); setDraft(null); setMessage("Recipe saved on this PC."); })}>Save recipe</button>
        </section>
      )}
      <p aria-live="polite">{busy ? "Working…" : message}</p>
    </details>
  );
}

export default function LibraryView({ folders, refresh, localModel = "", requestedTab, onOpenInChat, onAnnounce }: {
  folders: RagFolderDto[]; refresh: () => Promise<RagFolderDto[]>; localModel?: string;
  requestedTab?: { tab: LibraryTab; seq: number } | null; onOpenInChat?: (text: string) => void; onAnnounce?: (msg: string) => void;
}) {
  const [tab, setTab] = useState<LibraryTab>(requestedTab?.tab ?? "library");
  useEffect(() => { if (requestedTab) setTab(requestedTab.tab); }, [requestedTab]);
  const [showBackups, setShowBackups] = useState(false);
  const [selected, select] = useState(""), [question, setQuestion] = useState(""), [passphrase, setPassphrase] = useState("");
  const [v2, setV2] = useState({ passphrase: "", includeInbox: true, mergeProfile: true, summary: "" });
  const [busy, setBusy] = useState(false), [status, setStatus] = useState(""), [failure, setFailure] = useState("");
  const [checks, setChecks] = useState({ search: true, renewal: true }), [jobResults, setJobResults] = useState<string[]>([]);
  const [hits, setHits] = useState<RagHitDto[]>([]), [report, setReport] = useState<ReportRow[]>([]);
  const [original, setOriginal] = useState<{ name: string; citation: string; text: string } | null>(null);
  const [recipes, setRecipes] = useState<Recipe[]>([]), [recipeName, setRecipeName] = useState("");

  const folderId = folders.find((f) => f.id === selected)?.id ?? folders[0]?.id ?? "", native = isTauriRuntime();
  useEffect(() => { if (native) void rpc<Recipe[]>("recipe_list").then(setRecipes).catch((e) => setFailure(errText(e))); }, [native]);
  useEffect(() => { setReport([]); setHits([]); setOriginal(null); setJobResults([]); }, [folderId]);

  async function run(op: () => Promise<void>) {
    if (busy) return;
    setBusy(true); setStatus(""); setFailure("");
    try { await op(); } catch (e) { setFailure(errText(e)); } finally { setBusy(false); }
  }
  const clearResults = () => { setOriginal(null); setHits([]); setReport([]); };
  const notify = (msg: string) => { setStatus(msg); onAnnounce?.(msg); };
  const sourceBtn = (name: string, passage: Passage) => (
    <button type="button" className="cloak-btn-secondary" disabled={busy} onClick={() => void run(async () => {
      setOriginal(null);
      setOriginal({ name, citation: passage.citation, text: await rpc<string>("library_open_passage", { folderId, path: name, ...passage }) });
    })}>{name} · {passage.citation}</button>
  );

  return (
    <div className="mx-auto max-w-[820px] space-y-5 pb-8">
      <div className="flex flex-wrap items-center justify-between gap-4">
        <h1 className="text-2xl font-semibold">Library</h1>
        {tab === "library" && (
          <button className="cloak-btn-secondary" disabled={busy || !native} onClick={() => void run(async () => {
            const path = await pickFolderDialog();
            if (!path) return;
            const added = await cloakIpc.addRagFolder(path);
            await refresh(); select(added.id); setStatus(`Added ${added.name}.`);
          })}>Add folder</button>
        )}
      </div>
      <div className="max-w-[740px]"><SegmentedControl<LibraryTab> ariaLabel="Library section" value={tab} onChange={setTab} options={LIBRARY_TABS} /></div>
      {tab === "websites" && <Suspense fallback={<p role="status">Opening Websites…</p>}><WebsitesView localModel={localModel} /></Suspense>}
      {tab === "voice" && <Suspense fallback={<p role="status">Opening Voice &amp; Media…</p>}><WindowsWorkspaceTools folders={folders} onOpenInChat={onOpenInChat ?? (() => {})} /></Suspense>}
      {tab === "inbox" && <PrivateInboxPanel folders={folders} onPromoted={() => void refresh()} onAnnounce={notify} />}
      {tab === "profile" && <AiProfilePanel onAnnounce={notify} />}
      {tab === "offline" && <OfflineData folders={folders} refresh={refresh} />}
      {tab === "library" && (
        <>
          {!native && <p>Open the Cloak desktop app to work with local folders.</p>}
          <section className="cloak-card space-y-3 p-5">
            <label className="block space-y-1.5"><span className="block text-[12.5px] font-medium">Collection</span>
              <select className="cloak-input" value={folderId} disabled={busy || !folders.length || !native} onChange={(e) => { select(e.target.value); setStatus(""); }}>
                {!folders.length && <option value="">Add a folder to begin</option>}
                {folders.map((f) => <option key={f.id} value={f.id}>{f.name}</option>)}
              </select>
            </label>
            {recipes.length > 0 && (
              <label className="block"><span>Recipe</span>
                <select className="cloak-input" disabled={busy} value={recipeName} onChange={(e) => { setRecipeName(e.target.value); setReport([]); setJobResults([]); }}>
                  <option value="">Renewal review</option>{recipes.map((r) => <option key={r.title}>{r.title}</option>)}
                </select>
              </label>
            )}
            <form className="space-y-2" onSubmit={(e) => {
              e.preventDefault();
              void run(async () => {
                clearResults();
                const matches = await rpc<RagHitDto[]>("library_search", { folderId, question });
                setHits(matches); setStatus(matches.length ? `${matches.length} matching passages.` : "No matching passages in this collection.");
              });
            }}>
              <label className="block space-y-1.5"><span className="block text-[12.5px] font-medium">Search question</span>
                <input className="cloak-input" value={question} onChange={(e) => setQuestion(e.target.value)} placeholder="Search this collection" />
              </label>
              <div className="flex flex-wrap gap-2">
                <button type="submit" className="cloak-btn-primary" disabled={!native || busy || !folderId || !question.trim()}>Search</button>
                <button type="button" className="cloak-btn-secondary" disabled={!native || busy || !folderId || !question.trim()} onClick={() => void run(async () => {
                  clearResults();
                  const ans = await rpc<LibraryAnswer>("library_ask_local", { folderId, question });
                  setHits(ans.passages);
                  setStatus(ans.method === "textSearch"
                    ? `SmolLM2 uses Library text search. ${ans.passages.length ? "Showing matching passages." : "No matching passages."} For model-selected passages, start Qwen3 4B in Local Models.`
                    : ans.passages.length ? "The local model selected these original passages." : "No supporting passage was found.");
                })}>Ask local model</button>
                <button type="button" className="cloak-btn-secondary" disabled={!native || busy || !folderId} onClick={() => void run(async () => {
                  clearResults();
                  const rows = await rpc<ReportRow[]>("library_renewal", { folderId, recipeName: recipeName || null });
                  setReport(rows); setStatus(rows.length ? `Reviewed ${rows.length} source files.` : "No indexed source files in this collection.");
                })}>{recipeName ? "Run recipe" : "Renewal report"}</button>
              </div>
            </form>
            {hits.map((h, i) => <article className="space-y-2" key={i}>{sourceBtn(h.relativePath, { citation: h.citation, text: h.snippet })}<p className="whitespace-pre-wrap break-words text-sm">{h.snippet}</p></article>)}
            {report.map(({ document, hadText }) => (
              <article className="space-y-2" key={document.relativePath}>
                <h3 className="font-semibold">{document.relativePath}</h3>
                {!document.passages.length && <p>{hadText ? "No matching clause found in indexed passages. Review the original." : "No readable passages. Review the original."}</p>}
                {document.passages.map((p, i) => <div className="space-y-2" key={i}>{sourceBtn(document.relativePath, p)}<p className="whitespace-pre-wrap break-words text-sm">{p.text}</p></div>)}
              </article>
            ))}
            {original && (
              <section aria-label="Original passage" className="space-y-2 rounded border p-4">
                <h3 className="font-semibold">Original passage</h3><p>{original.name} · {original.citation}</p>
                <blockquote className="whitespace-pre-wrap break-words">{original.text}</blockquote>
                <button className="cloak-btn-secondary" onClick={() => setOriginal(null)}>Close passage</button>
              </section>
            )}
          </section>

          <Disclosure title="Backups, Recipes & Offline Readiness" subtitle="Encrypted .cloaklibrary v2 archives and offline checks" open={showBackups} onToggle={() => setShowBackups((v) => !v)}>
            <section className="cloak-card space-y-3 p-5">
              <h2 className="font-semibold">Encrypted collection</h2>
              <label className="block space-y-1.5"><span className="block text-[12.5px] font-medium">Archive passphrase</span><input className="cloak-input" type="password" autoComplete="off" value={passphrase} onChange={(e) => setPassphrase(e.target.value)} /></label>
              <p className="text-sm">Use at least 12 characters for a new archive. Restoring creates a new folder.</p>
              <div className="flex flex-wrap gap-2">
                <button className="cloak-btn-secondary" disabled={!native || busy || !folderId || !passphrase} onClick={() => void run(async () => { if (await rpc<boolean>("library_export", { folderId, password: passphrase })) { setStatus("Encrypted collection saved."); setPassphrase(""); } })}>Export collection…</button>
                <button className="cloak-btn-secondary" disabled={!native || busy || !passphrase} onClick={() => void run(async () => { const restored = await rpc<RagFolderDto | null>("library_restore", { password: passphrase }); if (restored) { await refresh(); select(restored.id); setPassphrase(""); setStatus(`Restored ${restored.name}.`); } })}>Restore collection…</button>
              </div>
            </section>
            <section className="cloak-card space-y-3 p-5">
              <h2 className="font-semibold">Encrypted Intelligence Backup (v2)</h2>
              <p className="text-sm">Seal your Portable AI Profile, local Memory (USER.md &amp; MEMORY.md), Projects, Recipes, and optional Private Inbox into a password-encrypted v2 <code>.cloaklibrary</code> archive wire-compatible with macOS.</p>
              <label className="block space-y-1.5"><span className="block text-[12.5px] font-medium">Intelligence archive passphrase</span><input className="cloak-input" type="password" autoComplete="off" value={v2.passphrase} onChange={(e) => setV2((p) => ({ ...p, passphrase: e.target.value }))} placeholder="At least 12 characters" /></label>
              <div className="flex flex-wrap gap-4 text-sm">
                <label className="flex items-center gap-2"><input type="checkbox" checked={v2.includeInbox} onChange={(e) => setV2((p) => ({ ...p, includeInbox: e.target.checked }))} disabled={busy} />Include Private Inbox on export</label>
                <label className="flex items-center gap-2"><input type="checkbox" checked={v2.mergeProfile} onChange={(e) => setV2((p) => ({ ...p, mergeProfile: e.target.checked }))} disabled={busy} />Merge profile entries on restore</label>
              </div>
              <div className="flex flex-wrap gap-2">
                <button type="button" className="cloak-btn-primary" disabled={!native || busy || v2.passphrase.length < 12} onClick={() => void run(async () => {
                  const res = await rpc<{ saved: boolean; profileItems: number; projects: number; recipes: number; inboxItems: number }>("export_intelligence_backup_v2", { password: v2.passphrase, includeInbox: v2.includeInbox });
                  if (res.saved) { const msg = `Saved v2 intelligence backup (${res.profileItems} profile, ${res.projects} projects, ${res.recipes} recipes, ${res.inboxItems} inbox).`; setV2((p) => ({ ...p, passphrase: "", summary: msg })); notify(msg); }
                })}>Export intelligence backup…</button>
                <button type="button" className="cloak-btn-secondary" disabled={!native || busy || !v2.passphrase} onClick={() => void run(async () => {
                  const res = await rpc<{ restored: boolean; archiveVersion: number; profileItemsRestored: number; memoryRestored: boolean; projectsRestored: number; recipesRestored: number; inboxItemsRestored: number }>("restore_intelligence_backup_v2", { password: v2.passphrase, mergeProfile: v2.mergeProfile });
                  if (res.restored) { const msg = `Restored v${res.archiveVersion} backup (${res.profileItemsRestored} profile, ${res.memoryRestored ? "memory, " : ""}${res.projectsRestored} projects, ${res.recipesRestored} recipes, ${res.inboxItemsRestored} inbox).`; setV2((p) => ({ ...p, passphrase: "", summary: msg })); notify(msg); }
                })}>Restore intelligence backup…</button>
              </div>
              {v2.summary && <p className="text-sm">{v2.summary}</p>}
            </section>
            <section className="cloak-card space-y-3 p-5">
              <h2 className="font-semibold">Offline readiness</h2>
              <p className="text-sm">Run these checks on the selected collection before disconnecting.</p>
              <label className="flex gap-2"><input type="checkbox" checked={checks.search} onChange={(e) => setChecks((p) => ({ ...p, search: e.target.checked }))} disabled={busy} />Document search</label>
              <label className="flex gap-2"><input type="checkbox" checked={checks.renewal} onChange={(e) => setChecks((p) => ({ ...p, renewal: e.target.checked }))} disabled={busy} />{recipeName || "Renewal review"}</label>
              <button className="cloak-btn-secondary" disabled={!native || busy || !folderId || !(checks.search || checks.renewal)} onClick={() => void run(async () => {
                setJobResults([]);
                if (checks.search) {
                  try {
                    if (!question.trim()) throw new Error("Enter a search question that should match a source.");
                    const match = (await rpc<RagHitDto[]>("library_search", { folderId, question }))[0];
                    if (!match) throw new Error("No source matched the question.");
                    await rpc("library_open_passage", { folderId, path: match.relativePath, citation: match.citation, text: match.snippet });
                    setJobResults((p) => [...p, "Document search ready · Opened the matching original passage."]);
                  } catch (e) { setJobResults((p) => [...p, `Document search needs attention · ${errText(e)}`]); }
                }
                if (checks.renewal) {
                  try {
                    const rows = await rpc<ReportRow[]>("library_renewal", { folderId, recipeName: recipeName || null });
                    if (!rows.some((r) => r.hadText)) throw new Error("Add a readable source to run the renewal review.");
                    const row = rows.find((r) => r.document.passages.length);
                    if (row) await rpc("library_open_passage", { folderId, path: row.document.relativePath, ...row.document.passages[0] });
                    setJobResults((p) => [...p, `${recipeName || "Renewal review"} ready · Read ${rows.length} sources. ${row ? "Opened a cited clause." : "No renewal clause found."}`]);
                  } catch (e) { setJobResults((p) => [...p, `${recipeName || "Renewal review"} needs attention · ${errText(e)}`]); }
                }
              })}>Check selected jobs</button>
              <ul aria-live="polite">{jobResults.map((r) => <li key={r}>{r}</li>)}</ul>
            </section>
            {native && <RecipeDraftSection onSaved={async (r) => { setRecipes(await rpc<Recipe[]>("recipe_list")); setRecipeName(r.title); setReport([]); setJobResults([]); }} />}
          </Disclosure>
          {failure && <p role="alert">{failure}</p>}
          <p role="status" aria-live="polite">{busy ? "Working…" : status}</p>
        </>
      )}
    </div>
  );
}
