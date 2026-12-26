import type { AgentSessionSnapshotDto, GgufModelStatusDto } from "../types/cloak.ts";
import { isGgufRunnable } from "./modelCandidates.ts";

export function isAgentActivePhase(
  phase: AgentSessionSnapshotDto["phase"] | null | undefined,
): boolean {
  return phase === "running" || phase === "stopping" || phase === "finishing_save";
}

export function isNewerAgentSnapshot(
  prev: Pick<AgentSessionSnapshotDto, "generation" | "revision"> | null,
  next: Pick<AgentSessionSnapshotDto, "generation" | "revision">,
): boolean {
  if (!prev) return true;
  if (next.generation !== prev.generation) return next.generation > prev.generation;
  return next.revision >= prev.revision;
}

export function agentStageLabel(
  snapshot: Pick<
    AgentSessionSnapshotDto,
    "phase" | "progressStage" | "progressDetail"
  > | null,
  startingModel = false,
): string {
  if (startingModel) return "Starting model";
  if (!snapshot) return "Working on this device";
  if (snapshot.phase === "stopping") return "Stopping";
  if (snapshot.phase === "finishing_save") return "Finishing save";
  if (snapshot.progressDetail && snapshot.progressDetail.trim().length > 0) {
    return snapshot.progressDetail;
  }
  switch (snapshot.progressStage) {
    case "starting_model":
      return "Starting model";
    case "reading_file":
      return "Reading file";
    case "waiting_for_model":
      return "Waiting for model";
    case "proposing_patch":
      return "Preparing suggested edit";
    case "answering":
      return "Finishing reply";
    default:
      return "Working on this device";
  }
}

export function agentPrimaryActionLabel(
  snapshot: Pick<AgentSessionSnapshotDto, "isSampleProject" | "messages"> | null,
): string {
  if (snapshot?.isSampleProject && snapshot.messages.length === 0) {
    return "Check version";
  }
  return "Run";
}

export function agentSavedConfirmation(
  fileName: string,
  isSampleProject: boolean,
): string {
  return isSampleProject
    ? `Saved ${fileName} on this device. Cloak didn’t publish the site.`
    : `Saved ${fileName} on this device.`;
}

export function agentStaleConflictMessage(fileName: string): string {
  return `Someone edited ${fileName}. Check it again before saving.`;
}

export function isStaleProposalError(
  snapshot: Pick<AgentSessionSnapshotDto, "lastErrorCode"> | null,
): boolean {
  return snapshot?.lastErrorCode === "stale_file";
}

export function installedBuiltInAgentModels(
  models: ReadonlyArray<GgufModelStatusDto>,
): GgufModelStatusDto[] {
  return models.filter((m) => m.installed && isGgufRunnable(m));
}

export function selectBuiltInAgentModel(
  models: ReadonlyArray<GgufModelStatusDto>,
  preferredNameOrId: string | null | undefined,
): GgufModelStatusDto | null {
  const installed = installedBuiltInAgentModels(models);
  if (installed.length === 0) return null;
  if (preferredNameOrId) {
    const exact = installed.find(
      (m) => m.id === preferredNameOrId || m.name === preferredNameOrId,
    );
    if (exact) return exact;
  }
  return installed.find((m) => m.recommended) ?? installed[0] ?? null;
}

export function recommendedBuiltInDownload(
  models: ReadonlyArray<GgufModelStatusDto>,
): GgufModelStatusDto | null {
  const runnable = models.filter((m) => !m.installed && isGgufRunnable(m));
  return runnable.find((m) => m.recommended) ?? runnable[0] ?? null;
}
