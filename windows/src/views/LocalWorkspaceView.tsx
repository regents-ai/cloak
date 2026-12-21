import { lazy, Suspense, useCallback, useEffect, useState } from "react";
import { ShieldCheck } from "lucide-react";
import { cloakIpc, isTauriRuntime, pickFolderDialog, plural } from "../lib/ipc";
import { rpc } from "../lib/rpc";
import { errText, formatInt } from "../lib/format";
import { useAsyncAction, useNotifiedAction, useSeqGuard } from "../lib/hooks";
import { deviceNoun } from "../lib/platform";
import { localPillarsForPlatform, pillarForLocalPage, type LocalPage, type LocalPillar } from "../lib/navigation";
import { SECURITY_PROFILE_META, formatRelativeTime, type AppSettingsPatch, type AppStateSnapshot, type DiscoveredLocalServerDto, type KnowledgeSnapshotMeta, type RagFolderDto, type RagHitDto } from "../types/cloak";
import { ChoicePills, Disclosure, SegmentedControl, StatusPill } from "../components/Controls";
import { CopyButton, FormRow, ItemRow, KvList, MetricStrip, SectionCard, StatusNote, SubtlePanel, ToggleRow } from "../components/primitives";

const LocalModelsView = lazy(() => import("./LocalModelsView").then((m) => ({ default: m.LocalModelsView })));
const LocalFoldersSection = lazy(() => import("./LocalModelsView").then((m) => ({ default: m.LocalFoldersSection })));
const ModelSwarmHub = lazy(() => import("../components/ModelSwarmHub").then((m) => ({ default: m.ModelSwarmHub })));
const OfflineData = lazy(() => import("../components/OfflineData"));
const PrivateInboxPanel = lazy(() => import("../components/PrivateInboxPanel").then((m) => ({ default: m.PrivateInboxPanel })));
const AiProfilePanel = lazy(() => import("../components/AiProfilePanel").then((m) => ({ default: m.AiProfilePanel })));
const SecretsBrokerPane = lazy(() => import("../components/SecretsBrokerPane").then((m) => ({ default: m.SecretsBrokerPane })));
const WebsitesView = lazy(() => import("./WebsitesView"));
const WindowsWorkspaceTools = lazy(() => import("./WindowsWorkspaceTools"));
const ProjectsModal = lazy(() => import("../components/ProjectsModal").then((m) => ({ default: m.ProjectsModal })));
const KnowledgeHistoryModal = lazy(() => import("../components/KnowledgeHistoryModal").then((m) => ({ default: m.KnowledgeHistoryModal })));
const LocalMemoryModal = lazy(() => import("../components/LocalMemoryModal").then((m) => ({ default: m.LocalMemoryModal })));

type Recipe = { title: string; phrases: string[] };
type RecipePreview = { id: string; message: string; model: string; tor: boolean; requireSignature: boolean };
type Passage = { citation: string; text: string };
type ReportRow = { document: { relativePath: string; passages: Passage[] }; hadText: boolean };
type LibraryAnswer = { method: "textSearch" | "modelSelection"; passages: RagHitDto[] };
const SNAPSHOT_KIND_LABELS: Record<string, string> = { memory: "Memory", profile: "AI Profile", inbox: "Private Inbox", projects: "Projects", combined: "All local data" };

function RecipeDraftSection({ onSaved }: { onSaved: (recipe: Recipe) => Promise<void> }) {
  const [brief, setBrief] = useState(""), [preview, setPreview] = useState<RecipePreview | null>(null), [draft, setDraft] = useState<Recipe | null>(null), [message, setMessage] = useState("");
  const act = useAsyncAction(async (job: () => Promise<void>) => { setMessage(""); await job(); }, setMessage);
  return (
    <details className="cloak-card space-y-3 p-5">
      <summary className="block w-full cursor-pointer font-semibold">Draft a recipe with NEAR</summary>
      <FormRow label="Recipe brief" htmlFor="recipe-brief"><textarea id="recipe-brief" className="cloak-input w-full" value={brief} disabled={act.busy} maxLength={2000} onChange={(e) => { setBrief(e.target.value); setPreview(null); setDraft(null); setMessage(""); }} /></FormRow>
      <button type="button" className="cloak-btn-secondary" disabled={act.busy || !brief.trim()} onClick={() => void act.run(async () => { setDraft(null); setPreview(null); setPreview(await rpc<RecipePreview>("recipe_review", { brief })); })}>Review outgoing message</button>
      {preview && <section aria-label="Outgoing recipe request" className="space-y-2"><p>NEAR · {preview.model} · {preview.tor ? "Through Tor" : "Direct connection"}{preview.requireSignature ? " · Signature required" : ""}</p><pre className="whitespace-pre-wrap break-words text-sm">{preview.message}</pre><button type="button" className="cloak-btn-primary" disabled={act.busy} onClick={() => void act.run(async () => { const next = await rpc<Recipe>("recipe_send", { id: preview.id, brief }); setDraft(next); setPreview(null); })}>Send reviewed message</button></section>}
      {draft && (
        <section aria-label="Review recipe" className="space-y-2">
          <FormRow label="Recipe title" htmlFor="recipe-title"><input id="recipe-title" className="cloak-input w-full" value={draft.title} maxLength={80} onChange={(e) => setDraft({ ...draft, title: e.target.value })} /></FormRow>
          <FormRow label="Search phrases, one per line" htmlFor="recipe-phrases" hint="Up to 12 lines, max 100 chars each"><textarea id="recipe-phrases" className="cloak-input w-full" value={draft.phrases.join("\n")} onChange={(e) => setDraft({ ...draft, phrases: e.target.value.split("\n") })} /></FormRow>
          <button type="button" className="cloak-btn-primary" disabled={act.busy} onClick={() => void act.run(async () => { await rpc("recipe_save", { recipe: draft }); await onSaved(draft); setDraft(null); setMessage("Recipe saved on this PC."); })}>Save recipe</button>
        </section>
      )}
      <p aria-live="polite">{act.busy ? "Working…" : message}</p>
    </details>
  );
}

function MemoryProjectsSection({ state, folders, onStateUpdated, onUpdateSettings, onAnnounce }: {
  state: AppStateSnapshot; folders: RagFolderDto[]; onStateUpdated: (next: AppStateSnapshot) => void; onUpdateSettings: (patch: AppSettingsPatch, msg?: string) => Promise<void>; onAnnounce: (msg: string) => void;
}) {
  const [modal, setModal] = useState<null | "memory" | "projects" | "history">(null), [snapshots, setSnapshots] = useState<KnowledgeSnapshotMeta[]>([]);
  const act = useAsyncAction(async (fn: () => Promise<void>) => fn(), onAnnounce);
  const loadSnaps = useCallback(() => { void cloakIpc.listKnowledgeSnapshots().then(setSnapshots, () => {}); }, []);
  useEffect(loadSnaps, [loadSnaps]);

  const rows = [
    { id: null as string | null, name: "All folders (Default)", sub: "Uses your global approved folders and Firewall private words." },
    ...state.projectProfiles.map((p) => ({ id: p.id, name: p.name, sub: [p.approvedFolders.length ? plural(p.approvedFolders.length, "folder", "folders") : "All folders", p.privateTerms && "Extra private words", p.localNotes && "Local notes"].filter(Boolean).join(" · ") })),
  ];
  return (
    <div className="space-y-4">
      <SectionCard headingId="memory-projects-heading" title="Memory & Projects" className="p-5 space-y-4"
        subtitle="Keep per-project folders, Firewall words, and Hermes-compatible memory in one place with version rollback."
        actions={<><button type="button" disabled={act.busy} className="cloak-btn-secondary" onClick={() => void act.run(async () => { const c = await cloakIpc.captureKnowledgeSnapshot("combined", "Manual checkpoint"); loadSnaps(); onAnnounce(`Saved checkpoint "${c.label}"`); })}>Save Checkpoint</button><button type="button" className="cloak-btn-primary" onClick={() => setModal("history")}>Version History…</button></>}>
        <div className="space-y-2">
          <div className="flex items-center justify-between gap-2"><h3 className="text-[13px] font-semibold">Projects</h3><button type="button" className="cloak-btn-secondary" onClick={() => setModal("projects")}>Manage Projects…</button></div>
          <div className="cloak-subtle divide-y divide-hairline">{rows.map((r) => (
            <button key={r.id ?? "all"} type="button" disabled={act.busy} onClick={() => void act.run(async () => { const next = await cloakIpc.setActiveProjectProfile(r.id); onStateUpdated(next); onAnnounce(`Active project: ${r.id ? next.projectProfiles.find((p) => p.id === r.id)?.name ?? "Project" : "All folders"}`); })} className="flex w-full items-center justify-between gap-3 px-3.5 py-2.5 text-left cursor-pointer hover:bg-hover">
              <div className="min-w-0"><p className="text-[13px] font-medium truncate" title={r.name}>{r.name}</p><p className="text-[11.5px] text-sec truncate" title={r.sub}>{r.sub}</p></div>
              {state.activeProjectId === r.id && <StatusPill tone="green">Active</StatusPill>}
            </button>
          ))}</div>
        </div>
      </SectionCard>
      <SectionCard headingId="local-memory-card-heading" title="Local Memory & Profile Context" subtitle={`Shared only with Local AI on this ${deviceNoun(state.platform)}. Never sent to cloud providers.`} actions={<button type="button" className="cloak-btn-secondary" onClick={() => setModal("memory")}>Edit Memory…</button>} className="p-5 space-y-3">
        <ToggleRow title="Local memory" description="Adds your local profile and notes to Local AI turns." checked={state.localUseMemory} onChange={(v) => void onUpdateSettings({ localUseMemory: v })} />
        <ToggleRow bordered title="Portable AI Profile" description="Includes approved categories from your Portable AI Profile in Local AI turns (never sent to cloud providers)." checked={state.localUseAiProfile ?? true} onChange={(v) => void onUpdateSettings({ localUseAiProfile: v })} />
        <ToggleRow bordered title="Sync with Hermes" description={`Mirrors your local memory with Hermes on this ${deviceNoun(state.platform)}.`} checked={state.localSyncHermesMemory} onChange={(v) => void onUpdateSettings({ localSyncHermesMemory: v })} />
      </SectionCard>
      <SectionCard headingId="recent-snapshots-heading" title="Recent Snapshots" className="p-5 space-y-2.5" actions={<button type="button" className="cloak-btn-secondary" onClick={() => setModal("history")}>Browse All ({formatInt(snapshots.length)})…</button>}>
        {!snapshots.length ? <p className="text-[12.5px] text-sec">Snapshots appear here automatically whenever you edit Memory, Projects, or your AI Profile.</p> : (
          <div className="cloak-subtle divide-y divide-hairline">{snapshots.slice(0, 3).map((s) => <ItemRow key={s.id} className="px-3.5 py-2.5" primary={s.label} secondary={`${formatRelativeTime(s.createdAt)} · ${SNAPSHOT_KIND_LABELS[s.kind] ?? s.kind}`} actions={<button type="button" className="cloak-btn-secondary shrink-0" onClick={() => setModal("history")}>Restore…</button>} />)}</div>
        )}
      </SectionCard>
      <Suspense fallback={null}>
        {modal === "memory" && <LocalMemoryModal open onAnnounce={(m) => { onAnnounce(m); loadSnaps(); }} onClose={() => setModal(null)} />}
        {modal === "projects" && <ProjectsModal open state={state} ragFolders={folders} onStateUpdated={(next) => { onStateUpdated(next); loadSnaps(); }} onAnnounce={onAnnounce} onClose={() => setModal(null)} />}
        {modal === "history" && <KnowledgeHistoryModal open onClose={() => setModal(null)} onRestored={() => { loadSnaps(); onAnnounce("Restored local knowledge snapshot."); }} />}
      </Suspense>
    </div>
  );
}

export default function LocalWorkspaceView({
  state, localServers, folders, liveGrantCount = 0, refreshServers, refreshFolders, requestedPage, onStateUpdated, onUpdateSettings, onOpenInChat, onOpenLocalChat, onOpenAppsTab, onAnnounce,
}: {
  state: AppStateSnapshot; localServers: DiscoveredLocalServerDto[]; folders: RagFolderDto[]; liveGrantCount?: number;
  refreshServers: () => Promise<DiscoveredLocalServerDto[]>; refreshFolders: () => Promise<RagFolderDto[]>;
  requestedPage?: { page: LocalPage; seq: number } | null; onStateUpdated: (next: AppStateSnapshot) => void;
  onUpdateSettings: (patch: AppSettingsPatch, msg?: string) => Promise<void>; onOpenInChat: (text: string) => void; onOpenLocalChat: () => void;
  onOpenAppsTab: (tab: "apps" | "activity" | "permissions") => void; onAnnounce: (msg: string) => void;
}) {
  const [page, setPage] = useState<LocalPage>(requestedPage?.page ?? "models"), [selected, select] = useState(""), [question, setQuestion] = useState(""), [passphrase, setPassphrase] = useState("");
  const [v2, setV2] = useState({ passphrase: "", includeInbox: true, mergeProfile: true, summary: "" });
  const [checks, setChecks] = useState({ search: true, renewal: true }), [jobResults, setJobResults] = useState<string[]>([]), [hits, setHits] = useState<RagHitDto[]>([]), [report, setReport] = useState<ReportRow[]>([]);
  const [original, setOriginal] = useState<{ name: string; citation: string; text: string } | null>(null), [recipes, setRecipes] = useState<Recipe[]>([]), [recipeName, setRecipeName] = useState(""), [showTools, setShowTools] = useState(false), [suggestModels, setSuggestModels] = useState(false);

  const op = useNotifiedAction(onAnnounce), folderSeq = useSeqGuard();
  const pillars = localPillarsForPlatform(state.platform), activePillar: LocalPillar = pillarForLocalPage(page), pillarMeta = pillars.find((p) => p.id === activePillar) ?? pillars[0];
  const folderId = folders.find((f) => f.id === selected)?.id ?? folders[0]?.id ?? "", native = isTauriRuntime();
  useEffect(() => { if (requestedPage) setPage(requestedPage.page); }, [requestedPage]);
  useEffect(() => { if (native) void rpc<Recipe[]>("recipe_list").then(setRecipes).catch((e) => op.setError(errText(e))); }, [native]);
  useEffect(() => { folderSeq.invalidate(); setReport([]); setHits([]); setOriginal(null); setJobResults([]); }, [folderId, folderSeq]);

  const clearRes = () => { setOriginal(null); setHits([]); setReport([]); setSuggestModels(false); }, notify = (m: string) => { op.setNotice(m); onAnnounce(m); };
  const sourceBtn = (name: string, p: Passage) => <button type="button" className="cloak-btn-secondary max-w-full text-left [overflow-wrap:anywhere]" disabled={op.busy} onClick={() => { const seq = folderSeq.next(); void op.run(async () => { setOriginal(null); const text = await rpc<string>("library_open_passage", { folderId, path: name, ...p }); if (folderSeq.isCurrent(seq)) setOriginal({ name, citation: p.citation, text }); }); }}>{name} · {p.citation}</button>;
  const FolderSelect = ({ empty }: { empty: string }) => <FormRow label="Collection" htmlFor="local-collection-select"><select id="local-collection-select" className="cloak-input w-full max-w-full min-w-0" value={folderId} disabled={op.busy || !folders.length || !native} onChange={(e) => { select(e.target.value); op.clearNotice(); }}>{!folders.length && <option value="">{empty}</option>}{folders.map((f) => <option key={f.id} value={f.id}>{f.name}</option>)}</select></FormRow>;
  const activeProject = state.projectProfiles.find((p) => p.id === state.activeProjectId) ?? null;

  return (
    <div className="mx-auto max-w-[860px] space-y-4 pb-8">
      <header className="space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <h1 className="text-[22px] font-semibold tracking-tight">Local</h1>
          {page === "library" && <button type="button" className="cloak-btn-secondary" disabled={op.busy || !native} onClick={() => void op.run(async () => { const p = await pickFolderDialog(); if (!p) return; const a = await cloakIpc.addRagFolder(p); await refreshFolders(); select(a.id); return `Added ${a.name}.`; })}>Add folder</button>}
        </div>
        <div className="max-w-[760px]"><SegmentedControl<LocalPillar> ariaLabel="Local section" value={activePillar} onChange={(next) => { const t = pillars.find((p) => p.id === next); if (t && next !== activePillar) setPage(t.defaultPage); }} options={pillars.map((p) => ({ value: p.id, label: p.label }))} /></div>
        {pillarMeta.subPages.length > 1 && <ChoicePills ariaLabel={`${pillarMeta.label} pages`} role="radiogroup" itemRole="radio" value={page} onChange={setPage} options={pillarMeta.subPages.map((sub) => ({ value: sub.id, label: sub.label }))} />}
      </header>

      <Suspense fallback={null}>
        {page === "models" && <LocalModelsView
          state={state} localServers={localServers} onRefreshServers={refreshServers} onStateUpdated={onStateUpdated}
          onOpenLocalChat={onOpenLocalChat} onOpenSwarm={() => setPage("swarm")} onAnnounce={onAnnounce}
          onOpenBio={() => void cloakIpc.openBio().catch((e) => onAnnounce(errText(e)))}
        />}
        {page === "swarm" && <ModelSwarmHub state={state} onOpenLocalChat={onOpenLocalChat} onAnnounce={onAnnounce} />}
        {page === "websites" && <WebsitesView localModel={state.defaultModel} localServerUrl={state.localServerUrl} onAnnounce={onAnnounce} />}
        {page === "voice" && <WindowsWorkspaceTools platform={state.platform} folders={folders} onOpenInChat={onOpenInChat} onOpenModels={() => setPage("models")} onOpenLibrary={() => setPage("library")} />}
        {page === "inbox" && <PrivateInboxPanel folders={folders} onPromoted={() => void refreshFolders()} onAnnounce={notify} />}
        {page === "aiProfile" && <AiProfilePanel onAnnounce={notify} />}
        {page === "secretsBroker" && <SecretsBrokerPane state={state} onAnnounce={notify} />}
        {page === "datasets" && <OfflineData folders={folders} refresh={refreshFolders} />}
      </Suspense>

      {page === "memoryProjects" && <MemoryProjectsSection state={state} folders={folders} onStateUpdated={onStateUpdated} onUpdateSettings={onUpdateSettings} onAnnounce={onAnnounce} />}

      {page === "localAccess" && (
        <div className="space-y-4">
          <SubtlePanel className="flex items-center gap-2.5 p-3.5 text-[12.5px] text-sec"><ShieldCheck aria-hidden="true" className="h-4 w-4 shrink-0 text-ok" /><span>Only Local chats use what you turn on here. NEAR AI, Cloud AI, and Anon Inference never read it.</span></SubtlePanel>
          <SectionCard headingId="local-access-context-heading" title="Context" className="p-5 space-y-3">
            <ToggleRow title={`Share basic ${deviceNoun(state.platform)} info`} description={`Gives Local AI the time, this ${deviceNoun(state.platform)}'s model, chip, memory, ${state.platform === "linux" ? "Linux distro" : "Windows version"} and free disk space. Never usernames, serials or network addresses.`} checked={state.localShareMachineInfo} onChange={(v) => void onUpdateSettings({ localShareMachineInfo: v })} />
            <ToggleRow bordered title="Portable AI Profile" description="Shares approved items from selected AI Profile categories with Local chats." checked={state.localUseAiProfile ?? true} onChange={(v) => void onUpdateSettings({ localUseAiProfile: v })} />
            <ToggleRow bordered title="Local memory" description="Adds your local profile and notes to Local AI turns." checked={state.localUseMemory} onChange={(v) => void onUpdateSettings({ localUseMemory: v })} />
          </SectionCard>
          <Suspense fallback={null}><LocalFoldersSection platform={state.platform} ragFolders={folders} onRefreshRag={refreshFolders} onAnnounce={onAnnounce} /></Suspense>
        </div>
      )}

      {page === "archive" && (
        <div className="space-y-4">
          <SectionCard title="Encrypted collection" className="p-5 space-y-3">
            <FolderSelect empty="Add a folder in Files & Search first" />
            <FormRow label="Archive passphrase" htmlFor="local-archive-passphrase" hint="Use at least 12 characters for a new archive. Restoring creates a new folder."><input id="local-archive-passphrase" className="cloak-input" type="password" autoComplete="off" value={passphrase} onChange={(e) => setPassphrase(e.target.value)} /></FormRow>
            <div className="flex flex-wrap gap-2">
              <button type="button" className="cloak-btn-secondary" disabled={!native || op.busy || !folderId || !passphrase} onClick={() => void op.run(async () => { if (await rpc<boolean>("library_export", { folderId, password: passphrase })) { setPassphrase(""); return "Encrypted collection saved."; } })}>Export collection…</button>
              <button type="button" className="cloak-btn-secondary" disabled={!native || op.busy || !passphrase} onClick={() => void op.run(async () => { const r = await rpc<RagFolderDto | null>("library_restore", { password: passphrase }); if (r) { await refreshFolders(); select(r.id); setPassphrase(""); return `Restored ${r.name}.`; } })}>Restore collection…</button>
            </div>
          </SectionCard>
          <SectionCard title="Encrypted Backup" className="p-5 space-y-3" subtitle={<>Seal your Portable AI Profile, local memory, Projects, Recipes, and optional Private Inbox into a password-encrypted <code className="font-mono-cloak">.cloaklibrary</code> backup compatible with macOS.</>}>
            <FormRow label="Backup passphrase" htmlFor="local-v2-archive-passphrase"><input id="local-v2-archive-passphrase" className="cloak-input" type="password" autoComplete="off" value={v2.passphrase} onChange={(e) => setV2((p) => ({ ...p, passphrase: e.target.value }))} placeholder="At least 12 characters" /></FormRow>
            <div className="flex flex-wrap gap-4 text-[13px]">
              <label className="flex items-center gap-2"><input type="checkbox" checked={v2.includeInbox} onChange={(e) => setV2((p) => ({ ...p, includeInbox: e.target.checked }))} disabled={op.busy} />Include Private Inbox on export</label>
              <label className="flex items-center gap-2"><input type="checkbox" checked={v2.mergeProfile} onChange={(e) => setV2((p) => ({ ...p, mergeProfile: e.target.checked }))} disabled={op.busy} />Merge profile entries on restore</label>
            </div>
            <div className="flex flex-wrap gap-2">
              <button type="button" className="cloak-btn-primary" disabled={!native || op.busy || v2.passphrase.length < 12} onClick={() => void op.run(async () => {
                const r = await rpc<{ saved: boolean; profileItems: number; projects: number; recipes: number; inboxItems: number }>("export_intelligence_backup_v2", { password: v2.passphrase, includeInbox: v2.includeInbox });
                if (r.saved) { const m = `Saved encrypted backup (${formatInt(r.profileItems)} profile, ${plural(r.projects, "project", "projects")}, ${plural(r.recipes, "recipe", "recipes")}, ${formatInt(r.inboxItems)} inbox).`; setV2((p) => ({ ...p, passphrase: "", summary: m })); return m; }
              })}>Export backup…</button>
              <button type="button" className="cloak-btn-secondary" disabled={!native || op.busy || !v2.passphrase} onClick={() => void op.run(async () => {
                const r = await rpc<{ restored: boolean; archiveVersion: number; profileItemsRestored: number; memoryRestored: boolean; projectsRestored: number; recipesRestored: number; inboxItemsRestored: number }>("restore_intelligence_backup_v2", { password: v2.passphrase, mergeProfile: v2.mergeProfile });
                if (r.restored) { const m = `Restored backup (${formatInt(r.profileItemsRestored)} profile, ${r.memoryRestored ? "memory, " : ""}${plural(r.projectsRestored, "project", "projects")}, ${plural(r.recipesRestored, "recipe", "recipes")}, ${formatInt(r.inboxItemsRestored)} inbox).`; setV2((p) => ({ ...p, passphrase: "", summary: m })); return m; }
              })}>Restore backup…</button>
            </div>
            {v2.summary && <p className="text-[12.5px] text-sec">{v2.summary}</p>}
          </SectionCard>
          <StatusNote notice={op.busy ? "Working…" : op.notice} error={op.error} className="text-[12.5px]" />
        </div>
      )}

      {page === "overview" && (
        <div className="space-y-4">
          <SectionCard headingId="local-overview-model" title="Local chat model" className="p-5 space-y-2.5" actions={<button type="button" className="cloak-btn-secondary" onClick={() => setPage("models")}>Manage models…</button>}><KvList rows={[{ label: "Selected model", value: state.defaultModel || "None" }, { label: "Local server", value: state.localServerUrl, mono: true, show: Boolean(state.localServerUrl), actions: state.localServerUrl ? <CopyButton value={state.localServerUrl} label="Copy" size="sm" onAnnounce={onAnnounce} announceMsg="Copied local server URL" /> : undefined }]} /></SectionCard>
          <SectionCard headingId="local-overview-intel" title="Personal intelligence" className="p-5 space-y-3">
            <MetricStrip cols="grid-cols-1 sm:grid-cols-3" items={[{ label: "Saved projects", value: formatInt(state.projectProfiles.length) }, { label: "Active project", value: activeProject ? activeProject.name : "All folders" }, { label: "Approved folders", value: formatInt(folders.length) }]} />
            <div className="flex flex-wrap items-center justify-between gap-2 text-[12.5px]"><span className="text-sec">Agent permissions</span><span className={`font-medium ${liveGrantCount > 0 ? "text-ok" : "text-muted"}`}>{liveGrantCount === 0 ? "None active" : `${formatInt(liveGrantCount)} active`}</span></div>
            <div className="flex flex-wrap gap-2">{([["Private Inbox", () => setPage("inbox")], ["AI Profile", () => setPage("aiProfile")], ["Memory & Projects", () => setPage("memoryProjects")], ["Permissions", () => onOpenAppsTab("permissions")], ["Live Activity", () => onOpenAppsTab("activity")]] as const).map(([l, fn]) => <button key={l} type="button" className="cloak-btn-secondary" onClick={fn}>{l}</button>)}</div>
          </SectionCard>
          <SectionCard headingId="local-overview-docs" title="Documents & privacy" className="p-5 space-y-3">
            <KvList rows={[{ label: "Privacy mode", value: SECURITY_PROFILE_META[state.securityProfile].title }]} />
            <div className="flex flex-wrap gap-2">{([["Open Files", "library"], ["Manage local access…", "localAccess"], ["Backup & Restore…", "archive"]] as const).map(([l, p]) => <button key={p} type="button" className="cloak-btn-secondary" onClick={() => setPage(p)}>{l}</button>)}</div>
          </SectionCard>
        </div>
      )}

      {page === "library" && (
        <>
          {!native && <p className="text-[12.5px] text-sec">Open the Cloak desktop app to work with local folders.</p>}
          <section className="cloak-card space-y-3 p-5">
            <FolderSelect empty="Add a folder to begin" />
            {recipes.length > 0 && <FormRow label="Recipe" htmlFor="local-recipe-select"><select id="local-recipe-select" className="cloak-input w-full max-w-full min-w-0" disabled={op.busy} value={recipeName} onChange={(e) => { setRecipeName(e.target.value); setReport([]); setJobResults([]); }}><option value="">Renewal review</option>{recipes.map((r) => <option key={r.title}>{r.title}</option>)}</select></FormRow>}
            <form className="space-y-2" onSubmit={(e) => { e.preventDefault(); const seq = folderSeq.next(); void op.run(async () => { clearRes(); const m = await rpc<RagHitDto[]>("library_search", { folderId, question }); if (!folderSeq.isCurrent(seq)) return; setHits(m); return m.length ? `${plural(m.length, "matching passage", "matching passages")}.` : "No matching passages in this collection."; }); }}>
              <FormRow label="Search question" htmlFor="local-search-question"><input id="local-search-question" className="cloak-input w-full" maxLength={2000} value={question} onChange={(e) => setQuestion(e.target.value)} placeholder="Search this collection" /></FormRow>
              <div className="flex flex-wrap gap-2">
                <button type="submit" className="cloak-btn-primary" disabled={!native || op.busy || !folderId || !question.trim()}>Search</button>
                <button type="button" className="cloak-btn-secondary" disabled={!native || op.busy || !folderId || !question.trim()} onClick={() => { const seq = folderSeq.next(); void op.run(async () => { clearRes(); const a = await rpc<LibraryAnswer>("library_ask_local", { folderId, question }); if (!folderSeq.isCurrent(seq)) return; setHits(a.passages); setSuggestModels(a.method === "textSearch"); return a.method === "textSearch" ? `SmolLM2 uses text search. ${a.passages.length ? "Showing matching passages." : "No matching passages."} Start Qwen3 4B in Local Models for model-selected passages.` : a.passages.length ? "The local model selected these original passages." : "No supporting passage was found."; }); }}>Ask local model</button>
                <button type="button" className="cloak-btn-secondary" disabled={!native || op.busy || !folderId} onClick={() => { const seq = folderSeq.next(); void op.run(async () => { clearRes(); const rows = await rpc<ReportRow[]>("library_renewal", { folderId, recipeName: recipeName || null }); if (!folderSeq.isCurrent(seq)) return; setReport(rows); return rows.length ? `Reviewed ${plural(rows.length, "source file", "source files")}.` : "No indexed source files in this collection."; }); }}>{recipeName ? "Run recipe" : "Renewal report"}</button>
              </div>
            </form>
            {hits.map((h, i) => <article className="space-y-2" key={i}>{sourceBtn(h.relativePath, { citation: h.citation, text: h.snippet })}<p className="whitespace-pre-wrap break-words text-sm">{h.snippet}</p></article>)}
            {report.map(({ document, hadText }) => <article className="space-y-2" key={document.relativePath}><h3 className="font-semibold [overflow-wrap:anywhere]">{document.relativePath}</h3>{!document.passages.length && <p>{hadText ? "No matching clause found in indexed passages. Review the original." : "No readable passages. Review the original."}</p>}{document.passages.map((p, i) => <div className="space-y-2" key={i}>{sourceBtn(document.relativePath, p)}<p className="whitespace-pre-wrap break-words text-sm">{p.text}</p></div>)}</article>)}
            {original && <section aria-label="Original passage" className="space-y-2 rounded border border-hairline p-4"><h3 className="font-semibold">Original passage</h3><p className="[overflow-wrap:anywhere]">{original.name} · {original.citation}</p><blockquote className="whitespace-pre-wrap break-words">{original.text}</blockquote><button type="button" className="cloak-btn-secondary" onClick={() => setOriginal(null)}>Close passage</button></section>}
          </section>
          <Disclosure title="Recipes & Offline Readiness" subtitle="Offline checks, recipe drafting & encrypted archives" open={showTools} onToggle={() => setShowTools((v) => !v)}>
            <SectionCard title="Offline readiness" subtitle="Run these checks on the selected collection before disconnecting." className="p-5 space-y-3">
              <label className="flex gap-2"><input type="checkbox" checked={checks.search} onChange={(e) => setChecks((p) => ({ ...p, search: e.target.checked }))} disabled={op.busy} />Document search</label>
              <label className="flex gap-2"><input type="checkbox" checked={checks.renewal} onChange={(e) => setChecks((p) => ({ ...p, renewal: e.target.checked }))} disabled={op.busy} />{recipeName || "Renewal review"}</label>
              <div className="flex flex-wrap gap-2">
                <button type="button" className="cloak-btn-secondary" disabled={!native || op.busy || !folderId || !(checks.search || checks.renewal)} onClick={() => { const seq = folderSeq.next(); void op.run(async () => {
                  setJobResults([]);
                  const runJob = async (name: string, fn: () => Promise<string>) => { try { const out = await fn(); if (folderSeq.isCurrent(seq)) setJobResults((p) => [...p, `${name} ready · ${out}`]); } catch (e) { if (folderSeq.isCurrent(seq)) setJobResults((p) => [...p, `${name} needs attention · ${errText(e)}`]); } };
                  if (checks.search && folderSeq.isCurrent(seq)) await runJob("Document search", async () => { if (!question.trim()) throw new Error("Enter a search question that should match a source."); const m = (await rpc<RagHitDto[]>("library_search", { folderId, question }))[0]; if (!m) throw new Error("No source matched the question."); await rpc("library_open_passage", { folderId, path: m.relativePath, citation: m.citation, text: m.snippet }); return "Opened the matching original passage."; });
                  if (checks.renewal && folderSeq.isCurrent(seq)) await runJob(recipeName || "Renewal review", async () => { const rows = await rpc<ReportRow[]>("library_renewal", { folderId, recipeName: recipeName || null }); if (!rows.some((r) => r.hadText)) throw new Error("Add a readable source to run the renewal review."); const row = rows.find((r) => r.document.passages.length); if (row) await rpc("library_open_passage", { folderId, path: row.document.relativePath, ...row.document.passages[0] }); return `Read ${plural(rows.length, "source", "sources")}. ${row ? "Opened a cited clause." : "No renewal clause found."}`; });
                }); }}>Check selected jobs</button>
                <button type="button" className="cloak-btn-secondary" onClick={() => setPage("archive")}>Backup &amp; Restore…</button>
              </div>
              <ul aria-live="polite">{jobResults.map((r) => <li key={r}>{r}</li>)}</ul>
            </SectionCard>
            {native && <RecipeDraftSection onSaved={async (r) => { setRecipes(await rpc<Recipe[]>("recipe_list")); setRecipeName(r.title); setReport([]); setJobResults([]); }} />}
          </Disclosure>
          <div className="flex flex-wrap items-center gap-2"><StatusNote notice={op.busy ? "Working…" : op.notice} error={op.error} className="text-[12.5px]" />{suggestModels && !op.busy && <button type="button" className="cloak-btn-secondary py-0.5 text-[11.5px]" onClick={() => setPage("models")}>Open Local Models</button>}</div>
        </>
      )}
    </div>
  );
}
