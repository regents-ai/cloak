import { lazy, Suspense, useCallback, useEffect, useState } from "react";
import { ShieldCheck } from "lucide-react";
import { cloakIpc, isTauriRuntime, pickFolderDialog } from "../lib/ipc";
import { rpc } from "../lib/rpc";
import { errText } from "../lib/format";
import { deviceNoun } from "../lib/platform";
import {
  LOCAL_PILLARS, pillarForLocalPage, type LocalPage, type LocalPillar,
} from "../lib/navigation";
import {
  SECURITY_PROFILE_META, formatRelativeTime, type AppSettingsPatch, type AppStateSnapshot,
  type DiscoveredLocalServerDto, type KnowledgeSnapshotMeta, type RagFolderDto, type RagHitDto,
} from "../types/cloak";
import OfflineData from "../components/OfflineData";
import { Disclosure, SegmentedControl, StatusPill } from "../components/Controls";
import { SectionCard, SubtlePanel, ToggleRow } from "../components/primitives";
import { PrivateInboxPanel } from "../components/PrivateInboxPanel";
import { AiProfilePanel } from "../components/AiProfilePanel";
import { KnowledgeHistoryModal } from "../components/KnowledgeHistoryModal";
import { LocalMemoryModal } from "../components/LocalMemoryModal";
import { ProjectsModal } from "../components/ProjectsModal";
import { LocalFoldersSection, LocalModelsView } from "./LocalModelsView";

const WebsitesView = lazy(() => import("./WebsitesView"));
const WindowsWorkspaceTools = lazy(() => import("./WindowsWorkspaceTools"));

type Recipe = { title: string; phrases: string[] };
type RecipePreview = { id: string; message: string; model: string; tor: boolean; requireSignature: boolean };
type Passage = { citation: string; text: string };
type ReportRow = { document: { relativePath: string; passages: Passage[] }; hadText: boolean };
type LibraryAnswer = { method: "textSearch" | "modelSelection"; passages: RagHitDto[] };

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
        <textarea className="cloak-input w-full" value={brief} disabled={busy} maxLength={2000} onChange={(e) => { setBrief(e.target.value); setPreview(null); setDraft(null); setMessage(""); }} />
      </label>
      <button type="button" className="cloak-btn-secondary" disabled={busy || !brief.trim()} onClick={() => void run(async () => { setDraft(null); setPreview(null); setPreview(await rpc<RecipePreview>("recipe_review", { brief })); })}>Review outgoing message</button>
      {preview && (
        <section aria-label="Outgoing recipe request" className="space-y-2">
          <p>NEAR · {preview.model} · {preview.tor ? "Through Tor" : "Direct connection"}{preview.requireSignature ? " · Signature required" : ""}</p>
          <pre className="whitespace-pre-wrap break-words text-sm">{preview.message}</pre>
          <button type="button" className="cloak-btn-primary" disabled={busy} onClick={() => void run(async () => { setPreview(null); setDraft(await rpc<Recipe>("recipe_send", { id: preview.id, brief })); })}>Send reviewed message</button>
        </section>
      )}
      {draft && (
        <section aria-label="Review recipe" className="space-y-2">
          <label className="block"><span>Recipe title</span><input className="cloak-input w-full" value={draft.title} maxLength={80} onChange={(e) => setDraft({ ...draft, title: e.target.value })} /></label>
          <label className="block"><span>Search phrases, one per line</span><textarea className="cloak-input w-full" value={draft.phrases.join("\n")} onChange={(e) => setDraft({ ...draft, phrases: e.target.value.split("\n") })} /></label>
          <button type="button" className="cloak-btn-primary" disabled={busy} onClick={() => void run(async () => { await rpc("recipe_save", { recipe: draft }); await onSaved(draft); setDraft(null); setMessage("Recipe saved on this PC."); })}>Save recipe</button>
        </section>
      )}
      <p aria-live="polite">{busy ? "Working…" : message}</p>
    </details>
  );
}

function MemoryProjectsSection({
  state, folders, onStateUpdated, onUpdateSettings, onAnnounce,
}: {
  state: AppStateSnapshot; folders: RagFolderDto[];
  onStateUpdated: (next: AppStateSnapshot) => void;
  onUpdateSettings: (patch: AppSettingsPatch, msg?: string) => Promise<void>;
  onAnnounce: (msg: string) => void;
}) {
  const [modal, setModal] = useState<null | "memory" | "projects" | "history">(null);
  const [snapshots, setSnapshots] = useState<KnowledgeSnapshotMeta[]>([]);
  const [busy, setBusy] = useState(false);
  const activeProject = state.projectProfiles.find((p) => p.id === state.activeProjectId) ?? null;

  const loadSnapshots = useCallback(() => {
    void cloakIpc.listKnowledgeSnapshots().then(setSnapshots, () => {});
  }, []);
  useEffect(() => { loadSnapshots(); }, [loadSnapshots]);

  const handleSaveCheckpoint = async () => {
    setBusy(true);
    try {
      const created = await cloakIpc.captureKnowledgeSnapshot("combined", "Manual checkpoint");
      loadSnapshots();
      onAnnounce(`Saved checkpoint "${created.label}"`);
    } catch (err) { onAnnounce(errText(err)); } finally { setBusy(false); }
  };

  const handleSelectProject = async (id: string | null) => {
    setBusy(true);
    try {
      const next = await cloakIpc.setActiveProjectProfile(id);
      onStateUpdated(next);
      onAnnounce(`Active project: ${id ? next.projectProfiles.find((p) => p.id === id)?.name ?? "Project" : "All folders"}`);
    } catch (err) { onAnnounce(errText(err)); } finally { setBusy(false); }
  };

  return (
    <div className="space-y-4">
      <SectionCard
        headingId="memory-projects-heading"
        title="Memory & Projects"
        subtitle="Keep per-project folders, Firewall words, and Hermes-compatible Memory in one place with version rollback."
        badge={activeProject ? <StatusPill tone="green">{activeProject.name}</StatusPill> : undefined}
        actions={<>
          <button type="button" disabled={busy} className="cloak-btn-secondary" onClick={() => void handleSaveCheckpoint()}>Save Checkpoint</button>
          <button type="button" className="cloak-btn-primary" onClick={() => setModal("history")}>Version History…</button>
        </>}
        className="p-5 space-y-4"
      >
        <div className="space-y-2">
          <div className="flex items-center justify-between gap-2">
            <h3 className="text-[13px] font-semibold">Projects</h3>
            <button type="button" className="cloak-btn-secondary" onClick={() => setModal("projects")}>Manage Projects…</button>
          </div>
          <div className="cloak-subtle divide-y divide-hairline">
            <button type="button" disabled={busy} onClick={() => void handleSelectProject(null)}
              className="flex w-full items-center justify-between gap-3 px-3.5 py-2.5 text-left cursor-pointer hover:bg-hover">
              <div className="min-w-0">
                <p className="text-[13px] font-medium">All folders (Default)</p>
                <p className="text-[11.5px] text-sec">Uses your global approved folders and Firewall private words.</p>
              </div>
              {state.activeProjectId === null && <StatusPill tone="green">Active</StatusPill>}
            </button>
            {state.projectProfiles.map((p) => {
              const active = state.activeProjectId === p.id;
              return (
                <button key={p.id} type="button" disabled={busy} onClick={() => void handleSelectProject(p.id)}
                  className="flex w-full items-center justify-between gap-3 px-3.5 py-2.5 text-left cursor-pointer hover:bg-hover">
                  <div className="min-w-0">
                    <p className="text-[13px] font-medium truncate">{p.name}</p>
                    <p className="text-[11.5px] text-sec truncate">
                      {[p.approvedFolders.length ? `${p.approvedFolders.length} folder${p.approvedFolders.length === 1 ? "" : "s"}` : "All folders", p.privateTerms ? "Extra private words" : null, p.localNotes ? "Local notes" : null].filter(Boolean).join(" · ")}
                    </p>
                  </div>
                  {active && <StatusPill tone="green">Active</StatusPill>}
                </button>
              );
            })}
          </div>
        </div>
      </SectionCard>

      <SectionCard
        headingId="local-memory-card-heading"
        title="Local Memory & Profile Context"
        subtitle={`Shared only with Local AI on this ${deviceNoun(state.platform)}. Never sent to cloud providers.`}
        actions={<button type="button" className="cloak-btn-secondary" onClick={() => setModal("memory")}>Edit Memory…</button>}
        className="p-5 space-y-3"
      >
        <ToggleRow title="Local memory (USER.md & MEMORY.md)" description="Adds your local profile and notes to Local AI turns." checked={state.localUseMemory} onChange={(v) => void onUpdateSettings({ localUseMemory: v })} />
        <ToggleRow bordered title="Portable AI Profile" description="Includes approved categories from your Portable AI Profile in Local AI turns (never sent to cloud providers)." checked={state.localUseAiProfile ?? true} onChange={(v) => void onUpdateSettings({ localUseAiProfile: v })} />
        <ToggleRow bordered title="Sync with ~/.hermes" description={`Mirrors USER.md and MEMORY.md with ~/.hermes/memories on this ${deviceNoun(state.platform)}.`} checked={state.localSyncHermesMemory} onChange={(v) => void onUpdateSettings({ localSyncHermesMemory: v })} />
      </SectionCard>

      <SectionCard
        headingId="recent-snapshots-heading"
        title="Recent Snapshots"
        actions={<button type="button" className="cloak-btn-secondary" onClick={() => setModal("history")}>Browse All ({snapshots.length})…</button>}
        className="p-5 space-y-2.5"
      >
        {snapshots.length === 0 ? (
          <p className="text-[12.5px] text-sec">Snapshots appear here automatically whenever you edit Memory, Projects, or your AI Profile.</p>
        ) : (
          <div className="cloak-subtle divide-y divide-hairline">
            {snapshots.slice(0, 3).map((s) => (
              <div key={s.id} className="flex items-center justify-between gap-3 px-3.5 py-2.5">
                <div className="min-w-0">
                  <p className="text-[13px] font-medium truncate">{s.label}</p>
                  <p className="font-mono-cloak text-[11px] text-muted">{formatRelativeTime(s.createdAt)} · {s.kind}</p>
                </div>
                <button type="button" className="cloak-btn-secondary shrink-0" onClick={() => setModal("history")}>Restore…</button>
              </div>
            ))}
          </div>
        )}
      </SectionCard>

      <LocalMemoryModal open={modal === "memory"} onAnnounce={(m) => { onAnnounce(m); loadSnapshots(); }} onClose={() => setModal(null)} />
      <ProjectsModal open={modal === "projects"} state={state} ragFolders={folders} onStateUpdated={(next) => { onStateUpdated(next); loadSnapshots(); }} onAnnounce={onAnnounce} onClose={() => setModal(null)} />
      <KnowledgeHistoryModal open={modal === "history"} onClose={() => setModal(null)} onRestored={() => { loadSnapshots(); onAnnounce("Restored local knowledge snapshot."); }} />
    </div>
  );
}

export default function LocalWorkspaceView({
  state, localServers, folders, refreshServers, refreshFolders, requestedPage,
  onStateUpdated, onUpdateSettings, onOpenInChat, onOpenAppsTab, onAnnounce,
}: {
  state: AppStateSnapshot; localServers: DiscoveredLocalServerDto[]; folders: RagFolderDto[];
  refreshServers: () => Promise<DiscoveredLocalServerDto[]>; refreshFolders: () => Promise<RagFolderDto[]>;
  requestedPage?: { page: LocalPage; seq: number } | null;
  onStateUpdated: (next: AppStateSnapshot) => void;
  onUpdateSettings: (patch: AppSettingsPatch, msg?: string) => Promise<void>;
  onOpenInChat: (text: string) => void;
  onOpenAppsTab: (tab: "apps" | "activity" | "permissions") => void;
  onAnnounce: (msg: string) => void;
}) {
  const [page, setPage] = useState<LocalPage>(requestedPage?.page ?? "models");
  useEffect(() => { if (requestedPage) setPage(requestedPage.page); }, [requestedPage]);

  const [selected, select] = useState(""), [question, setQuestion] = useState(""), [passphrase, setPassphrase] = useState("");
  const [v2, setV2] = useState({ passphrase: "", includeInbox: true, mergeProfile: true, summary: "" });
  const [busy, setBusy] = useState(false), [status, setStatus] = useState(""), [failure, setFailure] = useState("");
  const [checks, setChecks] = useState({ search: true, renewal: true }), [jobResults, setJobResults] = useState<string[]>([]);
  const [hits, setHits] = useState<RagHitDto[]>([]), [report, setReport] = useState<ReportRow[]>([]);
  const [original, setOriginal] = useState<{ name: string; citation: string; text: string } | null>(null);
  const [recipes, setRecipes] = useState<Recipe[]>([]), [recipeName, setRecipeName] = useState("");
  const [showRecipesTools, setShowRecipesTools] = useState(false);

  const activePillar: LocalPillar = pillarForLocalPage(page);
  const pillarMeta = LOCAL_PILLARS.find((p) => p.id === activePillar) ?? LOCAL_PILLARS[0];
  const folderId = folders.find((f) => f.id === selected)?.id ?? folders[0]?.id ?? "", native = isTauriRuntime();
  useEffect(() => { if (native) void rpc<Recipe[]>("recipe_list").then(setRecipes).catch((e) => setFailure(errText(e))); }, [native]);
  useEffect(() => { setReport([]); setHits([]); setOriginal(null); setJobResults([]); }, [folderId]);

  async function run(op: () => Promise<void>) {
    if (busy) return;
    setBusy(true); setStatus(""); setFailure("");
    try { await op(); } catch (e) { setFailure(errText(e)); } finally { setBusy(false); }
  }
  const clearResults = () => { setOriginal(null); setHits([]); setReport([]); };
  const notify = (msg: string) => { setStatus(msg); onAnnounce(msg); };
  const sourceBtn = (name: string, passage: Passage) => (
    <button type="button" className="cloak-btn-secondary" disabled={busy} onClick={() => void run(async () => {
      setOriginal(null);
      setOriginal({ name, citation: passage.citation, text: await rpc<string>("library_open_passage", { folderId, path: name, ...passage }) });
    })}>{name} · {passage.citation}</button>
  );

  const activeProject = state.projectProfiles.find((p) => p.id === state.activeProjectId) ?? null;

  return (
    <div className="mx-auto max-w-[860px] space-y-4 pb-8">
      <header className="space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <h1 className="text-[22px] font-semibold tracking-tight">Local</h1>
          {page === "library" && (
            <button type="button" className="cloak-btn-secondary" disabled={busy || !native} onClick={() => void run(async () => {
              const path = await pickFolderDialog();
              if (!path) return;
              const added = await cloakIpc.addRagFolder(path);
              await refreshFolders(); select(added.id); setStatus(`Added ${added.name}.`);
            })}>Add folder</button>
          )}
        </div>
        <div className="max-w-[760px]">
          <SegmentedControl<LocalPillar>
            ariaLabel="Local section"
            value={activePillar}
            onChange={(nextPillar) => {
              const target = LOCAL_PILLARS.find((p) => p.id === nextPillar);
              if (target && nextPillar !== activePillar) setPage(target.defaultPage);
            }}
            options={LOCAL_PILLARS.map((p) => ({ value: p.id, label: p.label }))}
          />
        </div>
        {pillarMeta.subPages.length > 1 && (
          <div role="radiogroup" aria-label={`${pillarMeta.label} pages`} className="flex flex-wrap items-center gap-1.5">
            {pillarMeta.subPages.map((sub) => {
              const selectedSub = page === sub.id;
              return (
                <button
                  key={sub.id}
                  type="button"
                  role="radio"
                  aria-checked={selectedSub}
                  onClick={() => setPage(sub.id)}
                  className={`rounded-full px-3 py-1 text-[12px] font-medium cursor-pointer transition-colors ${
                    selectedSub
                      ? "bg-active border border-strong text-ink"
                      : "bg-subtle border border-hairline text-sec hover:bg-hover hover:text-ink"
                  }`}
                >
                  {sub.label}
                </button>
              );
            })}
          </div>
        )}
      </header>

      {page === "models" && (
        <LocalModelsView embedded state={state} localServers={localServers} onRefreshServers={refreshServers} onStateUpdated={onStateUpdated} onAnnounce={onAnnounce} />
      )}

      {page === "websites" && <Suspense fallback={<p role="status">Opening Websites…</p>}><WebsitesView localModel={state.defaultModel} /></Suspense>}
      {page === "voice" && <Suspense fallback={<p role="status">Opening Voice &amp; Media…</p>}><WindowsWorkspaceTools folders={folders} onOpenInChat={onOpenInChat} /></Suspense>}
      {page === "inbox" && <PrivateInboxPanel folders={folders} onPromoted={() => void refreshFolders()} onAnnounce={notify} />}
      {page === "aiProfile" && <AiProfilePanel onAnnounce={notify} />}
      {page === "memoryProjects" && <MemoryProjectsSection state={state} folders={folders} onStateUpdated={onStateUpdated} onUpdateSettings={onUpdateSettings} onAnnounce={onAnnounce} />}
      {page === "datasets" && <OfflineData folders={folders} refresh={refreshFolders} />}

      {page === "localAccess" && (
        <div className="space-y-4">
          <SubtlePanel className="flex items-center gap-2.5 p-3.5 text-[12.5px] text-sec">
            <ShieldCheck aria-hidden="true" className="h-4 w-4 shrink-0 text-ok" />
            <span>Only Local chats use what you turn on here. NEAR AI, Cloud &amp; Credits, and Anon Inference never read it.</span>
          </SubtlePanel>
          <SectionCard headingId="local-access-context-heading" title="Context" className="p-5 space-y-3">
            <ToggleRow title={`Share basic ${deviceNoun(state.platform)} info`} description={`Gives Local AI the time, this ${deviceNoun(state.platform)}'s model, chip, memory, ${state.platform === "linux" ? "Linux distro" : "Windows version"} and free disk space. Never usernames, serials or network addresses.`} checked={state.localShareMachineInfo} onChange={(v) => void onUpdateSettings({ localShareMachineInfo: v })} />
            <ToggleRow bordered title="Portable AI Profile" description="Shares approved items from selected AI Profile categories with Local chats." checked={state.localUseAiProfile ?? true} onChange={(v) => void onUpdateSettings({ localUseAiProfile: v })} />
            <ToggleRow bordered title="Local memory (USER.md & MEMORY.md)" description="Adds your local profile and notes to Local AI turns." checked={state.localUseMemory} onChange={(v) => void onUpdateSettings({ localUseMemory: v })} />
          </SectionCard>
          <LocalFoldersSection platform={state.platform} ragFolders={folders} onRefreshRag={refreshFolders} onAnnounce={onAnnounce} />
        </div>
      )}

      {page === "archive" && (
        <div className="space-y-4">
          <section className="cloak-card space-y-3 p-5">
            <h2 className="text-[15px] font-semibold">Encrypted collection</h2>
            <label className="block space-y-1.5"><span className="block text-[12.5px] font-medium">Collection</span>
              <select className="cloak-input" value={folderId} disabled={busy || !folders.length || !native} onChange={(e) => { select(e.target.value); setStatus(""); }}>
                {!folders.length && <option value="">Add a folder in Files &amp; Search first</option>}
                {folders.map((f) => <option key={f.id} value={f.id}>{f.name}</option>)}
              </select>
            </label>
            <label className="block space-y-1.5"><span className="block text-[12.5px] font-medium">Archive passphrase</span><input className="cloak-input" type="password" autoComplete="off" value={passphrase} onChange={(e) => setPassphrase(e.target.value)} /></label>
            <p className="text-[12.5px] text-sec">Use at least 12 characters for a new archive. Restoring creates a new folder.</p>
            <div className="flex flex-wrap gap-2">
              <button type="button" className="cloak-btn-secondary" disabled={!native || busy || !folderId || !passphrase} onClick={() => void run(async () => { if (await rpc<boolean>("library_export", { folderId, password: passphrase })) { setStatus("Encrypted collection saved."); setPassphrase(""); } })}>Export collection…</button>
              <button type="button" className="cloak-btn-secondary" disabled={!native || busy || !passphrase} onClick={() => void run(async () => { const restored = await rpc<RagFolderDto | null>("library_restore", { password: passphrase }); if (restored) { await refreshFolders(); select(restored.id); setPassphrase(""); setStatus(`Restored ${restored.name}.`); } })}>Restore collection…</button>
            </div>
          </section>
          <section className="cloak-card space-y-3 p-5">
            <h2 className="text-[15px] font-semibold">Encrypted Intelligence Backup (v2)</h2>
            <p className="text-[12.5px] text-sec">Seal your Portable AI Profile, local Memory (USER.md &amp; MEMORY.md), Projects, Recipes, and optional Private Inbox into a password-encrypted v2 <code className="font-mono-cloak">.cloaklibrary</code> archive wire-compatible with macOS.</p>
            <label className="block space-y-1.5"><span className="block text-[12.5px] font-medium">Intelligence archive passphrase</span><input className="cloak-input" type="password" autoComplete="off" value={v2.passphrase} onChange={(e) => setV2((p) => ({ ...p, passphrase: e.target.value }))} placeholder="At least 12 characters" /></label>
            <div className="flex flex-wrap gap-4 text-[13px]">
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
            {v2.summary && <p className="text-[12.5px] text-sec">{v2.summary}</p>}
          </section>
          {failure && <p role="alert" className="text-[12.5px] text-err">{failure}</p>}
          <p role="status" aria-live="polite" className="text-[12.5px] text-sec">{busy ? "Working…" : status}</p>
        </div>
      )}

      {page === "overview" && (
        <div className="space-y-4">
          <SectionCard headingId="local-overview-model" title="Local chat model" className="p-5 space-y-2.5" actions={<button type="button" className="cloak-btn-secondary" onClick={() => setPage("models")}>Manage models…</button>}>
            <div className="flex items-center justify-between text-[13px]"><span className="text-sec">Selected model</span><span className="font-medium">{state.defaultModel || "None"}</span></div>
            {state.localServerUrl && <div className="flex items-center justify-between text-[13px]"><span className="text-sec">Local server</span><code className="font-mono-cloak text-[12px]">{state.localServerUrl}</code></div>}
          </SectionCard>
          <SectionCard headingId="local-overview-intel" title="Personal intelligence" className="p-5 space-y-3">
            <div className="grid gap-2 sm:grid-cols-3 text-[12.5px]">
              <SubtlePanel className="p-3"><p className="text-muted text-[11px]">Saved projects</p><p className="text-[15px] font-semibold tabular-nums">{state.projectProfiles.length}</p></SubtlePanel>
              <SubtlePanel className="p-3"><p className="text-muted text-[11px]">Active project</p><p className="text-[13px] font-semibold truncate">{activeProject ? activeProject.name : "All folders"}</p></SubtlePanel>
              <SubtlePanel className="p-3"><p className="text-muted text-[11px]">Approved folders</p><p className="text-[15px] font-semibold tabular-nums">{folders.length}</p></SubtlePanel>
            </div>
            <div className="flex flex-wrap gap-2">
              <button type="button" className="cloak-btn-secondary" onClick={() => setPage("inbox")}>Private Inbox</button>
              <button type="button" className="cloak-btn-secondary" onClick={() => setPage("aiProfile")}>AI Profile</button>
              <button type="button" className="cloak-btn-secondary" onClick={() => setPage("memoryProjects")}>Memory &amp; Projects</button>
              <button type="button" className="cloak-btn-secondary" onClick={() => onOpenAppsTab("permissions")}>Permissions</button>
              <button type="button" className="cloak-btn-secondary" onClick={() => onOpenAppsTab("activity")}>Live Activity</button>
            </div>
          </SectionCard>
          <SectionCard headingId="local-overview-docs" title="Documents & privacy" className="p-5 space-y-3">
            <div className="flex items-center justify-between text-[13px]"><span className="text-sec">Privacy mode</span><span className="font-medium">{SECURITY_PROFILE_META[state.securityProfile].title}</span></div>
            <div className="flex flex-wrap gap-2">
              <button type="button" className="cloak-btn-secondary" onClick={() => setPage("library")}>Open Files</button>
              <button type="button" className="cloak-btn-secondary" onClick={() => setPage("localAccess")}>Manage local access…</button>
              <button type="button" className="cloak-btn-secondary" onClick={() => setPage("archive")}>Backup &amp; Restore…</button>
            </div>
          </SectionCard>
        </div>
      )}

      {page === "library" && (
        <>
          {!native && <p className="text-[12.5px] text-sec">Open the Cloak desktop app to work with local folders.</p>}
          <section className="cloak-card space-y-3 p-5">
            <label className="block space-y-1.5"><span className="block text-[12.5px] font-medium">Collection</span>
              <select className="cloak-input" value={folderId} disabled={busy || !folders.length || !native} onChange={(e) => { select(e.target.value); setStatus(""); }}>
                {!folders.length && <option value="">Add a folder to begin</option>}
                {folders.map((f) => <option key={f.id} value={f.id}>{f.name}</option>)}
              </select>
            </label>
            {recipes.length > 0 && (
              <label className="block space-y-1"><span className="block text-[12.5px] font-medium">Recipe</span>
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
                <input className="cloak-input w-full" value={question} onChange={(e) => setQuestion(e.target.value)} placeholder="Search this collection" />
              </label>
              <div className="flex flex-wrap gap-2">
                <button type="submit" className="cloak-btn-primary" disabled={!native || busy || !folderId || !question.trim()}>Search</button>
                <button type="button" className="cloak-btn-secondary" disabled={!native || busy || !folderId || !question.trim()} onClick={() => void run(async () => {
                  clearResults();
                  const ans = await rpc<LibraryAnswer>("library_ask_local", { folderId, question });
                  setHits(ans.passages);
                  setStatus(ans.method === "textSearch"
                    ? `SmolLM2 uses Library text search. ${ans.passages.length ? "Showing matching passages." : "No matching passages."} For model-selected passages, start Qwen3 4B in Local → Models.`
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
              <section aria-label="Original passage" className="space-y-2 rounded border border-hairline p-4">
                <h3 className="font-semibold">Original passage</h3><p>{original.name} · {original.citation}</p>
                <blockquote className="whitespace-pre-wrap break-words">{original.text}</blockquote>
                <button type="button" className="cloak-btn-secondary" onClick={() => setOriginal(null)}>Close passage</button>
              </section>
            )}
          </section>

          <Disclosure title="Recipes & Offline Readiness" subtitle="Offline checks, recipe drafting & encrypted archives" open={showRecipesTools} onToggle={() => setShowRecipesTools((v) => !v)}>
            <section className="cloak-card space-y-3 p-5">
              <h2 className="font-semibold">Offline readiness</h2>
              <p className="text-sm text-sec">Run these checks on the selected collection before disconnecting.</p>
              <label className="flex gap-2"><input type="checkbox" checked={checks.search} onChange={(e) => setChecks((p) => ({ ...p, search: e.target.checked }))} disabled={busy} />Document search</label>
              <label className="flex gap-2"><input type="checkbox" checked={checks.renewal} onChange={(e) => setChecks((p) => ({ ...p, renewal: e.target.checked }))} disabled={busy} />{recipeName || "Renewal review"}</label>
              <div className="flex flex-wrap gap-2">
                <button type="button" className="cloak-btn-secondary" disabled={!native || busy || !folderId || !(checks.search || checks.renewal)} onClick={() => void run(async () => {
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
                <button type="button" className="cloak-btn-secondary" onClick={() => setPage("archive")}>Backup &amp; Restore…</button>
              </div>
              <ul aria-live="polite">{jobResults.map((r) => <li key={r}>{r}</li>)}</ul>
            </section>
            {native && <RecipeDraftSection onSaved={async (r) => { setRecipes(await rpc<Recipe[]>("recipe_list")); setRecipeName(r.title); setReport([]); setJobResults([]); }} />}
          </Disclosure>
          {failure && <p role="alert" className="text-[12.5px] text-err">{failure}</p>}
          <p role="status" aria-live="polite" className="text-[12.5px] text-sec">{busy ? "Working…" : status}</p>
        </>
      )}
    </div>
  );
}
