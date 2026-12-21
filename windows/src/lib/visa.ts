import type { CloakPlatform } from "./platform";

import type { TaskmarketRichTaskSummaryDto } from "../types/cloak";

export function visaPreview(task: TaskmarketRichTaskSummaryDto): VisaBriefDto {
  return {
    id: task.id,
    title: task.title.trim() || task.referenceCode || task.id,
    description: task.descriptionPreview,
    flagged: task.briefSafety.flagged,
    reward: task.rewardMicroUsd,
    source: null,
    due: null,
    reviewSeconds: task.settlement.reviewWindowSecs ?? null,
  };
}

export type VisaPage = "overview" | "tasks" | "activity";
export type VisaSubmissionOutcome = "unknown" | "waiting" | "submitted" | "declined";

export interface VisaBriefDto {
  id: string;
  title: string;
  description: string;
  flagged: boolean;
  reward: number | null;
  source: string | null;
  due: number | null;
  reviewSeconds: number | null;
}

export interface VisaArtifactDto {
  name: string;
  mime: string;
  digest: string;
  size: number;
  scrubbed: boolean;
  flagged: boolean;
}

export interface VisaDraftDto {
  task: VisaBriefDto;
  text: string;
  files: VisaArtifactDto[];
  revision: number;
  updated: number;
}

export interface VisaListingDto {
  task: VisaBriefDto;
  deposit: number | null;
  feeCap: number | null;
  visibility: string | null;
  verifiedWorker: boolean;
  terms: string;
  eligible: boolean;
}

export interface VisaAccountDto {
  agent: string;
  name: string;
  wallet: string;
  directory: string;
  balance: number | null;
  allowance: number | null;
  refreshed: number;
}

export type VisaRuntimeState =
  | "ready"
  | "notInstalled"
  | "nodeMissing"
  | "nodeUnverified"
  | "wrongVersion"
  | "entryMismatch"
  | "dependenciesDrifted"
  | "unsupportedPlatform"
  | "error";

export interface VisaInspectionDto {
  state: VisaRuntimeState;
  version: string | null;
  expectedVersion: string;
  fingerprint: string | null;
  nodeVerified: boolean;
  entryVerified: boolean;
  dependenciesVerified: boolean;
  canInstall: boolean;
  ready: boolean;
  detail: string;
}

export interface VisaSubmissionDto {
  id: string;
  task: string;
  title: string;
  updated: number;
  outcome: VisaSubmissionOutcome;
  matchesAccount?: boolean;
}

export interface VisaProposalDto {
  id: string;
  project: string;
  taskId: string;
  taskTitle: string;
  draftRevision: number;
  draftSha256: string;
  termsSha256: string;
  exactEffect: string;
  rationale: string;
  proposedBy: string;
  status: string;
  createdAt: string;
  expiresAt: string;
  policyEpoch: number;
  postureHash: string;
  maxCostMicroUsd: number;
}

export interface VisaEventDto {
  project: string;
  time: number;
  title: string;
}

export interface VisaSnapshotDto {
  enabled: boolean;
  disclosure: number | null;
  account: VisaAccountDto | null;
  workspace: {
    drafts: Record<string, VisaDraftDto>;
    recordedPayouts?: Record<string, number>;
    results: VisaListingDto[];
    partial: boolean;
    searched: number | null;
    query: string;
    alternative: boolean;
    unrestricted: boolean;
  };
  activity: VisaEventDto[];
  submissions: VisaSubmissionDto[];
  proposals: VisaProposalDto[];
  policyEpoch: number;
  postureHash: string;
  settingUp: boolean;
  link: string | null;
  inspection: VisaInspectionDto | null;
  reviewClean: boolean | null;
  message: string | null;
}

export const VISA_CONSOLE_URL = "https://app.visacli.sh";
export const VISA_DOCS_URL = "https://app.visacli.sh/docs/client-integrations";
export const VISA_AGENTS_URL = "https://app.visacli.sh/agents";
export const VISA_WALLET_URL = "https://app.visacli.sh/wallet";

export function formatOusdMicros(micros: number | null | undefined): string {
  if (typeof micros !== "number" || !Number.isFinite(micros) || micros < 0) {
    return "Unverified";
  }
  const whole = Math.floor(micros / 1_000_000);
  const frac = String(Math.floor(micros % 1_000_000)).padStart(6, "0");
  return `${whole.toLocaleString("en-US")}.${frac} OUSD`;
}

export function validateVisaHandoffUrl(raw: string, agentConnected: boolean): boolean {
  try {
    const u = new URL(raw.trim());
    if (
      u.protocol !== "https:" ||
      u.hostname !== "app.visacli.sh" ||
      u.username !== "" ||
      u.password !== "" ||
      u.port !== ""
    ) {
      return false;
    }
    const seg = u.pathname.split("/").filter(Boolean)[0] ?? "";
    if (["connect", "setup", "approve", "approvals", "agents"].includes(seg)) {
      return true;
    }
    return !agentConnected && u.pathname === "/protected-agent";
  } catch {
    return false;
  }
}

export function visaInstallCommand(os: CloakPlatform): string {
  if (os === "windows") {
    return "npm install -g --prefix \"$env:LOCALAPPDATA\\cloak\\visa-cli\" --ignore-scripts @visa/cli@5.0.1";
  }
  return "npm install -g --prefix \"$HOME/.local/share/cloak/visa-cli\" --ignore-scripts @visa/cli@5.0.1";
}

export function buildVisaAgentPrompt(): string {
  return (
    "Use Cloak's local Visa MCP tools (cloak_visa_status, cloak_visa_list_tasks, " +
    "cloak_visa_draft_save, cloak_visa_review_draft, cloak_visa_propose_submission) " +
    "to prepare and stage a free 0 OUSD bounty submission for my review. " +
    "Never bypass Cloak's secret checks or spend funds."
  );
}

export function submissionOutcomeLabel(outcome: VisaSubmissionOutcome): string {
  switch (outcome) {
    case "unknown":
      return "Outcome unknown. Check the original submission.";
    case "waiting":
      return "Waiting for your approval in Visa";
    case "submitted":
      return "Submitted. Payout unconfirmed.";
    case "declined":
      return "Declined";
  }
}

export function formatUnixStamp(seconds: number | null | undefined): string {
  if (typeof seconds !== "number" || !Number.isFinite(seconds) || seconds <= 0) {
    return "Unverified";
  }
  return new Date(seconds * 1000).toLocaleString("en-US", {
    month: "short",
    day: "numeric",
    year: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });
}

export function isProductionVisaDirectory(directory: string): boolean {
  return directory === "production" || directory === "https://agenticdirectory.visa.com";
}
