import { useEffect, useState } from "react";
import { Check, FolderKanban, Plus, Trash2 } from "lucide-react";
import type { AppStateSnapshot, ProjectProfileDto, ProjectRoutePreference, RagFolderDto } from "../types/cloak";
import { cloakIpc } from "../lib/ipc";
import { Modal, StatusPill } from "./Controls";
import { ConfirmActionBar, FormRow } from "./primitives";

const ROUTE_OPTIONS: Array<{ value: ProjectRoutePreference; label: string }> = [
  { value: "keepCurrent", label: "Keep current" },
  { value: "local", label: "Local AI" },
  { value: "near", label: "NEAR TEE" },
  { value: "venice", label: "Venice" },
  { value: "tempo", label: "Boundless" },
  { value: "zkapi", label: "zkAPI" },
];

const NOTES_LIMIT = 1500;

interface ProjectsModalProps {
  open: boolean; state: AppStateSnapshot; ragFolders: RagFolderDto[];
  onStateUpdated: (next: AppStateSnapshot) => void; onAnnounce: (msg: string) => void; onClose: () => void;
}

export function ProjectsModal({ open, state, ragFolders, onStateUpdated, onAnnounce, onClose }: ProjectsModalProps) {
  const [editingId, setEditingId] = useState<string | "new" | null>(null);
  const [name, setName] = useState("");
  const [approvedFolders, setApprovedFolders] = useState<string[]>([]);
  const [privateTerms, setPrivateTerms] = useState("");
  const [route, setRoute] = useState<ProjectRoutePreference>("keepCurrent");
  const [doorModelOverride, setDoorModelOverride] = useState("");
  const [localNotes, setLocalNotes] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => { if (!open) { setEditingId(null); setError(null); } }, [open]);

  const loadDraft = (p: ProjectProfileDto | null) => {
    setEditingId(p ? p.id : "new");
    setName(p?.name ?? "");
    setApprovedFolders(p ? [...p.approvedFolders] : []);
    setPrivateTerms(p?.privateTerms ?? "");
    setRoute(p?.route ?? "keepCurrent");
    setDoorModelOverride(p?.doorModelOverride ?? "");
    setLocalNotes(p?.localNotes ?? "");
    setError(null);
  };

  const runState = async (fn: () => Promise<AppStateSnapshot>, after: (next: AppStateSnapshot) => void) => {
    setBusy(true); setError(null);
    try { const next = await fn(); onStateUpdated(next); after(next); }
    catch (err) { setError(String(err)); }
    finally { setBusy(false); }
  };

  const handleSave = (e: React.FormEvent) => {
    e.preventDefault();
    if (!name.trim()) return setError("Enter a project name.");
    void runState(
      () => cloakIpc.upsertProjectProfile({
        id: editingId === "new" ? null : editingId, name: name.trim(), approvedFolders,
        privateTerms, route, doorModelOverride, localNotes: localNotes.slice(0, NOTES_LIMIT),
      }),
      () => { setEditingId(null); onAnnounce(`Saved project "${name.trim()}"`); },
    );
  };

  return (
    <Modal open={open} title="Projects" subtitle="Scope local folders, private words, and local notes by project." onClose={onClose} maxWidth="max-w-2xl">
      <div className="space-y-4 pt-3">
        {editingId !== null ? (
          <form onSubmit={handleSave} className="space-y-3.5">
            <FormRow label="Project name" htmlFor="project-name-input">
              <input id="project-name-input" type="text" data-autofocus value={name} onChange={(e) => setName(e.target.value)}
                placeholder="e.g. Client Audit" maxLength={80} className="cloak-input w-full" />
            </FormRow>

            <div className="space-y-1.5">
              <p className="text-[12.5px] font-medium">Folders</p>
              <p className="text-[11.5px] text-sec">Local AI searches only these folders while this project is active.</p>
              {ragFolders.length === 0 ? (
                <p className="text-[12px] text-muted">No indexed folders yet. Add folders in Library or Local Models.</p>
              ) : (
                <div className="flex flex-wrap gap-1.5">
                  {ragFolders.map((folder) => {
                    const on = approvedFolders.includes(folder.path);
                    return (
                      <button key={folder.id} type="button" aria-pressed={on}
                        onClick={() => setApprovedFolders((prev) => (prev.includes(folder.path) ? prev.filter((f) => f !== folder.path) : [...prev, folder.path]))}
                        className={`rounded-full px-3 py-1 text-[11.5px] font-medium cursor-pointer transition-colors ${
                          on ? "bg-cta text-cta-text" : "bg-subtle border border-strong text-sec"
                        }`}>
                        {folder.name}
                      </button>
                    );
                  })}
                </div>
              )}
            </div>

            <FormRow label="Extra private words" htmlFor="project-terms-input" hint="Added to Privacy Shield whenever this project is active.">
              <textarea id="project-terms-input" rows={2} value={privateTerms} onChange={(e) => setPrivateTerms(e.target.value)}
                placeholder="Comma or newline separated names, codenames, or clients" className="cloak-input w-full resize-none" />
            </FormRow>

            <div className="grid gap-3 sm:grid-cols-2">
              <FormRow label="Preferred route" htmlFor="project-route-select">
                <select id="project-route-select" value={route} onChange={(e) => setRoute(e.target.value as ProjectRoutePreference)} className="cloak-input w-full">
                  {ROUTE_OPTIONS.map((opt) => <option key={opt.value} value={opt.value}>{opt.label}</option>)}
                </select>
              </FormRow>
              <FormRow label="Connected Apps model" htmlFor="project-model-input">
                <input id="project-model-input" type="text" value={doorModelOverride} onChange={(e) => setDoorModelOverride(e.target.value)}
                  placeholder="Optional model override" className="cloak-input font-mono-cloak w-full" />
              </FormRow>
            </div>

            <FormRow label="Local notes" htmlFor="project-notes-input"
              hint="Stays strictly on this PC. Never sent to cloud providers."
              actions={<span className="tabular-nums text-[11px] text-muted">{localNotes.length} / {NOTES_LIMIT}</span>}>
              <textarea id="project-notes-input" rows={4} maxLength={NOTES_LIMIT} value={localNotes}
                onChange={(e) => setLocalNotes(e.target.value.slice(0, NOTES_LIMIT))}
                placeholder="Context given to Local AI when this project is active" className="cloak-input w-full resize-none" />
            </FormRow>

            {error && <p role="alert" className="text-[12px] text-err">{error}</p>}
            <ConfirmActionBar cancelLabel="Back" confirmLabel="Save" busyLabel="Saving…" busy={busy} disabled={!name.trim()}
              submitType="submit" onCancel={() => setEditingId(null)} />
          </form>
        ) : (
          <>
            <div className="flex items-center justify-between gap-2">
              <p className="text-[12.5px] text-sec">Active project applies in Chat and as the default for Connected Apps.</p>
              <button type="button" onClick={() => loadDraft(null)} className="cloak-btn-primary inline-flex shrink-0 items-center gap-1.5">
                <Plus aria-hidden="true" className="h-3.5 w-3.5" />New Project
              </button>
            </div>

            <div className="divide-y divide-hairline rounded-[8px] border border-hairline bg-subtle">
              <div className="flex items-center justify-between gap-3 px-3.5 py-2.5">
                <div className="min-w-0">
                  <div className="flex items-center gap-2">
                    <FolderKanban aria-hidden="true" className="h-3.5 w-3.5 text-muted" />
                    <span className="text-[13px] font-medium">All folders (Default)</span>
                    {state.activeProjectId === null && <StatusPill tone="green">Active</StatusPill>}
                  </div>
                  <p className="text-[11.5px] text-sec">Global private words and all indexed local folders.</p>
                </div>
                {state.activeProjectId !== null && (
                  <button type="button" disabled={busy}
                    onClick={() => void runState(() => cloakIpc.setActiveProjectProfile(null), () => onAnnounce("Active project: Global default"))}
                    className="cloak-btn-secondary shrink-0">Use</button>
                )}
              </div>

              {state.projectProfiles.map((p) => {
                const active = state.activeProjectId === p.id;
                return (
                  <div key={p.id} className="flex flex-wrap items-center justify-between gap-2 px-3.5 py-2.5">
                    <div className="min-w-0 flex-1">
                      <div className="flex flex-wrap items-center gap-2">
                        <span className="text-[13px] font-semibold truncate">{p.name}</span>
                        {active && <StatusPill tone="green" icon={<Check aria-hidden="true" className="h-3 w-3" />}>Active</StatusPill>}
                      </div>
                      <p className="text-[11.5px] truncate text-sec">
                        {[
                          p.approvedFolders.length > 0 ? `${p.approvedFolders.length} folder${p.approvedFolders.length === 1 ? "" : "s"}` : "No folders",
                          p.privateTerms ? "Extra private words" : null,
                          p.localNotes ? "Local notes" : null,
                          p.doorModelOverride ? `Model: ${p.doorModelOverride}` : null,
                        ].filter(Boolean).join(" · ")}
                      </p>
                    </div>
                    <div className="flex shrink-0 items-center gap-1.5">
                      {!active && (
                        <button type="button" disabled={busy}
                          onClick={() => void runState(() => cloakIpc.setActiveProjectProfile(p.id), (next) => onAnnounce(`Active project: ${next.projectProfiles.find((x) => x.id === p.id)?.name ?? "Project"}`))}
                          className="cloak-btn-secondary">Use</button>
                      )}
                      <button type="button" disabled={busy} onClick={() => loadDraft(p)} className="cloak-btn-secondary">Edit</button>
                      <button type="button" disabled={busy} aria-label={`Delete ${p.name}`}
                        onClick={() => void runState(() => cloakIpc.deleteProjectProfile(p.id), () => { if (editingId === p.id) setEditingId(null); onAnnounce(`Removed project "${p.name}"`); })}
                        className="cloak-btn-secondary inline-flex items-center justify-center px-2">
                        <Trash2 aria-hidden="true" className="h-3.5 w-3.5" />
                      </button>
                    </div>
                  </div>
                );
              })}
            </div>

            {error && <p role="alert" className="text-[12px] text-err">{error}</p>}
            <div className="flex justify-end pt-1">
              <button type="button" onClick={onClose} className="cloak-btn-primary">Done</button>
            </div>
          </>
        )}
      </div>
    </Modal>
  );
}
