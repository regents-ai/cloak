import { lazy, Suspense, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { cloakIpc, isTauriRuntime, pickFolderDialog } from "../lib/ipc";
import type { RagFolderDto, RagHitDto } from "../types/cloak";
import OfflineData from "../components/OfflineData";
import { Disclosure, SegmentedControl } from "../components/Controls";
import { PrivateInboxPanel } from "../components/PrivateInboxPanel";
import { AiProfilePanel } from "../components/AiProfilePanel";

import { RecipeDraftView, type Recipe } from "./RecipeDraftView";

const WebsitesView = lazy(() => import("./WebsitesView"));
const WindowsWorkspaceTools = lazy(() => import("./WindowsWorkspaceTools"));

export type LibraryTab = "library" | "websites" | "voice" | "inbox" | "profile" | "offline";

type Passage = {citation: string; text: string};
type Source = {relativePath: string; passages: Passage[]};
type LibraryAnswer = {method: "textSearch" | "modelSelection"; passages: RagHitDto[]};
type ReportRow = {document: Source; hadText: boolean};

export default function LibraryView({
  folders,
  refresh,
  localModel = "",
  requestedTab,
  onOpenInChat,
  onAnnounce,
}: {
  folders: RagFolderDto[];
  refresh: () => Promise<RagFolderDto[]>;
  localModel?: string;
  requestedTab?: { tab: LibraryTab; seq: number } | null;
  onOpenInChat?: (text: string) => void;
  onAnnounce?: (msg: string) => void;
}) {
  const [tab, setTab] = useState<LibraryTab>(requestedTab?.tab ?? "library");
  useEffect(() => {
    if (requestedTab) setTab(requestedTab.tab);
  }, [requestedTab]);
  const [showBackupsAndReadiness, setShowBackupsAndReadiness] = useState(false);
  const [selected, select] = useState("");
  const [question, setQuestion] = useState("");
  const [passphrase, setPassphrase] = useState("");
  const [v2Passphrase, setV2Passphrase] = useState("");
  const [v2IncludeInbox, setV2IncludeInbox] = useState(true);
  const [v2MergeProfile, setV2MergeProfile] = useState(true);
  const [v2Summary, setV2Summary] = useState("");
  const [busy, setBusy] = useState(false);
  const [status, setStatus] = useState("");
  const [failure, setFailure] = useState("");
  const [checkSearch, setCheckSearch] = useState(true);
  const [checkRenewal, setCheckRenewal] = useState(true);
  const [jobResults, setJobResults] = useState<string[]>([]);
  const [hits, setHits] = useState<RagHitDto[]>([]);
  const [report, setReport] = useState<ReportRow[]>([]);
  const [original, setOriginal] = useState<{name:string; citation:string; text:string} | null>(null);
  const folderId = folders.find(f => f.id === selected)?.id ?? folders[0]?.id ?? "";
  const native = isTauriRuntime();
  const [recipes, setRecipes] = useState<Recipe[]>([]);
  const [recipeName, setRecipeName] = useState("");
  useEffect(() => {
    if (native) void invoke<Recipe[]>("recipe_list").then(setRecipes).catch(e=>setFailure(String(e)));
  }, [native]);
  useEffect(() => {
    setReport([]); setHits([]); setOriginal(null); setJobResults([]);
  }, [folderId]);

  async function run(operation: () => Promise<void>) {
    if (busy) return;
    setBusy(true); setStatus(""); setFailure("");
    try { await operation(); }
    catch (error) { setFailure(String(error)); }
    finally { setBusy(false); }
  }
  function clearResults() { setOriginal(null); setHits([]); setReport([]); }
  function find() {
    return run(async () => {
      clearResults();
      const matches = await invoke<RagHitDto[]>("library_search", {folderId, question});
      setHits(matches);
      setStatus(matches.length ? `${matches.length} matching passages.` : "No matching passages in this collection.");
    });
  }
  function askLocal() {
    return run(async () => {
      clearResults();
      const answer = await invoke<LibraryAnswer>("library_ask_local", {folderId, question});
      setHits(answer.passages);
      if (answer.method === "textSearch") {
        const result = answer.passages.length ? "Showing matching passages." : "No matching passages.";
        setStatus(`SmolLM2 uses Library text search. ${result} For model-selected passages, start Qwen3 4B in Local Models.`);
      } else {
        setStatus(answer.passages.length ? "The local model selected these original passages." : "No supporting passage was found.");
      }
    });
  }
  function renewals() {
    return run(async () => {
      clearResults();
      const rows = await invoke<ReportRow[]>("library_renewal", {folderId, recipeName: recipeName || null});
      setReport(rows);
      setStatus(rows.length ? `Reviewed ${rows.length} source files.` : "No indexed source files in this collection.");
    });
  }
  function source(name: string, passage: Passage) {
    return <button type="button" className="cloak-btn-secondary" disabled={busy} onClick={() => run(async () => {
      setOriginal(null);
      const text = await invoke<string>("library_open_passage", {folderId, path: name, ...passage});
      setOriginal({name, citation: passage.citation, text});
    })}>{name} · {passage.citation}</button>;
  }

  const notify = (msg: string) => {
    setStatus(msg);
    onAnnounce?.(msg);
  };

  return <div className="mx-auto max-w-[820px] space-y-5 pb-8">
    <div className="flex flex-wrap items-center justify-between gap-4">
      <h1 className="text-2xl font-semibold">Library</h1>
      {tab === "library" && (
        <button className="cloak-btn-secondary" disabled={busy || !native} onClick={() => run(async () => {
          const path = await pickFolderDialog();
          if (!path) return;
          const added = await cloakIpc.addRagFolder(path);
          await refresh(); select(added.id); setStatus(`Added ${added.name}.`);
        })}>Add folder</button>
      )}
    </div>
    <div className="max-w-[740px]">
      <SegmentedControl<LibraryTab>
        ariaLabel="Library section"
        value={tab}
        onChange={setTab}
        options={[
          { value: "library", label: "Library" },
          { value: "websites", label: "Websites" },
          { value: "voice", label: "Voice & Media" },
          { value: "inbox", label: "Private Inbox" },
          { value: "profile", label: "AI Profile" },
          { value: "offline", label: "Offline Packs" },
        ]}
      />
    </div>
    {tab === "websites" && (
      <Suspense fallback={<p role="status">Opening Websites…</p>}>
        <WebsitesView localModel={localModel} />
      </Suspense>
    )}
    {tab === "voice" && (
      <Suspense fallback={<p role="status">Opening Voice &amp; Media…</p>}>
        <WindowsWorkspaceTools
          folders={folders}
          onOpenInChat={onOpenInChat ?? (() => {})}
        />
      </Suspense>
    )}
    {tab === "inbox" && (
      <PrivateInboxPanel
        folders={folders}
        onPromoted={() => void refresh()}
        onAnnounce={notify}
      />
    )}
    {tab === "profile" && <AiProfilePanel onAnnounce={notify} />}
    {tab === "offline" && <OfflineData folders={folders} refresh={refresh} />}
    {tab === "library" && <>
    {!native && <p>Open the Cloak desktop app to work with local folders.</p>}
    <section className="cloak-card space-y-3 p-5">
      <label className="block space-y-1.5"><span className="block text-[12.5px] font-medium">Collection</span>
        <select className="cloak-input" value={folderId} disabled={busy || !folders.length || !native} onChange={e => {select(e.target.value); setStatus("");}}>
          {!folders.length && <option value="">Add a folder to begin</option>}
          {folders.map(f => <option key={f.id} value={f.id}>{f.name}</option>)}
        </select>
      </label>
      {recipes.length > 0 && <label className="block"><span>Recipe</span>
        <select className="cloak-input" disabled={busy} value={recipeName} onChange={e=>{setRecipeName(e.target.value);setReport([]);setJobResults([]);}}>
          <option value="">Renewal review</option>
          {recipes.map(recipe=><option key={recipe.title}>{recipe.title}</option>)}
        </select>
      </label>}
      <form className="space-y-2" onSubmit={e => {e.preventDefault(); void find();}}>
        <label className="block space-y-1.5"><span className="block text-[12.5px] font-medium">Search question</span>
          <input className="cloak-input" value={question} onChange={e => setQuestion(e.target.value)} placeholder="Search this collection" />
        </label>
        <div className="flex flex-wrap gap-2">
          <button type="submit" className="cloak-btn-primary" disabled={!native || busy || !folderId || !question.trim()}>Search</button>
          <button type="button" className="cloak-btn-secondary" disabled={!native || busy || !folderId || !question.trim()} onClick={askLocal}>Ask local model</button>
          <button type="button" className="cloak-btn-secondary" disabled={!native || busy || !folderId} onClick={renewals}>{recipeName ? "Run recipe" : "Renewal report"}</button>
        </div>
      </form>
      {hits.map((h,i) => <article className="space-y-2" key={i}>{source(h.relativePath,{citation:h.citation, text:h.snippet})}
        <p className="whitespace-pre-wrap break-words text-sm">{h.snippet}</p></article>)}
      {report.map(({document,hadText}) => <article className="space-y-2" key={document.relativePath}>
        <h3 className="font-semibold">{document.relativePath}</h3>
        {!document.passages.length && <p>{hadText ? "No matching clause found in indexed passages. Review the original." : "No readable passages. Review the original."}</p>}
        {document.passages.map((p,i) => <div className="space-y-2" key={i}>{source(document.relativePath,p)}
          <p className="whitespace-pre-wrap break-words text-sm">{p.text}</p></div>)}
      </article>)}
      {original && <section aria-label="Original passage" className="space-y-2 rounded border p-4">
        <h3 className="font-semibold">Original passage</h3><p>{original.name} · {original.citation}</p>
        <blockquote className="whitespace-pre-wrap break-words">{original.text}</blockquote>
        <button className="cloak-btn-secondary" onClick={() => setOriginal(null)}>Close passage</button>
      </section>}
    </section>
    <Disclosure
      title="Backups, Recipes & Offline Readiness"
      subtitle="Encrypted .cloaklibrary v2 archives and offline checks"
      open={showBackupsAndReadiness}
      onToggle={() => setShowBackupsAndReadiness((v) => !v)}
    >
    <section className="cloak-card space-y-3 p-5">
      <h2 className="font-semibold">Encrypted collection</h2>
      <label className="block space-y-1.5"><span className="block text-[12.5px] font-medium">Archive passphrase</span>
        <input className="cloak-input" type="password" autoComplete="off" value={passphrase} onChange={e=>setPassphrase(e.target.value)} />
      </label>
      <p className="text-sm">Use at least 12 characters for a new archive. Restoring creates a new folder.</p>
      <div className="flex flex-wrap gap-2">
        <button className="cloak-btn-secondary" disabled={!native || busy || !folderId || !passphrase} onClick={()=>run(async()=>{
          if (await invoke<boolean>("library_export",{folderId,password:passphrase})) {setStatus("Encrypted collection saved."); setPassphrase("");}
        })}>Export collection…</button>
        <button className="cloak-btn-secondary" disabled={!native || busy || !passphrase} onClick={()=>run(async()=>{
          const restored = await invoke<RagFolderDto|null>("library_restore",{password:passphrase});
          if (restored) {await refresh(); select(restored.id); setPassphrase(""); setStatus(`Restored ${restored.name}.`);}
        })}>Restore collection…</button>
      </div>
    </section>
    <section className="cloak-card space-y-3 p-5">
      <h2 className="font-semibold">Encrypted Intelligence Backup (v2)</h2>
      <p className="text-sm">
        Seal your Portable AI Profile, local Memory (USER.md &amp; MEMORY.md), Projects, Recipes, and optional Private Inbox into a password-encrypted v2 <code>.cloaklibrary</code> archive wire-compatible with macOS.
      </p>
      <label className="block space-y-1.5"><span className="block text-[12.5px] font-medium">Intelligence archive passphrase</span>
        <input className="cloak-input" type="password" autoComplete="off" value={v2Passphrase} onChange={e=>setV2Passphrase(e.target.value)} placeholder="At least 12 characters" />
      </label>
      <div className="flex flex-wrap gap-4 text-sm">
        <label className="flex items-center gap-2"><input type="checkbox" checked={v2IncludeInbox} onChange={e=>setV2IncludeInbox(e.target.checked)} disabled={busy}/>Include Private Inbox on export</label>
        <label className="flex items-center gap-2"><input type="checkbox" checked={v2MergeProfile} onChange={e=>setV2MergeProfile(e.target.checked)} disabled={busy}/>Merge profile entries on restore</label>
      </div>
      <div className="flex flex-wrap gap-2">
        <button type="button" className="cloak-btn-primary" disabled={!native || busy || v2Passphrase.length < 12} onClick={()=>run(async()=>{
          const res = await invoke<{saved:boolean; profileItems:number; projects:number; recipes:number; inboxItems:number}>("export_intelligence_backup_v2",{password:v2Passphrase, includeInbox:v2IncludeInbox});
          if (res.saved) {
            setV2Passphrase("");
            const msg = `Saved v2 intelligence backup (${res.profileItems} profile, ${res.projects} projects, ${res.recipes} recipes, ${res.inboxItems} inbox).`;
            setV2Summary(msg);
            notify(msg);
          }
        })}>Export intelligence backup…</button>
        <button type="button" className="cloak-btn-secondary" disabled={!native || busy || !v2Passphrase} onClick={()=>run(async()=>{
          const res = await invoke<{restored:boolean; archiveVersion:number; profileItemsRestored:number; memoryRestored:boolean; projectsRestored:number; recipesRestored:number; inboxItemsRestored:number}>("restore_intelligence_backup_v2",{password:v2Passphrase, mergeProfile:v2MergeProfile});
          if (res.restored) {
            setV2Passphrase("");
            const msg = `Restored v${res.archiveVersion} backup (${res.profileItemsRestored} profile, ${res.memoryRestored ? "memory, " : ""}${res.projectsRestored} projects, ${res.recipesRestored} recipes, ${res.inboxItemsRestored} inbox).`;
            setV2Summary(msg);
            notify(msg);
          }
        })}>Restore intelligence backup…</button>
      </div>
      {v2Summary && <p className="text-sm">{v2Summary}</p>}
    </section>
    <section className="cloak-card space-y-3 p-5">
      <h2 className="font-semibold">Offline readiness</h2>
      <p className="text-sm">Run these checks on the selected collection before disconnecting.</p>
      <label className="flex gap-2"><input type="checkbox" checked={checkSearch} onChange={e=>setCheckSearch(e.target.checked)} disabled={busy}/>Document search</label>
      <label className="flex gap-2"><input type="checkbox" checked={checkRenewal} onChange={e=>setCheckRenewal(e.target.checked)} disabled={busy}/>{recipeName || "Renewal review"}</label>
      <button className="cloak-btn-secondary" disabled={!native || busy || !folderId || !(checkSearch || checkRenewal)} onClick={()=>run(async()=>{
        setJobResults([]);
        if (checkSearch) {
          try {
            if (!question.trim()) throw new Error("Enter a search question that should match a source.");
            const matches = await invoke<RagHitDto[]>("library_search", {folderId,question});
            const match = matches[0];
            if (!match) throw new Error("No source matched the question.");
            await invoke("library_open_passage", {folderId, path:match.relativePath,citation:match.citation,text:match.snippet});
            setJobResults(previous=>[...previous,"Document search ready · Opened the matching original passage."]);
          } catch (error) { setJobResults(previous=>[...previous,`Document search needs attention · ${String(error)}`]); }
        }
        if (checkRenewal) {
          try {
            const rows = await invoke<ReportRow[]>("library_renewal", {folderId, recipeName: recipeName || null});
            if (!rows.some(row=>row.hadText)) throw new Error("Add a readable source to run the renewal review.");
            const row = rows.find(row=>row.document.passages.length);
            if (row) {
              const passage = row.document.passages[0];
              await invoke("library_open_passage", {folderId, path:row.document.relativePath, ...passage});
            }
            setJobResults(previous=>[...previous,`${recipeName || "Renewal review"} ready · Read ${rows.length} sources. ${row ? "Opened a cited clause." : "No renewal clause found."}`]);
          } catch (error) { setJobResults(previous=>[...previous,`${recipeName || "Renewal review"} needs attention · ${String(error)}`]); }
        }
      })}>Check selected jobs</button>
      <ul aria-live="polite">{jobResults.map(result=><li key={result}>{result}</li>)}</ul>
    </section>
    {native && <RecipeDraftView onSaved={async recipe=>{
      setRecipes(await invoke<Recipe[]>("recipe_list")); setRecipeName(recipe.title); setReport([]); setJobResults([]);
    }}/>}
    </Disclosure>
    {failure && <p role="alert">{failure}</p>}
    <p role="status" aria-live="polite">{busy ? "Working…" : status}</p>
    </>}
  </div>;
}
