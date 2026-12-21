export type BioSubTab = "explore" | "research" | "labs" | "funding" | "notebooks";
export type ScienceEpochDomain = "snapshot" | "lab" | "research" | "stage" | "notebooks";

export interface ScienceNetworkGateDto {
  allowed: boolean;
  viaTor: boolean;
  reason?: string | null;
}

export interface ScienceIdentityStatusDto {
  kind: string;
  label: string;
  configured: boolean;
  configuredHint?: string | null;
  configurableInGui?: boolean;
}

export interface OpenLabsProjectDto {
  projectId: string;
  title: string;
  hypothesisSummary: string;
  evidenceState: string;
  citationCount: number;
  browserUrl: string;
}

export interface BiosResearchResultDto {
  researchId: string;
  question: string;
  synthesisMarkdown: string;
  authorIdentity: string;
  peerReviewStatus: string;
  correctnessAssessment: string;
  citations: string[];
}

export interface MoleculeLabDto {
  labId: string;
  name: string;
  category: string;
  summary: string;
  chainId: number;
  contractAddress: string;
  evidenceState: string;
  privacyNote: string;
}

export interface LabFileEntryDto {
  fileId: string;
  path: string;
  version: number;
  sizeBytes: number;
  contentSha256: string;
  encryptedLocally: boolean;
  encryptionLabel: string;
  agentContributionBadge?: string | null;
}

export interface LabRoleAssignmentDto {
  labId: string;
  memberId: string;
  role: string;
  assignedBy: string;
  updatedAt?: string | null;
}

export interface LabFileRevisionDto {
  version: number;
  contentSha256: string;
  sizeBytes: number;
  authorIdentity: string;
  agentContributionBadge?: string | null;
  serviceModelProvenance?: string | null;
}

export interface LabProvenanceRecordDto {
  fileId: string;
  labId: string;
  path: string;
  latestVersion: number;
  authorIdentity: string;
  agentContributionBadge?: string | null;
  serviceModelProvenance?: string | null;
  citations: string[];
  revisions: LabFileRevisionDto[];
}

export interface ContractManifestEntryDto {
  name: string;
  chainId: number;
  address: string;
  evidenceState: string;
}

export interface ScienceOperationDto {
  opId: string;
  kind?: string | null;
  phase: string;
  privacyProfile?: string | null;
  payloadSha256: string;
  summary: string;
  exactEffect: string;
  proposedBy?: string | null;
}

export interface CorpusOverlapHitDto {
  sourceLabel: string;
  matchedWords: number;
  snippet: string;
}

export interface LeakScanDto {
  passed: boolean;
  secretCount: number;
  piiCount: number;
  binaryUnscanned: boolean;
  privateTermHits: string[];
  corpusOverlapHits: Array<string | CorpusOverlapHitDto>;
  findings: string[];
}

export interface MetadataScrubDto {
  scrubbed: boolean;
  format: string;
  removedFields: string[];
  warning?: string | null;
}

export interface DisclosurePreviewDto {
  payloadSha256: string;
  exactPreview: string;
  reversible: boolean;
  leakScan?: LeakScanDto | null;
  metadataScrubbed?: MetadataScrubDto | null;
}

export interface OpenLabsPostDraftDto {
  draftId: string;
  title: string;
  body: string;
  citations: string[];
  frozenSha256: string;
  readyForReview: boolean;
  disclosure?: DisclosurePreviewDto | null;
  browserUrl: string;
}

export interface BioLaunchListingDto {
  launchId: string;
  name: string;
  thesisSummary: string;
  fundingStatus: string;
  chainId: number;
  contractAddress: string;
  evidenceState: string;
  writeSupported: boolean;
  watched: boolean;
  browserUrl: string;
}

export interface MoleculeTokenizationDto {
  targetId: string;
  title: string;
  onchainState: {
    protocol: string;
    chainId: number;
    chainName: string;
    contractName: string;
    contractAddress: string;
    eip55Verified: boolean;
    evidenceState: string;
    writeSupported: boolean;
    observedSummary: string;
  };
  legalRights: {
    rightsInterpretation: string;
    computesPatentOwnershipPct: boolean;
    agentCanAcceptLegalTerms: boolean;
    ownershipWarning: string;
    browserHandoffUrl: string;
  };
}

export interface ScienceWorkspaceSnapshotDto {
  networkGate: ScienceNetworkGateDto;
  envelopeVerified: boolean;
  rightsInterpretation: string;
  identities: ScienceIdentityStatusDto[];
  openlabs: OpenLabsProjectDto[];
  openlabsDrafts?: OpenLabsPostDraftDto[];
  cachedResearch: BiosResearchResultDto[];
  labs: MoleculeLabDto[];
  launches?: BioLaunchListingDto[];
  tokenization?: MoleculeTokenizationDto[];
  contracts: ContractManifestEntryDto[];
  operations: ScienceOperationDto[];
}

export interface StagedSciencePayloadDto {
  stageId: string;
  labId?: string | null;
  fileName: string;
  sizeBytes: number;
  frozenSha256: string;
  readyForReview: boolean;
  disclosure?: DisclosurePreviewDto | null;
}

export interface BioResearchPreviewDto {
  mode: string;
  note: string;
  disclosurePreview: DisclosurePreviewDto;
}

export interface ScienceEnvCheckDto {
  name: string;
  ready: boolean;
  detail: string;
}

export interface ScienceLocalEnvDto {
  platform: string;
  arch: string;
  bioemu2MlxSupported: boolean;
  bioemu2EngineNote: string;
  pinnedMarimoVersion: string;
  installCommand: string;
  canInstallMarimo?: boolean;
  installBlockedReason?: string | null;
  checks: ScienceEnvCheckDto[];
}

export interface NotebookCellDto {
  cellId: string;
  name: string;
  cellType: string;
  code: string;
}

export interface ProposedCellEditDto {
  proposalId: string;
  cellId: string;
  proposedCode: string;
  rationale: string;
  proposedBy: string;
  committed: boolean;
}

export interface NotebookDocumentDto {
  documentId: string;
  title: string;
  sourcePath?: string | null;
  trustState: string;
  runtimeKind: string;
  localDocumentRevision: number;
  cells: NotebookCellDto[];
  proposedEdits: ProposedCellEditDto[];
  dependencies: string[];
}

export interface NotebookSnapshotDto {
  pinnedMarimoVersion: string;
  sandboxHonestyNotice: string;
  notebooks: NotebookDocumentDto[];
}

export interface ScienceTemplateSpec {
  id: string;
  title: string;
  subtitle: string;
}

export const SCIENCE_TEMPLATES: readonly ScienceTemplateSpec[] = [
  {
    id: "bioemu2-mlx",
    title: "BioEmu2 · Conformational Studio",
    subtitle: "Boltzmann basins, RMSD trajectory, Cα contact map & local PDB parser",
  },
  {
    id: "biodao-portfolio",
    title: "Bio Protocol BioDAOs · Portfolio",
    subtitle: "Filterable VitaDAO, AthenaDAO, CerebrumDAO, CryoDAO, HairDAO & BibTeX",
  },
  {
    id: "bio-ai-evidence",
    title: "Bio × AI · Evidence & Meta-Analysis",
    subtitle: "PRISMA study filter, pure-Python forest plot, pooled SMD & I²",
  },
  {
    id: "local-bio-models",
    title: "Local Bio Models Comparison",
    subtitle: "Compare BioEmu2-MLX, ESMC-300M, ESM-2 650M, BioMistral 7B & MedGemma 4B",
  },
];

export const BIO_AGENT_WORKFLOWS: ReadonlyArray<{
  id: string;
  title: string;
  summary: string;
  tools: readonly string[];
  prompt: string;
}> = [
  {
    id: "literature-review",
    title: "Literature & Evidence Synthesis",
    summary: "Search OpenLabs + build a cited local marimo notebook (literature only).",
    tools: ["cloak_bio_search_research", "cloak_notebook_create", "cloak_notebook_propose_cell_edit"],
    prompt:
      "Use Cloak MCP tools cloak_bio_search_research, cloak_notebook_create, and "
      + "cloak_notebook_propose_cell_edit to compile a cited local literature synthesis "
      + "with BibTeX references. Stay strictly within published literature and benign analysis.",
  },
  {
    id: "pdb-analysis",
    title: "Local Protein Trajectory Notebook",
    summary: "Create a local offline marimo notebook to inspect PDB Cα RMSD & Rg.",
    tools: ["cloak_notebook_create", "cloak_notebook_attach_file", "cloak_notebook_propose_cell_edit"],
    prompt:
      "Use cloak_notebook_create and cloak_notebook_propose_cell_edit to scaffold a local "
      + "offline marimo notebook computing C-alpha RMSD, radius of gyration, and Boltzmann "
      + "cluster occupancy from a read-only granted .pdb trajectory file.",
  },
  {
    id: "molecule-airlock",
    title: "Molecule Lab Airlock Submission",
    summary: "Scan a report with IP X-Ray and queue a local room upload for owner approval.",
    tools: ["cloak_mol_list_labs", "cloak_mol_stage_upload", "cloak_mol_propose_upload"],
    prompt:
      "Use cloak_mol_list_labs to find a writable localDraft lab, scan my summary via "
      + "cloak_mol_stage_upload, and queue a localConfidential upload via "
      + "cloak_mol_propose_upload for my OS owner approval.",
  },
];

export const RIGHTS_NOT_COMPUTED = "Rights interpretation: Not computed by Cloak";

/**
 * Monotonic `(generation, revision)` gate guarding every Bio/Molecule/marimo async write.
 * Prevents stale out-of-order IPC responses from clobbering newer state or firing stale errors.
 */
export function createScienceEpochGate() {
  const gen: Record<ScienceEpochDomain, number> = {
    snapshot: 0,
    lab: 0,
    research: 0,
    stage: 0,
    notebooks: 0,
  };
  const committedRev: Record<ScienceEpochDomain, number> = {
    snapshot: 0,
    lab: 0,
    research: 0,
    stage: 0,
    notebooks: 0,
  };
  return {
    begin(domain: ScienceEpochDomain): { generation: number; revision: number } {
      gen[domain] += 1;
      return { generation: gen[domain], revision: committedRev[domain] + 1 };
    },
    isCurrent(domain: ScienceEpochDomain, token: { generation: number; revision: number }): boolean {
      return gen[domain] === token.generation && token.revision > committedRev[domain];
    },
    commit(domain: ScienceEpochDomain, token: { generation: number; revision: number }): boolean {
      if (!this.isCurrent(domain, token)) return false;
      committedRev[domain] = token.revision;
      return true;
    },
    invalidate(domain: ScienceEpochDomain): void {
      gen[domain] += 1;
    },
    invalidateAll(): void {
      (Object.keys(gen) as ScienceEpochDomain[]).forEach((k) => {
        gen[k] += 1;
      });
    },
  };
}

export function singleLine(raw: string | null | undefined, fallback: string): string {
  const clean = (raw ?? "").replace(/\s+/g, " ").trim();
  return clean || fallback;
}

export function formatCorpusHit(hit: string | CorpusOverlapHitDto): string {
  if (typeof hit === "string") return hit;
  return `${hit.sourceLabel} (${hit.matchedWords}w): ${hit.snippet}`;
}

export function filterScienceItems<T>(
  items: readonly T[],
  query: string,
  fields: (item: T) => ReadonlyArray<string | null | undefined>,
): T[] {
  const q = query.trim().toLowerCase();
  if (!q) return items.slice();
  return items.filter((item) =>
    fields(item).some((val) => (val ?? "").toLowerCase().includes(q)),
  );
}

export function buildBibtexEntry(
  id: string,
  title: string,
  author: string,
  citations: readonly string[],
): string {
  const safeKey = id.replace(/[^a-zA-Z0-9]+/g, "_").replace(/^_+|_+$/g, "") || "cloak_bio_note";
  const esc = (s: string) => s.replace(/\{/g, "(").replace(/\}/g, ")");
  return [
    `@misc{${safeKey},`,
    `  title = {${esc(title)}},`,
    `  author = {${esc(author)}},`,
    `  note = {${esc(citations.join("; "))}}`,
    "}",
  ].join("\n");
}

export function isActionableScienceOp(op: ScienceOperationDto): boolean {
  return (
    op.phase === "prepared"
    || op.phase === "reconciling"
    || op.phase === "challengeRequested"
    || (op.phase === "approved" && op.kind === "stageOpenLabsPost")
  );
}

export function isLegalHandoffOp(op: ScienceOperationDto): boolean {
  return op.privacyProfile === "legal" || op.kind === "moleculeTokenizationProposal";
}

export function honestEngineSummary(platform: "windows" | "macos" | "linux"): {
  bioemu2MlxAvailable: boolean;
  headline: string;
  detail: string;
} {
  if (platform === "macos") {
    return {
      bioemu2MlxAvailable: true,
      headline: "Apple Silicon BioEmu2-MLX & Metal 3D",
      detail: "Local conformational sampling and 3D PDB inspection run directly on Apple Silicon.",
    };
  }
  const osName = platform === "windows" ? "Windows" : "Linux";
  return {
    bioemu2MlxAvailable: false,
    headline: `${osName} Science & marimo Runtime`,
    detail:
      "BioEmu2-MLX requires Apple Silicon (macOS). Local Python/marimo notebooks, "
      + "CUDA/CPU bio models, OpenLabs, Molecule IP X-Ray, and Cloak Agent MCP workflows "
      + `run natively on ${osName}.`,
  };
}

export function evaluateAirlockBlockReason(opts: {
  stagedPassed: boolean;
  isLocalWritableLab: boolean;
  visibility: string;
  envelopeVerified: boolean;
}): { kind: "scan" | "readOnlyLab" | "envelope" | null; message: string } {
  if (!opts.stagedPassed) {
    return {
      kind: "scan",
      message: "Remove flagged secrets, personal info, or private terms, then re-check.",
    };
  }
  if (!opts.isLocalWritableLab) {
    return {
      kind: "readOnlyLab",
      message:
        "Selected Base Lab is read-only until verified against an official Molecule registry.",
    };
  }
  if (opts.visibility === "privateEncryptedLocally" && !opts.envelopeVerified) {
    return {
      kind: "envelope",
      message:
        "Encrypted Molecule cloud sync awaits upstream cipher verification. "
        + "Choose Local Confidential to save locally now.",
    };
  }
  return { kind: null, message: "" };
}
