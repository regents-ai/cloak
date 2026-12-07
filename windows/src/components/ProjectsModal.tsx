import { useEffect, useState } from "react";
import { Check, FolderKanban, Plus, Trash2 } from "lucide-react";
import type { AppStateSnapshot, ProjectProfileDto, ProjectRoutePreference, RagFolderDto } from "../types/cloak";
import { useAsyncAction } from "../lib/hooks";
import { cloakIpc } from "../lib/ipc";
import { Modal, StatusPill } from "./Controls";
import { ConfirmActionBar, FormRow } from "./primitives";

const ROUTE_OPTIONS: Array<{ value: ProjectRoutePreference; label: string }> = [
  { value: "keepCurrent", label: "Keep current" }, { value: "local", label: "Local AI" },
  { value: "near", label: "NEAR TEE" }, { value: "venice", label: "Venice" },
  { value: "tempo", label: "Boundless" }, { value: "zkapi", label: "zkAPI" },
];
const NOTES_LIMIT = 1500;

interface Draft { id: string | "new"; name: string; approvedFolders: string[]; privateTerms: string; route: ProjectRoutePreference; doorModelOverride: string; localNotes: string }

export function ProjectsModal({
  open, state, ragFolders, onStateUpdated, onAnnounce, onClose,
}: {
  open: boolean; state: AppStateSnapshot; ragFolders: RagFolderDto[];
  onStateUpdated: (next: AppStateSnapshot) => void; onAnnounce: (msg: string) => void; onClose: () => void;
}) {
  const [draft, setDraft] = useState<Draft | null>(null);
  const act = useAsyncAction(async (fn: () => Promise<AppStateSnapshot>, after: (next: AppStateSnapshot) => void) => {
    const next = await fn(); onStateUpdated(next); after(next);
  });

  useEffect(() => { if (!open) { setDraft(null); act.clearError(); } }, [open]);

  const openDraft = (p: ProjectProfileDto | null) => {
    act.clearError();
    setDraft({
      id: p?.id ?? "new", name: p?.name ?? "", approvedFolders: p ? [...p.approvedFolders] : [],
      privateTerms: p?.privateTerms ?? "", route: p?.route ?? "keepCurrent",
      doorModelOverride: p?.doorModelOverride ?? "", localNotes: p?.localNotes ?? "",
    });
  };

  return (
    <Modal open={open} title="Projects" subtitle="Scope local folders, private words, and local notes by project." onClose={onClose} maxWidth="max-w-2xl">
      <div className="space-y-4 pt-3">
        {draft ? (
          <form className="space-y-3.5" onSubmit={(e) => {
            e.preventDefault();
            if (!draft.name.trim()) return act.setError("Enter a project name.");
            void act.run(
              () => cloakIpc.upsertProjectProfile({
                id: draft.id === "new" ? null : draft.id, name: draft.name.trim(), approvedFolders: draft.approvedFolders,
                privateTerms: draft.privateTerms, route: draft.route, doorModelOverride: draft.doorModelOverride,
                localNotes: draft.localNotes.slice(0, NOTES_LIMIT),
              }),
              () => { setDraft(null); onAnnounce(`Saved project "${draft.name.trim()}"`); },
            );
          }}>
            <FormRow label="Project name" htmlFor="project-name-input">
              <input id="project-name-input" type="text" data-autofocus value={draft.name} maxLength={80} placeholder="e.g. Client Audit"
                onChange={(e) => setDraft({ ...draft, name: e.target.value })} className="cloak-input w-full" />
            </FormRow>
            <div className="space-y-1.5">
              <p className="text-[12.5px] font-medium">Folders</p>
              <p className="text-[11.5px] text-sec">Local AI searches only these folders while this project is active.</p>
              {ragFolders.length === 0 ? <p className="text-[12px] text-muted">No indexed folders yet. Add folders in Library or Local Models.</p> : (
                <div className="flex flex-wrap gap-1.5">
                  {ragFolders.map((folder) => {
                    const on = draft.approvedFolders.includes(folder.path);
                    return (
                      <button key={folder.id} type="button" aria-pressed={on}
                        onClick={() => setDraft({ ...draft, approvedFolders: on ? draft.approvedFolders.filter((f) => f !== folder.path) : [...draft.approvedFolders, folder.path] })}
                        className={`rounded-full px-3 py-1 text-[11.5px] font-medium cursor-pointer transition-colors ${on ? "bg-cta text-cta-text" : "bg-subtle border border-strong text-sec"}`}>
                        {folder.name}
                      </button>
                    );
                  })}
                </div>
              )}
            </div>
            <FormRow label="Extra private words" htmlFor="project-terms-input" hint="Added to Privacy Shield whenever this project is active.">
              <textarea id="project-terms-input" rows={2} value={draft.privateTerms} onChange={(e) => setDraft({ ...draft, privateTerms: e.target.value })}
                placeholder="Comma or newline separated names, codenames, or clients" className="cloak-input w-full resize-none" />
            </FormRow>
            <div className="grid gap-3 sm:grid-cols-2">
              <FormRow label="Preferred route" htmlFor="project-route-select">
                <select id="project-route-select" value={draft.route} onChange={(e) => setDraft({ ...draft, route: e.target.value as ProjectRoutePreference })} className="cloak-input w-full">
                  {ROUTE_OPTIONS.map((opt) => <option key={opt.value} value={opt.value}>{opt.label}</option>)}
                </select>
              </FormRow>
              <FormRow label="Connected Apps model" htmlFor="project-model-input">
                <input id="project-model-input" type="text" value={draft.doorModelOverride} onChange={(e) => setDraft({ ...draft, doorModelOverride: e.target.value })}
                  placeholder="Optional model override" className="cloak-input font-mono-cloak w-full" />
              </FormRow>
            </div>
            <FormRow label="Local notes" htmlFor="project-notes-input" hint="Stays strictly on this PC. Never sent to cloud providers."
              actions={<span className="tabular-nums text-[11px] text-muted">{draft.localNotes.length} / {NOTES_LIMIT}</span>}>
              <textarea id="project-notes-input" rows={4} maxLength={NOTES_LIMIT} value={draft.localNotes}
                onChange={(e) => setDraft({ ...draft, localNotes: e.target.value.slice(0, NOTES_LIMIT) })}
                placeholder="Context given to Local AI when this project is active" className="cloak-input w-full resize-none" />
            </FormRow>
            {act.error && <p role="alert" className="text-[12px] text-err">{act.error}</p>}
            <ConfirmActionBar cancelLabel="Back" confirmLabel="Save" busyLabel="Saving…" busy={act.busy} disabled={!draft.name.trim()}
              submitType="submit" onCancel={() => setDraft(null)} />
          </form>
        ) : (
          <>
            <div className="flex items-center justify-between gap-2">
              <p className="text-[12.5px] text-sec">Active project applies in Chat and as the default for Connected Apps.</p>
              <button type="button" onClick={() => openDraft(null)} className="cloak-btn-primary inline-flex shrink-0 items-center gap-1.5">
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
                  <button type="button" disabled={act.busy} className="cloak-btn-secondary shrink-0"
                    onClick={() => void act.run(() => cloakIpc.setActiveProjectProfile(null), () => onAnnounce("Active project: Global default"))}>Use</button>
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
                          p.approvedFolders.length ? `${p.approvedFolders.length} folder${p.approvedFolders.length === 1 ? "" : "s"}` : "No folders",
                          p.privateTerms ? "Extra private words" : null,
                          p.localNotes ? "Local notes" : null,
                          p.doorModelOverride ? `Model: ${p.doorModelOverride}` : null,
                        ].filter(Boolean).join(" · ")}
                      </p>
                    </div>
                    <div className="flex shrink-0 items-center gap-1.5">
                      {!active && (
                        <button type="button" disabled={act.busy} className="cloak-btn-secondary"
                          onClick={() => void act.run(() => cloakIpc.setActiveProjectProfile(p.id), (next) => onAnnounce(`Active project: ${next.projectProfiles.find((x) => x.id === p.id)?.name ?? "Project"}`))}>Use</button>
                      )}
                      <button type="button" disabled={act.busy} onClick={() => openDraft(p)} className="cloak-btn-secondary">Edit</button>
                      <button type="button" disabled={act.busy} aria-label={`Delete ${p.name}`} className="cloak-btn-secondary inline-flex items-center justify-center px-2"
                        onClick={() => void act.run(() => cloakIpc.deleteProjectProfile(p.id), () => onAnnounce(`Removed project "${p.name}"`))}>
                        <Trash2 aria-hidden="true" className="h-3.5 w-3.5" />
                      </button>
                    </div>
                  </div>
                );
              })}
            </div>
            {act.error && <p role="alert" className="text-[12px] text-err">{act.error}</p>}
            <div className="flex justify-end pt-1"><button type="button" onClick={onClose} className="cloak-btn-primary">Done</button></div>
          </>
        )}
      </div>
    </Modal>
  );
}
