import { useCallback, useEffect, useRef, useState } from "react";
import { FolderOpen, Play, Search, ShieldCheck, Sparkles } from "lucide-react";
import type {
  AppStateSnapshot,
  CrossSeedRepoMatchDto,
  CrossSeedScanResultDto,
  DiscoveredModelRootDto,
  DownloadTransportMode,
  LocalTorrentInspectDto,
  ModelShareStatusDto,
  NostrFaceCatalogEntryDto,
  NostrFaceCatalogResponseDto,
  OpenFaceAuditedItemDto,
  OpenFaceBrowseResponseDto,
  OpenFaceEndangeredResponseDto,
  OpenFaceFilePreviewDto,
  OpenFaceSelectionDto,
  OpenFaceSnapshotSyncDto,
  PirateFaceHomeDto,
  PirateFaceLookupDto,
  SeedingPolicyDto,
  SeedingPolicyPreset,
  ServerlessVerifyDto,
  Sha256ProvenanceResponseDto,
  VerifiedNostrFaceEventDto,
  WeightDedupeReportDto,
} from "../types/cloak";
import { errText, formatBytes, formatInt } from "../lib/format";
import { useKeyedAsync, usePolling, useSeqGuard } from "../lib/hooks";
import { cloakIpc, pickFolderDialog, plural } from "../lib/ipc";
import { moveTabFocus } from "../lib/navigation";
import { fileManagerLabel } from "../lib/platform";
import {
  checkDownloadDiskSpace,
  evaluateSwarmPosture,
  formatSpeedBps,
  friendlySwarmError,
  groupGgufQuantOptions,
  hardwareFitVerdict,
  isPreviewableTextPath,
  recommendedQuantId,
  seederClarityLabel,
  selectedDownloadBytes,
  type SwarmQuantOption,
} from "../lib/swarmClient";
import { ConfirmModal, Modal, StatusPill } from "./Controls";
import { OutsideLink } from "./Feedback";
import { ItemRow, ProgressBar, SectionCard, StatusNote, SubtlePanel } from "./primitives";

type HubTab = "discover" | "spotlight" | "library" | "inspect";
type BreakFixtureMode = "live" | "demo" | "worst" | "empty" | "one" | "many";

const OPENFACE_ONION_URL = "http://khhesi4kbuidv7rxsrvxhzfltwpfycnfhqu6ss2tlml347o7xlu5krid.onion";
const HUB_TABS: ReadonlyArray<{ id: HubTab; label: string }> = [
  { id: "discover", label: "Discover" },
  { id: "spotlight", label: "Spotlight & Rescue" },
  { id: "library", label: "Library & Seeding" },
  { id: "inspect", label: "Inspect & Pack" },
];
const CATEGORIES: ReadonlyArray<[string, string]> = [
  ["all", "All"], ["chat", "Chat"], ["coding", "Coding"], ["vision", "Vision"],
  ["audio", "Audio"], ["embeddings", "Embeddings"], ["image", "Image"], ["dataset", "Datasets"],
];
const SORT_MODES: ReadonlyArray<[string, string]> = [
  ["recommended", "Recommended"], ["most_seeded", "Most Seeded"],
  ["endangered", "Endangered"], ["smallest", "Smallest"], ["newest", "Newest"],
];
const SEED_PRESETS: ReadonlyArray<{ id: SeedingPolicyPreset; title: string; detail: string; cap: number; budget: number; ttl: number }> = [
  { id: "conservative", title: "Conservative", detail: "1 MiB/s · 10 GiB · 24h", cap: 1 << 20, budget: 10 * 1073741824, ttl: 24 },
  { id: "polite", title: "Polite", detail: "5 MiB/s · 25 GiB · 72h", cap: 5 << 20, budget: 25 * 1073741824, ttl: 72 },
  { id: "contributor", title: "Contributor", detail: "20 MiB/s · 100 GiB · 7d", cap: 20 << 20, budget: 100 * 1073741824, ttl: 168 },
];
const DEFAULT_POLICY: SeedingPolicyDto = {
  preset: "polite", uploadCapBps: 5 << 20, byteBudget: 25 * 1073741824, ttlHours: 72,
  pauseOnBattery: true, pauseWhenActive: true, autoRescueEndangered: false, storageBudgetBytes: 50 * 1073741824,
};
const TRANSFER_PHASE: Record<string, string> = {
  checking: "Checking…", starting: "Starting…", downloading: "Downloading", verifying: "Verifying…",
  stopping: "Stopping…", seeding: "Sharing", completed: "Completed", failed: "Failed", cancelled: "Cancelled", stopped: "Stopped",
};
const TRANSFER_KIND: Record<string, string> = {
  "download-https": "Fast HTTPS", "download-p2p": "Confined P2P", "download-hybrid": "Hybrid P2P + HTTPS", seed: "Read-only Seed",
};
const isHexSha256 = (s: string) => /^[0-9a-f]{64}$/i.test(s.trim());
const canStopPhase = (phase: string) => ["checking", "starting", "downloading", "seeding"].includes(phase);
const isOngoingPhase = (phase: string) => ["checking", "starting", "downloading", "verifying", "stopping", "seeding"].includes(phase);
const cleanLicense = (raw: string | null | undefined) => raw?.trim() || "License unspecified";
const clampPct = (v: number) => (Number.isFinite(v) ? Math.min(100, Math.max(0, v)) : 0);

function readInitialDevFixture(): BreakFixtureMode {
  if (!import.meta.env.DEV || typeof window === "undefined") return "live";
  const raw = new URLSearchParams(window.location.search).get("swarmData");
  return raw === "demo" || raw === "worst" || raw === "empty" || raw === "one" || raw === "many" ? raw : "live";
}

function devFixtureStatus(mode: BreakFixtureMode): ModelShareStatusDto | null {
  if (mode === "live") return null;
  const r40 = (c: string) => c.repeat(40), r64 = (c: string) => c.repeat(64);
  const count = mode === "empty" ? 0 : mode === "one" ? 1 : mode === "many" ? 1000 : mode === "demo" ? 2 : 3;
  const installs: ModelShareStatusDto["coordinator"]["installs"] = {};
  for (let i = 1; i <= count; i += 1) {
    const id = `inst-sha256-3d03cee8-${String(i).padStart(4, "0")}`;
    installs[id] = {
      installId: id, artifactId: `sha256:${i}`, groupId: "openface-snapshot", runtimeViewDir: "/tmp",
      repoId: mode === "worst" && i === 1 ? "northwind-ai-research-collective/Qwen3.8-235B-Benachrichtigungseinstellungen-GGUF-Q4_K_M" : mode === "demo" && i === 1 ? "LYSIOS/Inkling-2-Mini-OBLITERATED" : `Qwen/Qwen3-0.6B-FP8-${i}`,
      licenseSpdx: mode === "worst" && i === 2 ? "   " : "Apache-2.0",
      totalBytes: mode === "one" ? 1 : 9_090_000_000,
    };
  }
  const baseT = { selection: null, installId: null, infohashV2: null, uploadCapBps: null, error: null, updatedAt: "2026-12-14T12:00:00Z" };
  const liveTransfers: ModelShareStatusDto["liveTransfers"] = mode === "worst" ? [
    { ...baseT, id: "t1", kind: "download-hybrid", repoId: "northwind-ai-research-collective/Qwen3.8-235B-Benachrichtigungseinstellungen-GGUF-Q4_K_M", infohashV1: r40("a"), infohashV2: r64("b"), phase: "downloading", downloadedBytes: 35_000_000_000, uploadedBytes: 0, totalBytes: 31_780_000_000, livePeers: 1284, downloadSpeedBps: 90_875_000, uploadSpeedBps: 0 },
    { ...baseT, id: "t2", kind: "download-p2p", repoId: "Đặng-Thị-Ngọc-Hân/نور-الهدى-<script>alert(1)</script>", infohashV1: r40("c"), phase: "failed", downloadedBytes: 4096, uploadedBytes: 0, totalBytes: 9_090_000_000, livePeers: 0, downloadSpeedBps: 0, uploadSpeedBps: 0, error: "SHA-256 verification failed for https://mirror.northwind-industries-holdings.example.test/api/v1/torrents/very-long-unbreakable-hash.torrent" },
  ] : mode === "one" ? [
    { ...baseT, id: "o1", kind: "download-https", repoId: "j/x", infohashV1: r40("1"), phase: "completed", downloadedBytes: 1, uploadedBytes: 0, totalBytes: 1, livePeers: 1, downloadSpeedBps: 0, uploadSpeedBps: 0 },
  ] : mode === "demo" ? [
    { ...baseT, id: "d1", kind: "download-https", repoId: "LYSIOS/Inkling-2-Mini-OBLITERATED", infohashV1: r40("4"), phase: "downloading", downloadedBytes: 3_420_000_000, uploadedBytes: 0, totalBytes: 6_140_000_000, livePeers: 0, downloadSpeedBps: 88_400_000, uploadSpeedBps: 0 },
  ] : [];
  return {
    posture: { platform: "windows", sandboxMode: "appcontainer-pending", detail: "Dev fixture posture", sandboxEnforced: true, parentDeathWired: true },
    capabilities: { protocolVersion: 1, engineName: "librqbit", engineVersion: "9.1.0", disableUploadCompiled: true, v1ExactMetainfo: true, hybridV1V2Interop: true, upnpDisabledByDefault: true, lsdDisabledByDefault: true, dhtDisabledInV1Pilot: false, readOnlySeedSupported: true },
    coordinator: { policyEpoch: 4, securityProfile: "privateCloud", offlineSessionEnforced: false, installs },
    liveTransfers,
    workerBinaryAvailable: true,
    seedBlocks: mode === "worst" ? { "inst-sha256-3d03cee8-0002": "The saved permission allows downloads only." } : {},
    fsProbe: mode === "worst" ? { probed: true, supportsSparseFiles: false, supportsHardLinks: false, warning: "Drive lacks sparse files and hard links (exFAT/SMB). Downloads reserve 2× disk space." } : { probed: true, supportsSparseFiles: true, supportsHardLinks: true, warning: null },
    seedingPolicy: DEFAULT_POLICY,
    pendingProposals: mode === "worst" ? [{ id: "prop-1", repoId: "northwind-ai-research-collective/Benachrichtigungseinstellungen-GGUF", rationale: "Proposed by Claude Code (<script>alert(1)</script>)", proposedBy: "Claude Code", status: "pending", createdAt: "2026-12-14T12:00:00Z", verifiedInLocalSnapshot: true }] : [],
  };
}

function devFixtureBrowse(mode: BreakFixtureMode): OpenFaceBrowseResponseDto | null {
  if (mode === "live") return null;
  const r40 = (c: string) => c.repeat(40), r64 = (c: string) => c.repeat(64);
  const mk = (id: string, repoId: string, bytes: number, seeders: number, extra: Partial<OpenFaceAuditedItemDto> = {}): OpenFaceAuditedItemDto => ({
    selection: {
      id, mirrorUrl: "https://openface.co", repoType: "model", repoId, revision: r40("a"), subset: "",
      partIndex: 0, partTotal: 0, infohashV1: r40("1"), infohashV2: r64("2"), manifestSha256: r64("2"),
      signedPayloadSha256: r64("2"), archiveOnly: true, trustPolicyVersion: "openface-witness-v2",
    },
    downloadIssue: null,
    files: [
      { path: "model-Q4_K_M.gguf", size: Math.max(1, Math.floor(bytes * 0.4)), sha256: r64("3"), url: "https://huggingface.co/example" },
      { path: "model-Q8_0.gguf", size: Math.max(1, Math.floor(bytes * 0.6)), sha256: r64("4"), url: "https://huggingface.co/example" },
      { path: "README.md", size: 2048, sha256: r64("5"), url: "https://huggingface.co/example" },
    ],
    repoId, revision: r40("a"), repoType: "model", upstreamUrl: `https://huggingface.co/${repoId}`,
    license: "Apache-2.0", totalSizeBytes: bytes, fileCount: 3, formats: ["gguf"],
    infohashV1: r40("1"), infohashV2: r64("2"), magnetUri: `magnet:?xt=urn:btih:${r40("1")}`,
    seederCount: seeders, trackerSeeders: seeders, trackerLeechers: 2, health: seeders < 3 ? "endangered" : "healthy",
    hasTorrentBlob: true, locallyVerifiedWitnesses: 2, validSignatureCount: 2, trustBadge: "openFaceWitnessAttested",
    pickleWarningFiles: [], hasPythonCode: false, pythonWarningFiles: [], verifiedWitnessLabels: ["openface-witness-1"],
    isOfficialOrg: true, typosquatOf: null, seedingEligible: true, seedingDenialReason: null,
    summary: "Ed25519-verified open-weight model bundle.", torrentUrl: "https://openface.co/t.torrent",
    category: "chat", tags: ["gguf"], createdAt: "2026-12-14T00:00:00Z", ...extra,
  });
  if (mode === "empty") return { mirrorUrl: "https://openface.co", total: 0, items: [], note: "Dev empty fixture.", stats: { total_repos: 0, verified_repos: 0, endangered_count: 0, active_swarm_seeders: 0, active_swarm_leechers: 0 } };
  if (mode === "one") return { mirrorUrl: "https://openface.co", total: 1, items: [mk("one", "j/x", 1, 1)], note: "Dev single-item fixture." };
  if (mode === "many") {
    const items = Array.from({ length: 1000 }, (_, i) => mk(`many-${i}`, `community-archive/model-variant-${String(i + 1).padStart(4, "0")}`, (i + 1) * 512_000_000, i + 1, { isOfficialOrg: i % 4 === 0 }));
    return { mirrorUrl: "https://openface.co", total: 1000, items, note: "Dev 1,000-row performance fixture." };
  }
  if (mode === "worst") {
    return {
      mirrorUrl: "https://mirror.northwind-industries-holdings.example.test", total: 1_000_000,
      stats: { total_repos: 1_000_000, verified_repos: 1_000_000, endangered_count: 12_840, active_swarm_seeders: 999_999, active_swarm_leechers: 42_000 },
      note: "Worst-case /break-ui fixture (long names, RTL/CJK/emoji, XSS literal, missing fields, incomplete split shards).",
      items: [
        mk("worst-1", "qwen-official/Qwen3.8-235B-A22B-Instruct-Benachrichtigungseinstellungen-GGUF-Q4_K_M-FINAL-v12", 498_474_749_563, 1_000_000, {
          license: "   ", isOfficialOrg: false, typosquatOf: "Qwen", locallyVerifiedWitnesses: 0,
          pickleWarningFiles: ["pytorch_model-00001.bin", "weights/head.pt"], hasPythonCode: true, pythonWarningFiles: ["modeling_custom.py"],
          seedingEligible: false, category: "coding",
          summary: "Benachrichtigungseinstellungen — 王秀英 نور الهدى 👩🏽‍💻 <script>alert(1)</script> long multi-script model summary testing wrapping.",
          files: [
            { path: "model-Q4_K_M-00001-of-00003.gguf", size: 80_000_000_000, sha256: r64("a"), url: "https://example.test/1" },
            { path: "model-Q4_K_M-00003-of-00003.gguf", size: 80_000_000_000, sha256: r64("b"), url: "https://example.test/3" },
            { path: "modeling_custom.py", size: 4096, sha256: r64("c"), url: "https://example.test/py" },
          ],
        }),
        mk("worst-2", "Đặng-Thị-Ngọc-Hân/王秀英-نور-الهدى-👩🏽‍💻-<script>alert(1)</script>", 0, 0, { license: null, formats: [], category: "vision" }),
      ],
    };
  }
  return {
    mirrorUrl: "https://openface.co", total: 428,
    stats: { total_repos: 428, verified_repos: 428, endangered_count: 37, active_swarm_seeders: 1842, active_swarm_leechers: 84 },
    note: "Demo fixture — OpenFace SQLite FTS5 catalog.",
    items: [
      mk("demo-1", "LYSIOS/Inkling-2-Mini-OBLITERATED", 6_140_000_000, 113, { isOfficialOrg: false, category: "chat" }),
      mk("demo-2", "Qwen/Qwen3-Coder-14B-GGUF", 8_950_000_000, 2, { isOfficialOrg: true, category: "coding" }),
    ],
  };
}

interface PendingP2pDownload {
  kind: "openface" | "pirateface" | "nostrface";
  transport: DownloadTransportMode;
  selection?: OpenFaceSelectionDto;
  includePatterns: string[];
  pfLookup?: PirateFaceLookupDto;
  nfEvent?: VerifiedNostrFaceEventDto;
  rawEventJson?: string | null;
}

export function ModelSwarmHub({ state, onOpenLocalChat, onAnnounce }: {
  state: AppStateSnapshot; onOpenLocalChat: () => void; onAnnounce: (msg: string) => void;
}) {
  const [tab, setTab] = useState<HubTab>("discover");
  const [devFixture, setDevFixture] = useState<BreakFixtureMode>(readInitialDevFixture);
  const [status, setStatus] = useState<ModelShareStatusDto | null>(null);
  const [hw, setHw] = useState<{ ramBytes: number; freeDiskBytes: number | null }>({ ramBytes: 16 * 1073741824, freeDiskBytes: null });
  const [flt, setFlt] = useState({ mirrorUrl: "https://openface.co", query: "", category: "all", health: "all", sortBy: "recommended", fitsOnly: false, safeOnly: true, officialOnly: false, useTor: false, offlineOnly: true });
  const [allowDht, setAllowDht] = useState(false);
  const [nfCatalog, setNfCatalog] = useState<NostrFaceCatalogResponseDto | null>(null);
  const [snapshotInfo, setSnapshotInfo] = useState<OpenFaceSnapshotSyncDto | null>(null);
  const [browse, setBrowse] = useState<OpenFaceBrowseResponseDto | null>(null);
  const [browseLimit, setBrowseLimit] = useState(12);
  const [transfersLimit, setTransfersLimit] = useState(12);
  const [installsLimit, setInstallsLimit] = useState(12);
  const [proposalsLimit, setProposalsLimit] = useState(12);
  const [checkingIds, setCheckingIds] = useState<string[]>([]);
  const [selectedQuantByItem, setSelectedQuantByItem] = useState<Record<string, string>>({});
  const [transportByItem, setTransportByItem] = useState<Record<string, DownloadTransportMode>>({});
  const [detailItem, setDetailItem] = useState<OpenFaceAuditedItemDto | null>(null);
  const [preview, setPreview] = useState<{ path: string | null; data: OpenFaceFilePreviewDto | null; error: string | null; loading: boolean }>({ path: null, data: null, error: null, loading: false });
  const [pfHome, setPfHome] = useState<PirateFaceHomeDto | null>(null);
  const [pfLookup, setPfLookup] = useState<PirateFaceLookupDto | null>(null);
  const [endangered, setEndangered] = useState<OpenFaceEndangeredResponseDto | null>(null);
  const [policy, setPolicy] = useState<SeedingPolicyDto>(DEFAULT_POLICY);
  const [dedupe, setDedupe] = useState<WeightDedupeReportDto | null>(null);
  const [confirmDedupe, setConfirmDedupe] = useState(false);
  const [cs, setCs] = useState({ roots: [] as DiscoveredModelRootDto[], customDir: "", scan: null as CrossSeedScanResultDto | null });
  const [insp, setInsp] = useState({
    input: "",
    torrent: null as LocalTorrentInspectDto | null,
    sha: null as Sha256ProvenanceResponseDto | null,
    nfSha: [] as NostrFaceCatalogEntryDto[],
    serverless: null as ServerlessVerifyDto | null,
    rawServerless: "",
    lastSha: "",
  });
  const [pack, setPack] = useState({ folder: "", repoId: "", revision: "", license: "Apache-2.0" });
  const [pendingP2p, setPendingP2p] = useState<PendingP2pDownload | null>(null);
  const [pendingSeedId, setPendingSeedId] = useState<string | null>(null);
  const [dismissed, setDismissed] = useState<string[]>([]);
  const [notice, setNotice] = useState<string | null>(null);
  const [adoptedBanner, setAdoptedBanner] = useState<string | null>(null);
  const [statusError, setStatusError] = useState<string | null>(null);

  const op = useKeyedAsync();
  const statusSeq = useSeqGuard(), browseSeq = useSeqGuard(), previewSeq = useSeqGuard(), inspectSeq = useSeqGuard();
  const pfLookupSeq = useSeqGuard(), nfSeq = useSeqGuard(), policySeq = useSeqGuard(), dedupeSeq = useSeqGuard();
  const autoLoadedRef = useRef(false);
  const browseRef = useRef<OpenFaceBrowseResponseDto | null>(null);
  browseRef.current = browse;
  const fltRef = useRef(flt);
  fltRef.current = flt;

  const activeStatus = devFixture === "live" ? status : devFixtureStatus(devFixture);
  const posture = evaluateSwarmPosture({
    securityProfile: state.securityProfile,
    offlineSessionEnforced: Boolean(state.offlineSessionEnforced),
    useTorControlPlane: flt.useTor,
    mirrorIsOnion: flt.mirrorUrl.trim().toLowerCase().includes(".onion"),
    offlineSnapshotOnly: flt.offlineOnly,
    statusLoaded: Boolean(activeStatus),
    statusError,
    sandboxEnforced: Boolean(activeStatus?.posture.sandboxEnforced),
    workerBinaryAvailable: Boolean(activeStatus?.workerBinaryAvailable),
    sandboxDetail: activeStatus?.posture.detail,
  });
  const effectiveTorRef = useRef(posture.effectiveTor);
  effectiveTorRef.current = posture.effectiveTor;
  const maxFitBytes = Math.floor(hw.ramBytes * 0.65);
  const maxFitRef = useRef(maxFitBytes);
  maxFitRef.current = maxFitBytes;
  const supportsHardLinks = activeStatus?.fsProbe?.supportsHardLinks ?? true;

  const liveTransfers = (activeStatus?.liveTransfers ?? []).filter((t) => !dismissed.includes(t.id));
  const ongoing = liveTransfers.filter((t) => isOngoingPhase(t.phase));
  const installs = Object.values(activeStatus?.coordinator.installs ?? {}).sort((a, b) => a.installId.localeCompare(b.installId));
  const proposals = activeStatus?.pendingProposals ?? [];
  const inProgress = (ih1: string) => checkingIds.includes(ih1) || ongoing.some((t) => t.kind !== "seed" && t.infohashV1 === ih1);
  const runSwarmOp = useCallback(<T,>(key: string, fn: () => Promise<T>) =>
    op.run(key, async () => { try { return await fn(); } catch (e) { throw new Error(friendlySwarmError(errText(e))); } }), [op]);
  const resolveItemQuant = (item: OpenFaceAuditedItemDto) => {
    const quants = groupGgufQuantOptions(item.files ?? []);
    const recId = recommendedQuantId(quants, hw.ramBytes) ?? "";
    const selectedId = selectedQuantByItem[item.selection.id] ?? recId;
    const opt = quants.find((q) => q.id === selectedId);
    const targetBytes = selectedDownloadBytes(item.totalSizeBytes, selectedId, quants);
    const fit = hardwareFitVerdict(targetBytes, hw.ramBytes);
    const disk = checkDownloadDiskSpace(targetBytes, hw.freeDiskBytes, supportsHardLinks);
    return { quants, recId, selectedId, opt, targetBytes, fit, disk };
  };

  const runBrowse = useCallback((override?: Partial<typeof flt> & { append?: boolean }) => {
    const append = Boolean(override?.append);
    if (append && (op.isBusy("more") || op.isBusy("browse") || !browseRef.current?.hasMore)) return;
    const eff = { ...fltRef.current, ...override };
    const offset = append ? (browseRef.current?.nextOffset ?? browseRef.current?.items.length ?? 0) : 0;
    const seq = browseSeq.next();
    if (!append) { setBrowse(null); setBrowseLimit(12); setPendingP2p(null); }
    void op.run(append ? "more" : "browse", async () => {
      try {
        const res = await cloakIpc.browseOpenFaceCatalog({
          mirrorUrl: eff.offlineOnly ? null : eff.mirrorUrl,
          query: eff.query,
          category: eff.category === "all" ? null : eff.category,
          health: eff.health === "all" ? null : eff.health,
          sortBy: eff.sortBy,
          limit: 25,
          offset,
          maxSizeBytes: eff.fitsOnly ? maxFitRef.current : null,
          safeOnly: eff.safeOnly,
          officialOnly: eff.officialOnly,
          viaTor: eff.offlineOnly ? false : effectiveTorRef.current,
          offlineSnapshotOnly: eff.offlineOnly,
        });
        if (!browseSeq.isCurrent(seq)) return;
        if (!append) { setBrowse(res); return; }
        setBrowse((prev) => {
          if (!prev) return res;
          const seen = new Set(prev.items.map((i) => i.selection.id));
          return { ...res, items: [...prev.items, ...res.items.filter((i) => !seen.has(i.selection.id))], stats: res.stats ?? prev.stats };
        });
        setBrowseLimit((n) => n + res.items.length);
      } catch (e) {
        if (browseSeq.isCurrent(seq)) throw new Error(friendlySwarmError(errText(e)));
      }
    });
  }, [browseSeq, op]);

  const runBrowseRef = useRef(runBrowse);
  runBrowseRef.current = runBrowse;

  const refreshStatus = useCallback(async () => {
    const seq = statusSeq.next();
    try {
      const snap = await cloakIpc.getModelShareStatus();
      if (!statusSeq.isCurrent(seq)) return;
      setStatus(snap);
      setStatusError(null);
      if (snap.seedingPolicy) setPolicy(snap.seedingPolicy);
      if (snap.snapshotInfo) {
        setSnapshotInfo(snap.snapshotInfo);
        if (!autoLoadedRef.current) {
          autoLoadedRef.current = true;
          runBrowseRef.current({ offlineOnly: true });
        }
      }
    } catch (e) {
      if (statusSeq.isCurrent(seq)) setStatusError(friendlySwarmError(errText(e) || "Could not load Swarm status."));
    }
  }, [statusSeq]);

  useEffect(() => {
    void refreshStatus();
  }, [refreshStatus, state.securityProfile, state.offlineSessionEnforced]);

  useEffect(() => {
    const seq = nfSeq.next();
    void cloakIpc.getCachedNostrFaceCatalog().then((cat) => {
      if (nfSeq.isCurrent(seq) && cat) setNfCatalog(cat);
    }, () => {});
  }, [nfSeq]);

  useEffect(() => {
    void cloakIpc.getLocalModelsEnhanced().then((e) => {
      setHw({ ramBytes: (e.catalog.memoryGb ?? 16) * 1073741824, freeDiskBytes: e.catalog.freeDiskBytes ?? null });
    }, () => {});
  }, [state.securityProfile, state.offlineSessionEnforced]);

  useEffect(() => {
    if (!import.meta.env.DEV || typeof window === "undefined") return;
    const url = new URL(window.location.href);
    if (devFixture === "live") url.searchParams.delete("swarmData");
    else url.searchParams.set("swarmData", devFixture);
    window.history.replaceState({}, "", url.toString());
  }, [devFixture]);

  useEffect(() => {
    if (!posture.p2pAllowed) {
      setPendingP2p(null);
      setPendingSeedId(null);
      setAllowDht(false);
    }
  }, [posture.p2pAllowed]);
  useEffect(() => { if (pendingSeedId && activeStatus?.seedBlocks?.[pendingSeedId]) setPendingSeedId(null); }, [pendingSeedId, activeStatus]);
  usePolling(devFixture === "live" && ongoing.length > 0, 1500, refreshStatus);

  const patchFlt = (patch: Partial<typeof flt>, autoRequeryIfLocal = false) => {
    browseSeq.invalidate();
    setPendingP2p(null);
    const next = { ...flt, ...patch };
    setFlt(next);
    if (autoRequeryIfLocal && next.offlineOnly && snapshotInfo) {
      runBrowse(next);
    }
  };

  const openDetail = (item: OpenFaceAuditedItemDto) => {
    previewSeq.invalidate();
    setPreview({ path: null, data: null, error: null, loading: false });
    setDetailItem(item);
    const readme = item.files.find((f) => f.path.toLowerCase() === "readme.md");
    if (readme && devFixture === "live") loadFilePreview(item, readme);
  };

  const loadFilePreview = (item: OpenFaceAuditedItemDto, file: { path: string; sha256: string }) => {
    const seq = previewSeq.next();
    setPreview({ path: file.path, data: null, error: null, loading: true });
    void cloakIpc.previewOpenFaceFile({
      mirrorUrl: item.selection.mirrorUrl || flt.mirrorUrl, repoType: item.repoType, repoId: item.repoId,
      revision: item.revision, subset: item.selection.subset || null, path: file.path,
      expectedSha256: file.sha256, viaTor: posture.effectiveTor,
    }).then(
      (data) => { if (previewSeq.isCurrent(seq)) setPreview({ path: file.path, data, error: null, loading: false }); },
      (e) => { if (previewSeq.isCurrent(seq)) setPreview({ path: file.path, data: null, error: friendlySwarmError(errText(e)), loading: false }); },
    );
  };

  const startOpenFaceDl = (selection: OpenFaceSelectionDto, includePatterns: string[], transport: DownloadTransportMode) => {
    if (inProgress(selection.infohashV1)) return;
    setNotice(null);
    setCheckingIds((p) => [...p, selection.infohashV1]);
    const needsP2p = transport !== "httpsOnly";
    void runSwarmOp(`dl:${selection.id}`, async () => {
      try {
        const t = await cloakIpc.startOpenFaceDownload({
          selection, includePatterns, useP2p: needsP2p, transportMode: transport,
          allowDht, viaTor: posture.effectiveTor || selection.mirrorUrl.toLowerCase().includes(".onion"),
          explicitP2pConsent: needsP2p,
        });
        setNotice(`Started ${TRANSFER_KIND[t.kind] ?? transport} download for ${t.repoId}.`);
        setTab("library");
        await refreshStatus();
      } finally {
        setCheckingIds((p) => p.filter((x) => x !== selection.infohashV1));
      }
    });
  };

  const startPfDl = (lookup: PirateFaceLookupDto, transport: DownloadTransportMode) => {
    const needsP2p = transport !== "httpsOnly";
    void runSwarmOp(`pf:${lookup.repoId}`, async () => {
      const t = await cloakIpc.startPirateFaceDownload({
        repoId: lookup.repoId, quant: lookup.activeQuant, includePatterns: [], licenseHint: lookup.license,
        expectedRevision: lookup.revision, expectedInfohash: lookup.infohash, expectedManifestFingerprint: lookup.manifestFingerprint ?? null,
        useP2p: needsP2p, transportMode: transport, allowDht, viaTor: posture.effectiveTor, explicitP2pConsent: needsP2p,
      });
      setNotice(`Started Pirate Face ${TRANSFER_KIND[t.kind] ?? transport} for ${t.repoId}.`);
      setTab("library");
      await refreshStatus();
    });
  };

  const startNfDl = (ev: VerifiedNostrFaceEventDto, transport: DownloadTransportMode, rawEventJson?: string | null) => {
    const needsP2p = transport !== "httpsOnly";
    void runSwarmOp(`nf:${ev.repoId}`, async () => {
      const t = await cloakIpc.startNostrFaceDownload({
        repoId: ev.repoId, includePatterns: [], expectedRevision: ev.revision, expectedInfohashV2: ev.infohashV2,
        rawEventJson: rawEventJson ?? null, useP2p: needsP2p, transportMode: transport, allowDht,
        viaTor: posture.effectiveTor, explicitP2pConsent: needsP2p,
      });
      setNotice(`Started NostrFace ${TRANSFER_KIND[t.kind] ?? transport} for ${t.repoId}.`);
      setTab("library");
      await refreshStatus();
    });
  };

  const syncSnapshot = () => {
    setNotice(null);
    void runSwarmOp("sync", async () => {
      const info = await cloakIpc.syncOpenFaceSnapshot({ mirrorUrl: flt.mirrorUrl, viaTor: posture.effectiveTor, forceRefresh: true, offlineOnly: false });
      setSnapshotInfo(info);
      setFlt((p) => ({ ...p, offlineOnly: true }));
      setNotice(`Synced local OpenFace catalog (${formatInt(info.verifiedEntries)} verified entries indexed in SQLite FTS5).`);
      runBrowse({ offlineOnly: true });
    });
  };

  const updatePolicy = (next: SeedingPolicyDto) => {
    const seq = policySeq.next();
    setPolicy(next);
    void runSwarmOp("policy", async () => {
      const saved = await cloakIpc.setModelShareSeedingPolicy(next);
      if (policySeq.isCurrent(seq)) {
        setPolicy(saved);
        onAnnounce(`Updated seeding policy to ${saved.preset}.`);
      }
    });
  };

  const runInspect = () => {
    const raw = insp.input.trim();
    if (!raw) return;
    const seq = inspectSeq.next();
    setInsp((p) => ({
      ...p,
      torrent: null,
      sha: null,
      nfSha: [],
      serverless: null,
      rawServerless: "",
      lastSha: isHexSha256(raw) ? raw.toLowerCase() : "",
    }));
    void op.run("inspect", async () => {
      try {
        if (raw.startsWith("{")) {
          const sv = await cloakIpc.verifyOpenFaceServerless({ payloadJson: raw });
          if (inspectSeq.isCurrent(seq)) setInsp((p) => ({ ...p, serverless: sv, rawServerless: raw }));
        } else if (isHexSha256(raw)) {
          const [sh, nfHits] = await Promise.all([
            cloakIpc.findOpenFaceSha256({ sha256: raw.toLowerCase(), includePirateface: false }),
            cloakIpc.findNostrFaceSha256(raw.toLowerCase()),
          ]);
          if (inspectSeq.isCurrent(seq)) setInsp((p) => ({ ...p, sha: sh, nfSha: nfHits }));
        } else {
          const tr = await cloakIpc.inspectLocalTorrent(raw);
          if (inspectSeq.isCurrent(seq)) setInsp((p) => ({ ...p, torrent: tr }));
        }
      } catch (e) {
        if (inspectSeq.isCurrent(seq)) throw new Error(friendlySwarmError(errText(e)));
      }
    });
  };

  const shownBrowse = devFixture === "live" ? browse : devFixtureBrowse(devFixture);
  const shownItems = shownBrowse?.items ?? [];
  const ramGb = Math.round(hw.ramBytes / 1073741824);

  return (
    <div className="space-y-4 text-[12.5px] [overflow-wrap:anywhere]">
      {import.meta.env.DEV && (
        <SubtlePanel className="flex flex-wrap items-center gap-2 p-2 text-[11px]">
          <span className="font-semibold text-sec">Dev UI Test:</span>
          {(["live", "demo", "worst", "empty", "one", "many"] as const).map((m) => (
            <button key={m} type="button" onClick={() => setDevFixture(m)} className={devFixture === m ? "cloak-btn-primary text-[11px]" : "cloak-btn-secondary text-[11px]"}>{m}</button>
          ))}
        </SubtlePanel>
      )}

      <SectionCard
        title="OpenFace Model Hub"
        subtitle="Ed25519-verified decentralized Hugging Face catalog · 8× parallel HTTPS & confined P2P · 1-click Local Chat & :8742 adoption"
        className="p-4 space-y-3"
        actions={
          <div className="flex flex-wrap items-center gap-2">
            <StatusPill tone={posture.p2pAllowed ? "green" : "neutral"}>
              {posture.p2pAllowed
                ? "Swarm Ready"
                : flt.offlineOnly
                  ? "Offline Catalog"
                  : state.offlineSessionEnforced
                    ? "Offline Session"
                    : state.securityProfile === "localOnly"
                      ? "Local PC only"
                      : state.securityProfile === "anonCloud"
                        ? "Anonymous Cloud (Tor)"
                        : "Cloud allowed"}
            </StatusPill>
            {ongoing.some((t) => canStopPhase(t.phase)) && (
              <button type="button" disabled={op.isBusy("stop")} onClick={() => void runSwarmOp("stop", async () => { await cloakIpc.stopModelShare(null); await refreshStatus(); })} className="cloak-btn-secondary text-err">Stop All</button>
            )}
          </div>
        }
      >
        <div className="flex flex-wrap items-center justify-between gap-2 text-[11.5px]">
          <div className="flex flex-wrap items-center gap-1.5">
            {([["Local Snapshot", true, null], ["openface.co", false, "https://openface.co"], ["Tor .onion", false, OPENFACE_ONION_URL]] as const).map(([label, off, mirror]) => {
              const active = off ? flt.offlineOnly : (!flt.offlineOnly && flt.mirrorUrl === mirror);
              return (
                <button key={label} type="button" onClick={() => {
                  const patch: Partial<typeof flt> = { offlineOnly: off, ...(mirror ? { mirrorUrl: mirror } : {}), ...(mirror === OPENFACE_ONION_URL ? { useTor: true } : mirror ? { useTor: state.securityProfile === "anonCloud" } : {}) };
                  patchFlt(patch, off);
                }} className={active ? "cloak-btn-primary text-[11px]" : "cloak-btn-secondary text-[11px]"}>{label}</button>
              );
            })}
            <label className="inline-flex items-center gap-1 text-sec"><input type="checkbox" disabled={flt.offlineOnly} checked={flt.useTor} onChange={(e) => patchFlt({ useTor: e.target.checked })} />Via Tor</label>
            <label
              className="inline-flex items-center gap-1 text-sec"
              title="Opt in to BitTorrent Mainline DHT peer discovery when P2P transfers or seeding are active. Off by default."
            >
              <input
                type="checkbox"
                disabled={!posture.p2pAllowed}
                checked={allowDht}
                onChange={(e) => setAllowDht(e.target.checked)}
              />
              Allow DHT
            </label>
          </div>
          <div className="flex flex-wrap items-center gap-2 tabular-nums text-muted">
            <span>{ramGb} GB RAM{hw.freeDiskBytes != null ? ` · ${formatBytes(hw.freeDiskBytes)} free` : ""}</span>
            {snapshotInfo && <span>· {formatInt(snapshotInfo.verifiedEntries)} verified</span>}
            <button type="button" disabled={op.isBusy("sync") || !posture.canQueryControlPlane} onClick={syncSnapshot} className="cloak-btn-secondary text-[11px]">{op.isBusy("sync") ? "Syncing…" : "Sync Local Catalog"}</button>
          </div>
        </div>

        <div role="tablist" aria-label="OpenFace Hub sections" onKeyDown={moveTabFocus} className="flex flex-wrap gap-1.5 border-t border-hairline pt-2.5">
          {HUB_TABS.map((t) => {
            const active = tab === t.id;
            const badge = t.id === "library" ? ongoing.length + proposals.length : 0;
            return (
              <button key={t.id} type="button" role="tab" aria-selected={active} onClick={() => setTab(t.id)} className={active ? "cloak-btn-primary text-[11.5px]" : "cloak-btn-secondary text-[11.5px]"}>
                {t.label}{badge > 0 ? ` (${badge})` : ""}
              </button>
            );
          })}
        </div>

        <StatusNote notice={notice} error={op.error ?? statusError} />
        {adoptedBanner && (
          <SubtlePanel className="flex flex-wrap items-center justify-between gap-2 p-2.5 text-[12px]">
            <span className="inline-flex items-center gap-1.5 text-ok"><ShieldCheck aria-hidden="true" className="h-4 w-4 shrink-0" />{adoptedBanner}</span>
            <div className="flex items-center gap-2">
              <button type="button" onClick={onOpenLocalChat} className="cloak-btn-primary text-[11px]">Open Local Chat</button>
              <button type="button" onClick={() => setAdoptedBanner(null)} className="cloak-btn-secondary text-[11px]">Dismiss</button>
            </div>
          </SubtlePanel>
        )}

        {tab === "discover" && (
          <div className="space-y-3">
            <form className="flex flex-wrap gap-1.5" onSubmit={(e) => { e.preventDefault(); if (posture.canBrowseCatalog) runBrowse(); }}>
              <input aria-label="Search OpenFace catalog" value={flt.query} onChange={(e) => patchFlt({ query: e.target.value })} maxLength={160} placeholder={flt.offlineOnly ? "Search verified local catalog instantly (0 network egress)…" : "Search OpenFace mirror (Qwen, DeepSeek, Whisper)…"} className="cloak-input min-w-0 flex-1" />
              <select aria-label="Sort models" value={flt.sortBy} onChange={(e) => { patchFlt({ sortBy: e.target.value }); runBrowse({ sortBy: e.target.value }); }} className="cloak-input w-36 shrink-0">
                {SORT_MODES.map(([id, label]) => <option key={id} value={id}>{label}</option>)}
              </select>
              <button type="submit" disabled={op.isBusy("browse") || !posture.canBrowseCatalog} className="cloak-btn-primary shrink-0 inline-flex items-center gap-1"><Search aria-hidden="true" className="h-3.5 w-3.5" />{op.isBusy("browse") ? "Searching…" : flt.offlineOnly ? "Search Local" : "Browse Live"}</button>
            </form>

            <div className="flex flex-wrap items-center gap-1.5">
              {CATEGORIES.map(([id, label]) => (
                <button key={id} type="button" onClick={() => { setFlt((p) => ({ ...p, category: id })); if (snapshotInfo || !flt.offlineOnly) runBrowse({ category: id }); }} className={flt.category === id ? "cloak-btn-primary text-[11px]" : "cloak-btn-secondary text-[11px]"}>{label}</button>
              ))}
            </div>

            <div className="flex flex-wrap items-center gap-3 text-[11.5px] text-sec">
              <label className="inline-flex items-center gap-1"><input type="checkbox" checked={flt.fitsOnly} onChange={(e) => patchFlt({ fitsOnly: e.target.checked }, true)} />Fits this PC (≤ {formatBytes(maxFitBytes)})</label>
              <label className="inline-flex items-center gap-1"><input type="checkbox" checked={flt.safeOnly} onChange={(e) => patchFlt({ safeOnly: e.target.checked }, true)} />Hide pickle &amp; Python</label>
              <label className="inline-flex items-center gap-1"><input type="checkbox" checked={flt.officialOnly} onChange={(e) => patchFlt({ officialOnly: e.target.checked }, true)} />Official orgs only</label>
            </div>

            {posture.catalogBlockedReason && (
              <SubtlePanel className="flex flex-wrap items-center justify-between gap-2 p-2.5 text-[11.5px] text-sec">
                <span>{posture.catalogBlockedReason}</span>
                {posture.canOfferLocalSnapshotSwitch && <button type="button" onClick={() => { setFlt((p) => ({ ...p, offlineOnly: true })); runBrowse({ offlineOnly: true }); }} className="cloak-btn-secondary text-[11px]">Use Local Snapshot</button>}
              </SubtlePanel>
            )}

            {!shownBrowse && !op.isBusy("browse") ? (
              <SubtlePanel className="p-4 space-y-2">
                <p className="font-semibold">Instant Private OpenFace Catalog</p>
                <p className="text-[12px] text-sec">Sync OpenFace’s gzipped catalog snapshot once to search thousands of Ed25519-verified models locally via SQLite FTS5 with zero search queries sent over the network.</p>
                <div className="flex flex-wrap gap-2">
                  <button type="button" disabled={op.isBusy("sync") || !posture.canQueryControlPlane} onClick={syncSnapshot} className="cloak-btn-primary text-[11.5px]">{op.isBusy("sync") ? "Syncing…" : "Sync Local Verified Catalog"}</button>
                  <button type="button" disabled={!posture.canQueryControlPlane} onClick={() => { setFlt((p) => ({ ...p, offlineOnly: false, mirrorUrl: "https://openface.co" })); runBrowse({ offlineOnly: false, mirrorUrl: "https://openface.co" }); }} className="cloak-btn-secondary text-[11.5px]">Browse openface.co Live</button>
                </div>
              </SubtlePanel>
            ) : shownItems.length === 0 && !op.isBusy("browse") ? (
              <SubtlePanel className="p-3 text-sec">No models matched your current filters. Try clearing search text or switching category to All.</SubtlePanel>
            ) : (
              <>
                <div className="grid gap-2.5 md:grid-cols-2">
                  {shownItems.slice(0, browseLimit).map((item) => {
                    const { quants, recId, selectedId: selQuant, opt, targetBytes, fit, disk } = resolveItemQuant(item);
                    const busy = inProgress(item.selection.infohashV1);
                    return (
                      <SubtlePanel key={item.selection.id} className="p-3 space-y-2 min-w-0 flex flex-col justify-between">
                        <div className="space-y-1.5 min-w-0">
                          <div className="flex items-start justify-between gap-2 min-w-0">
                            <p dir="auto" className="font-semibold text-[12.5px] min-w-0 break-words">{item.repoId}</p>
                            <div className="text-right shrink-0 tabular-nums">
                              <p className="text-[11.5px] font-semibold">{formatBytes(targetBytes)}</p>
                              <p className={`text-[10.5px] ${fit.tone === "ok" ? "text-ok" : fit.tone === "warn" ? "text-warn" : fit.tone === "err" ? "text-err" : "text-muted"}`}>{fit.label}</p>
                            </div>
                          </div>
                          <div className="flex flex-wrap items-center gap-1.5 text-[11px]">
                            {item.isOfficialOrg && <StatusPill tone="green">Official</StatusPill>}
                            {item.typosquatOf && <StatusPill tone="amber">Looks like {item.typosquatOf}</StatusPill>}
                            {item.locallyVerifiedWitnesses > 0 && <StatusPill tone="green">Verified ({formatInt(item.locallyVerifiedWitnesses)})</StatusPill>}
                            {item.category && <span className="rounded-full bg-hover px-2 py-0.5 text-[10.5px] text-sec">{item.category}</span>}
                            {(item.pickleWarningFiles.length > 0 || item.hasPythonCode) && <StatusPill tone="amber">{item.hasPythonCode ? "Python" : "Pickle"}</StatusPill>}
                          </div>
                          {item.summary && <p dir="auto" className="text-[11.5px] text-sec line-clamp-2">{item.summary}</p>}
                          <p className="text-[11px] text-muted tabular-nums">{seederClarityLabel(item.seederCount)} · {cleanLicense(item.license)}</p>
                          {quants.length >= 2 && (
                            <select aria-label={`Select quant for ${item.repoId}`} value={selQuant} onChange={(e) => setSelectedQuantByItem((p) => ({ ...p, [item.selection.id]: e.target.value }))} className="cloak-input text-[11px] w-full">
                              <option value="">All files ({formatBytes(item.totalSizeBytes)})</option>
                              {quants.map((q) => <option key={q.id} value={q.id}>{q.displayName} · {formatBytes(q.totalBytes)}{q.id === recId ? " ★" : ""}</option>)}
                            </select>
                          )}
                          {disk.status === "insufficient" && <p className="text-[11px] text-warn tabular-nums">Need {formatBytes(disk.requiredBytes)} free, have {formatBytes(disk.availableBytes)}.</p>}
                        </div>
                        <div className="flex flex-wrap items-center justify-between gap-2 pt-1 border-t border-hairline">
                          <button type="button" onClick={() => openDetail(item)} className="cloak-btn-secondary text-[11px]">Model Card &amp; Files</button>
                          {busy ? (
                            <span role="status" className="text-[11px] font-medium text-sec">
                              Downloading model…
                            </span>
                          ) : (
                            <button
                              type="button"
                              disabled={
                                Boolean(item.downloadIssue)
                                || !posture.httpsAllowed
                                || opt?.isComplete === false
                                || disk.status === "insufficient"
                              }
                              onClick={() => startOpenFaceDl(item.selection, opt?.includePatterns ?? [], "httpsOnly")}
                              className="cloak-btn-primary text-[11px]"
                            >
                              Download
                            </button>
                          )}
                        </div>
                      </SubtlePanel>
                    );
                  })}
                </div>
                <div className="flex flex-wrap items-center gap-2 text-[11px] text-muted tabular-nums">
                  <span>Showing {Math.min(browseLimit, shownItems.length)} of {shownItems.length} loaded{shownBrowse && shownBrowse.total > shownItems.length ? ` (${formatInt(shownBrowse.total)} total)` : ""}</span>
                  {shownItems.length > browseLimit && <button type="button" onClick={() => setBrowseLimit((n) => n + 12)} className="cloak-btn-secondary text-[11px]">Show more</button>}
                  {shownItems.length <= browseLimit && shownBrowse?.hasMore && <button type="button" disabled={op.isBusy("more")} onClick={() => runBrowse({ append: true })} className="cloak-btn-secondary text-[11px]">{op.isBusy("more") ? "Loading…" : "Load next page"}</button>}
                </div>
              </>
            )}
          </div>
        )}

        {tab === "spotlight" && (
          <div className="space-y-3">
            <SubtlePanel className="p-3 space-y-2">
              <ItemRow
                primary={<span className="font-semibold">NostrFace Decentralized Catalog (BIP-340 + BEP-52)</span>}
                secondary="Schnorr-signed KIND:2003 listings synced from nostrface.co, .onion, or directly from Nostr relays."
                actions={
                  <div className="flex flex-wrap gap-1.5">
                    <button
                      type="button"
                      disabled={op.isBusy("nfSync") || !posture.canQueryControlPlane}
                      onClick={() => {
                        const seq = nfSeq.next();
                        void runSwarmOp("nfSync", async () => {
                          const cat = await cloakIpc.syncNostrFaceCatalog({
                            forceRefresh: true,
                            offlineOnly: false,
                            viaTor: posture.effectiveTor,
                          });
                          if (nfSeq.isCurrent(seq)) setNfCatalog(cat);
                        });
                      }}
                      className="cloak-btn-secondary text-[11px]"
                    >
                      {op.isBusy("nfSync") ? "Syncing…" : "Sync NostrFace"}
                    </button>
                    <button
                      type="button"
                      disabled={op.isBusy("nfRelay") || !posture.canQueryControlPlane}
                      onClick={() => {
                        const seq = nfSeq.next();
                        void runSwarmOp("nfRelay", async () => {
                          const cat = await cloakIpc.browseNostrFaceRelays({ limit: 100, viaTor: posture.effectiveTor });
                          if (nfSeq.isCurrent(seq)) setNfCatalog(cat);
                        });
                      }}
                      className="cloak-btn-secondary text-[11px]"
                    >
                      {op.isBusy("nfRelay") ? "Querying…" : "Query Nostr Relays"}
                    </button>
                  </div>
                }
              />
              {nfCatalog && (
                <p className="text-[11px] text-muted tabular-nums">
                  {formatInt(nfCatalog.entries.length)} verified · {nfCatalog.apiBase}{nfCatalog.fromCache ? " (cached)" : ""}
                </p>
              )}
              {nfCatalog?.entries.slice(0, 8).map((entry) => {
                const ev = entry.event;
                const busy = op.isBusy(`nf:${ev.repoId}`);
                return (
                  <SubtlePanel key={`${ev.eventId}:${ev.repoId}`} className="p-2.5 space-y-1.5 text-[11.5px]">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <strong dir="auto" className="min-w-0 break-all">{ev.repoId}</strong>
                      {ev.trustedOfficialIndexer && <StatusPill tone="green">Official Indexer</StatusPill>}
                      {entry.openfaceWitnessVerified && <StatusPill tone="green">OpenFace Verified</StatusPill>}
                      {ev.seedingEligible && <StatusPill tone="green">Seedable</StatusPill>}
                    </div>
                    <p className="text-[11px] text-muted tabular-nums">
                      {seederClarityLabel(entry.seeders)} · {formatBytes(ev.totalSizeBytes)} ·{" "}
                      {cleanLicense(ev.license)} · rev {ev.revision.slice(0, 10)}
                    </p>
                    <div className="flex flex-wrap gap-2">
                      <button
                        type="button"
                        disabled={!posture.httpsAllowed || busy}
                        onClick={() => startNfDl(ev, "httpsOnly")}
                        className="cloak-btn-primary text-[11px]"
                      >
                        {busy ? "Starting…" : "Download Fast HTTPS"}
                      </button>
                      <button
                        type="button"
                        disabled={!posture.p2pAllowed || busy || (!ev.trustedOfficialIndexer && !entry.openfaceWitnessVerified)}
                        onClick={() => setPendingP2p({ kind: "nostrface", transport: "autoHybrid", includePatterns: [], nfEvent: ev })}
                        className="cloak-btn-secondary text-[11px]"
                      >
                        Download Hybrid P2P…
                      </button>
                    </div>
                  </SubtlePanel>
                );
              })}
            </SubtlePanel>

            <SubtlePanel className="p-3 space-y-2">
              <ItemRow primary={<span className="font-semibold">Pirate Face Live Spotlight</span>}
                secondary="Community seeding campaigns cross-checked against your local verified OpenFace snapshot."
                actions={<button type="button" disabled={op.isBusy("pfHome") || !posture.canQueryControlPlane} onClick={() => void runSwarmOp("pfHome", async () => { setPfHome(await cloakIpc.getPirateFaceHome({ viaTor: posture.effectiveTor })); })} className="cloak-btn-secondary text-[11px]">{op.isBusy("pfHome") ? "Loading…" : "Refresh Spotlight"}</button>} />
              {pfHome?.spotlights.slice(0, 6).map((sp) => (
                <SubtlePanel key={`${sp.repoId}:${sp.infohash}`} className="p-2.5 space-y-1 text-[11.5px]">
                  <ItemRow primary={<strong dir="auto">{sp.repoId}</strong>}
                    actions={<button type="button" disabled={op.isBusy("pfLookup") || !posture.canQueryControlPlane} onClick={() => {
                      const seq = pfLookupSeq.next();
                      void runSwarmOp("pfLookup", async () => {
                        const res = await cloakIpc.lookupPirateFaceRepo({ repoId: sp.repoId, viaTor: posture.effectiveTor });
                        if (pfLookupSeq.isCurrent(seq)) setPfLookup(res);
                      });
                    }} className="cloak-btn-secondary text-[11px]">Inspect Quants</button>} />
                  <ProgressBar percent={clampPct(sp.progressPct)} label={sp.repoId} tone="ok" />
                  <p className="text-[11px] text-muted tabular-nums">{formatInt(sp.seeders)} / {formatInt(sp.targetSeeders)} {plural(sp.targetSeeders, "seeder", "seeders")} ({clampPct(sp.progressPct)}%) · {formatBytes(sp.sizeBytes)} · {cleanLicense(sp.license)}</p>
                </SubtlePanel>
              ))}
              {pfLookup && (
                <SubtlePanel className="p-2.5 space-y-1.5 text-[11.5px]">
                  <ItemRow primary={<strong dir="auto">{pfLookup.repoId}</strong>} actions={<button type="button" onClick={() => { pfLookupSeq.invalidate(); setPfLookup(null); }} className="cloak-btn-secondary text-[11px]">Close</button>} />
                  <p className="font-mono-cloak text-[11px] text-muted tabular-nums">rev {pfLookup.revision.slice(0, 12)} · {plural(pfLookup.seeders, "peer", "peers")} · {plural(pfLookup.files.length, "file", "files")} · {cleanLicense(pfLookup.license)}</p>
                  <div className="flex flex-wrap gap-2">
                    {pfLookup.hfBacked && <button type="button" disabled={!posture.httpsAllowed || op.isBusy(`pf:${pfLookup.repoId}`)} onClick={() => startPfDl(pfLookup, "httpsOnly")} className="cloak-btn-primary text-[11px]">Download Fast HTTPS</button>}
                    <button type="button" disabled={!posture.p2pAllowed || op.isBusy(`pf:${pfLookup.repoId}`)} onClick={() => setPendingP2p({ kind: "pirateface", transport: "autoHybrid", includePatterns: [], pfLookup })} className="cloak-btn-secondary text-[11px]">Download Hybrid P2P…</button>
                  </div>
                </SubtlePanel>
              )}
            </SubtlePanel>

            <SubtlePanel className="p-3 space-y-2">
              <ItemRow primary={<span className="font-semibold">OpenFace Endangered Rescue (&lt; 3 Seeders)</span>}
                secondary="Lightweight /api/v1/swarm/endangered?slim=1 feed. Only permissive SPDX models can be seeded."
                actions={<button type="button" disabled={op.isBusy("endangered") || !posture.canQueryControlPlane} onClick={() => void runSwarmOp("endangered", async () => { setEndangered(await cloakIpc.getOpenFaceEndangeredSlim({ mirrorUrl: flt.mirrorUrl, limit: 40, viaTor: posture.effectiveTor })); })} className="cloak-btn-secondary text-[11px]">{op.isBusy("endangered") ? "Loading…" : "Load Endangered Feed"}</button>} />
              {endangered?.items.slice(0, 12).map((row) => (
                <ItemRow key={`${row.repoId}:${row.infohashV2}`} className="cloak-subtle p-2 text-[11.5px]"
                  primary={<span dir="auto" className="font-semibold">{row.repoId}</span>}
                  secondary={<span className="tabular-nums text-muted">{seederClarityLabel(row.seederCount)} · {formatBytes(row.totalSizeBytes)} · {row.seedingEligible ? `Seedable (${cleanLicense(row.license)})` : "Download-only"}</span>}
                  actions={<button type="button" onClick={() => { setFlt((p) => ({ ...p, query: row.repoId })); setTab("discover"); if (posture.canBrowseCatalog) runBrowse({ query: row.repoId }); }} className="cloak-btn-secondary text-[11px]">Open in Discover</button>} />
              ))}
            </SubtlePanel>
          </div>
        )}

        {tab === "library" && (
          <div className="space-y-3">
            {activeStatus?.fsProbe?.warning && <p role="status" className="cloak-subtle p-2.5 text-[11.5px] text-warn">{activeStatus.fsProbe.warning}</p>}
            {proposals.length > 0 && (
              <SubtlePanel className="p-3 space-y-2">
                <p className="font-semibold">Agent Download Proposals ({formatInt(proposals.length)})</p>
                {proposals.slice(0, proposalsLimit).map((p) => (
                  <ItemRow key={p.id} className="cloak-subtle p-2 text-[11.5px]"
                    primary={<span dir="auto" className="font-semibold">{p.repoId} <span className="font-normal text-sec">· by {p.proposedBy}</span></span>}
                    secondary={p.rationale}
                    actions={<>
                      <button type="button" onClick={() => { setFlt((f) => ({ ...f, query: p.repoId })); setTab("discover"); if (posture.canBrowseCatalog) runBrowse({ query: p.repoId }); }} className="cloak-btn-primary text-[11px]">Review</button>
                      <button type="button" onClick={() => void runSwarmOp(`prop:${p.id}`, async () => { await cloakIpc.resolveSwarmProposal(p.id, "dismissed"); await refreshStatus(); })} className="cloak-btn-secondary text-[11px]">Dismiss</button>
                    </>} />
                ))}
                {proposals.length > proposalsLimit && <button type="button" onClick={() => setProposalsLimit((n) => n + 12)} className="cloak-btn-secondary text-[11px]">Show more proposals ({formatInt(proposals.length - proposalsLimit)} remaining)</button>}
              </SubtlePanel>
            )}

            {liveTransfers.length > 0 && (
              <div className="space-y-1.5">
                <p className="font-semibold">Transfers ({formatInt(liveTransfers.length)})</p>
                {liveTransfers.slice(0, transfersLimit).map((t) => (
                  <SubtlePanel key={t.id} className="p-2.5 space-y-1 text-[11.5px]">
                    <ItemRow primary={<strong dir="auto">{t.repoId}</strong>}
                      badge={<><span className="text-[11px] text-muted">{TRANSFER_KIND[t.kind] ?? t.kind}</span><StatusPill tone={t.phase === "failed" ? "amber" : t.phase === "completed" ? "green" : "neutral"}>{TRANSFER_PHASE[t.phase] ?? t.phase}</StatusPill></>}
                      actions={canStopPhase(t.phase)
                        ? <button type="button" onClick={() => void runSwarmOp(`stop:${t.id}`, async () => { await cloakIpc.stopModelShare(t.id); await refreshStatus(); })} className="cloak-btn-secondary text-[11px]">Stop</button>
                        : <button type="button" onClick={() => setDismissed((p) => [...p, t.id])} className="cloak-btn-secondary text-[11px]">Dismiss</button>} />
                    {t.kind !== "seed" && t.totalBytes > 0 && (t.phase === "downloading" || t.phase === "verifying") && <ProgressBar percent={clampPct((t.downloadedBytes / t.totalBytes) * 100)} label={t.repoId} tone="ok" />}
                    <p className="tabular-nums text-[11px] text-muted">
                      {t.kind !== "seed" && (
                        <>
                          ↓ {formatBytes(t.downloadedBytes)} / {formatBytes(t.totalBytes)} ({formatSpeedBps(t.downloadSpeedBps)})
                        </>
                      )}
                      {t.kind !== "download-https" && (
                        <>
                          {t.kind !== "seed" ? " · " : ""}
                          ↑ {formatBytes(t.uploadedBytes)} ({formatSpeedBps(t.uploadSpeedBps)}) ·{" "}
                          {plural(t.livePeers, "peer", "peers")}
                        </>
                      )}
                    </p>
                    {t.error && <p className="text-err text-[11px]">{friendlySwarmError(t.error)}</p>}
                  </SubtlePanel>
                ))}
                {liveTransfers.length > transfersLimit && <button type="button" onClick={() => setTransfersLimit((n) => n + 12)} className="cloak-btn-secondary text-[11px]">Show more transfers ({formatInt(liveTransfers.length - transfersLimit)} remaining)</button>}
              </div>
            )}

            <SubtlePanel className="p-3 space-y-2">
              <p className="font-semibold">Verified Local Bundles ({formatInt(installs.length)})</p>
              {installs.length === 0 ? <p className="text-sec text-[11.5px]">No verified Swarm bundles yet. Download from Discover or scan your local AI caches below.</p> : (
                <>
                  {installs.slice(0, installsLimit).map((inst) => {
                    const seedReason = activeStatus?.seedBlocks?.[inst.installId];
                    return (
                      <SubtlePanel key={inst.installId} className="p-2.5 space-y-1.5 text-[11.5px]">
                        <p dir="auto" className="font-semibold">{inst.repoId || inst.installId}</p>
                        <p className="font-mono-cloak text-[11px] text-muted tabular-nums">{inst.installId} · {cleanLicense(inst.licenseSpdx)} · {formatBytes(inst.totalBytes)}</p>
                        <div className="flex flex-wrap gap-1.5">
                          <button type="button" disabled={op.isBusy(`adopt:${inst.installId}`)} onClick={() => void runSwarmOp(`adopt:${inst.installId}`, async () => {
                            const res = await cloakIpc.adoptModelShareForChat({ installId: inst.installId, setActive: true });
                            setAdoptedBanner(`Pinned & activated ${inst.repoId || inst.installId} (${res.format.toUpperCase()}) for Local Chat & :8742 agents.`);
                          })} className="cloak-btn-primary text-[11px] inline-flex items-center gap-1"><Play aria-hidden="true" className="h-3 w-3" />Run in Chat</button>
                          <button type="button" disabled={op.isBusy(`hf:${inst.installId}`)} onClick={() => void runSwarmOp(`hf:${inst.installId}`, async () => {
                            const out = await cloakIpc.exportModelShareHfCache({ installId: inst.installId, preserveExistingRef: false });
                            setNotice(`Exported ${out.repoId} to HF cache: ${out.snapshotPath}`);
                          })} className="cloak-btn-secondary text-[11px]">Export HF Cache</button>
                          <button type="button" disabled={op.isBusy(`ol:${inst.installId}`)} onClick={() => void runSwarmOp(`ol:${inst.installId}`, async () => {
                            const out = await cloakIpc.exportModelShareOllama({ installId: inst.installId, invokeCli: true });
                            setNotice(out.importedIntoOllama ? `Imported '${out.modelName}' into Ollama.` : `Exported Modelfile: ${out.commandHint}`);
                          })} className="cloak-btn-secondary text-[11px]">Export Ollama</button>
                          <button type="button" disabled={!posture.p2pAllowed || Boolean(seedReason)} onClick={() => setPendingSeedId(inst.installId)} className="cloak-btn-secondary text-[11px]">Share</button>
                          <button type="button" aria-label={`Show ${inst.repoId ?? inst.installId} in ${fileManagerLabel(state.platform)}`} onClick={() => void runSwarmOp(`show:${inst.installId}`, () => cloakIpc.showModelShareInstall(inst.installId))} className="cloak-btn-secondary text-[11px]"><FolderOpen aria-hidden="true" className="h-3.5 w-3.5" /></button>
                        </div>
                        {seedReason && <p className="text-[11px] text-sec">{seedReason}</p>}
                      </SubtlePanel>
                    );
                  })}
                  {installs.length > installsLimit && <button type="button" onClick={() => setInstallsLimit((n) => n + 12)} className="cloak-btn-secondary text-[11px]">Show more bundles ({formatInt(installs.length - installsLimit)} remaining)</button>}
                </>
              )}
            </SubtlePanel>

            <SubtlePanel className="p-3 space-y-2">
              <p className="font-semibold">Seeding Policy &amp; Caps</p>
              <div className="grid gap-2 sm:grid-cols-3">
                {SEED_PRESETS.map((p) => (
                  <button key={p.id} type="button" onClick={() => updatePolicy({ ...policy, preset: p.id, uploadCapBps: p.cap, byteBudget: p.budget, ttlHours: p.ttl })} className={`rounded-[8px] border p-2 text-left ${policy.preset === p.id ? "border-strong bg-subtle" : "border-hairline"}`}>
                    <p className="font-semibold text-[11.5px]">{p.title}</p>
                    <p className="text-[11px] text-muted tabular-nums">{p.detail}</p>
                  </button>
                ))}
              </div>
              <div className="flex flex-wrap gap-4 text-[11.5px] text-sec">
                <label className="inline-flex items-center gap-1"><input type="checkbox" checked={policy.pauseOnBattery} onChange={(e) => updatePolicy({ ...policy, pauseOnBattery: e.target.checked })} />Pause on battery</label>
                <label className="inline-flex items-center gap-1"><input type="checkbox" checked={policy.pauseWhenActive} onChange={(e) => updatePolicy({ ...policy, pauseWhenActive: e.target.checked })} />Pause while chatting/coding</label>
              </div>
            </SubtlePanel>

            <SubtlePanel className="p-3 space-y-2">
              <p className="font-semibold">Deduplicate &amp; Cross-Seed Local AI Caches</p>
              <p className="text-[11.5px] text-sec">4 KiB head+tail pre-hashing finds duplicate weights across Ollama, LM Studio, HF Cache, llama.cpp, and ComfyUI. Reclaim uses OS Copy-on-Write clones where supported and never hard-links across writable caches.</p>
              <div className="flex flex-wrap gap-2">
                <button type="button" disabled={op.isBusy("dedupe")} onClick={() => { const seq = dedupeSeq.next(); void runSwarmOp("dedupe", async () => { const r = await cloakIpc.dedupeLocalModelWeights({ applyCow: false }); if (dedupeSeq.isCurrent(seq)) setDedupe(r); }); }} className="cloak-btn-secondary text-[11px]">{op.isBusy("dedupe") ? "Scanning…" : "Scan Duplicate Weights (Dry Run)"}</button>
                {dedupe && dedupe.reclaimableBytes > 0 && <button type="button" onClick={() => setConfirmDedupe(true)} className="cloak-btn-primary text-[11px]">Reclaim {formatBytes(dedupe.reclaimableBytes)} via CoW</button>}
                <button type="button" disabled={op.isBusy("cs")} onClick={() => void runSwarmOp("cs", async () => {
                  const roots = await cloakIpc.listCrossSeedRoots();
                  const dirs = Array.from(new Set([...roots.map((r) => r.path), ...(cs.customDir.trim() ? [cs.customDir.trim()] : [])]));
                  const scan = dirs.length > 0 ? await cloakIpc.scanCrossSeedDirs({ dirs }) : null;
                  setCs((p) => ({ ...p, roots, scan }));
                })} className="cloak-btn-secondary text-[11px]">{op.isBusy("cs") ? "Scanning…" : "Cross-Seed Scan"}</button>
              </div>
              {dedupe && <p className="text-[11px] tabular-nums text-muted">Scanned {plural(dedupe.filesScanned, "file", "files")} · {plural(dedupe.duplicateFiles, "duplicate", "duplicates")} · {formatBytes(dedupe.reclaimableBytes)} reclaimable{dedupe.reclaimedBytes > 0 ? ` · ${formatBytes(dedupe.reclaimedBytes)} reclaimed` : ""}</p>}
              {cs.scan && cs.scan.matches.slice(0, 8).map((m: CrossSeedRepoMatchDto) => (
                <ItemRow key={`${m.infohashV2}:${m.revision}`} className="cloak-subtle p-2 text-[11px]"
                  primary={<strong dir="auto">{m.repoId}</strong>}
                  secondary={`${m.matchedFiles.length}/${m.totalFiles} ${plural(m.totalFiles, "file", "files")} · ${formatBytes(m.matchedBytes)} · ${cleanLicense(m.license)}`}
                  actions={m.alreadyInstalled ? <StatusPill tone="green">Installed</StatusPill> : m.fullMatch && m.seedingEligible ? (
                    <button type="button" onClick={() => void runSwarmOp(`ing:${m.infohashV2}`, async () => { await cloakIpc.ingestCrossSeedMatch({ infohashV2: m.infohashV2, matchedFiles: m.matchedFiles }); await refreshStatus(); setNotice(`Added ${m.repoId} to Verified Local Bundles.`); })} className="cloak-btn-secondary text-[11px]">Add Zero-Copy</button>
                  ) : <span className="text-muted">Download-only / partial</span>} />
              ))}
            </SubtlePanel>
          </div>
        )}

        {tab === "inspect" && (
          <div className="space-y-3">
            <SubtlePanel className="p-3 space-y-2">
              <p className="font-semibold">Offline Cryptographic Verifier</p>
              <p className="text-[11.5px] text-sec">Verify a .torrent file path, magnet: URI, 64-hex file SHA-256, or serverless BEP-44 DHT / Nostr NIP-35 kind:2003 JSON record completely offline.</p>
              <form className="flex gap-1.5" onSubmit={(e) => { e.preventDefault(); runInspect(); }}>
                <input
                  aria-label="Torrent, magnet, SHA-256, or BEP-44/Nostr JSON"
                  maxLength={65536}
                  value={insp.input}
                  onChange={(e) => {
                    inspectSeq.invalidate();
                    setInsp({
                      input: e.target.value,
                      torrent: null,
                      sha: null,
                      nfSha: [],
                      serverless: null,
                      rawServerless: "",
                      lastSha: "",
                    });
                  }}
                  placeholder="Paste .torrent path, magnet:, 64-hex SHA-256, or BEP-44 / Nostr JSON…"
                  className="cloak-input font-mono-cloak min-w-0 flex-1"
                />
                <button type="submit" disabled={!insp.input.trim() || op.isBusy("inspect")} className="cloak-btn-primary shrink-0">Inspect</button>
              </form>
              {insp.serverless && (
                <SubtlePanel className="p-2.5 space-y-1.5 text-[11.5px]">
                  {insp.serverless.kind === "nostrFace" ? (() => {
                    const nf = insp.serverless;
                    return (
                      <>
                        <p className="font-semibold">Verified NostrFace KIND:2003 (BIP-340) · {nf.repoId}</p>
                        <div className="flex flex-wrap gap-1.5">
                          <StatusPill tone={nf.trustedOfficialIndexer ? "green" : "amber"}>
                            {nf.trustedOfficialIndexer ? "Official NostrFace Indexer" : "Valid Community Signer"}
                          </StatusPill>
                          {(nf.pickleWarningFiles.length > 0 || nf.hasPythonCode) && (
                            <StatusPill tone="amber">Caution: pickle / Python</StatusPill>
                          )}
                        </div>
                        <p className="font-mono-cloak text-[11px] text-muted break-all">
                          rev {nf.revision.slice(0, 12)} · {formatBytes(nf.totalSizeBytes)} · v1: {nf.infohashV1} · v2: {nf.infohashV2}
                        </p>
                        <div className="flex flex-wrap gap-2">
                          <button
                            type="button"
                            disabled={!posture.httpsAllowed || op.isBusy(`nf:${nf.repoId}`)}
                            onClick={() => startNfDl(nf, "httpsOnly", insp.rawServerless)}
                            className="cloak-btn-primary text-[11px]"
                          >
                            Download Fast HTTPS
                          </button>
                          <button
                            type="button"
                            disabled={!posture.p2pAllowed || op.isBusy(`nf:${nf.repoId}`)}
                            onClick={() =>
                              setPendingP2p({
                                kind: "nostrface",
                                transport: "autoHybrid",
                                includePatterns: [],
                                nfEvent: nf,
                                rawEventJson: insp.rawServerless,
                              })
                            }
                            className="cloak-btn-secondary text-[11px]"
                          >
                            Download Hybrid P2P…
                          </button>
                        </div>
                      </>
                    );
                  })() : (() => {
                    const ptr = insp.serverless.kind === "nostrNip35" ? insp.serverless.witnessPointer : insp.serverless;
                    const title =
                      insp.serverless.kind === "nostrNip35"
                        ? `Verified Nostr NIP-35 · ${insp.serverless.repoId}`
                        : "Verified BEP-44 Signed DHT Pointer";
                    return (
                      <>
                        <p className="font-semibold">{title}</p>
                        <StatusPill tone={ptr.trustedOfficialWitness ? "green" : "amber"}>
                          {ptr.trustedOfficialWitness ? "Official OpenFace Witness" : "Valid Unpinned Signer"}
                        </StatusPill>
                        <p className="font-mono-cloak text-[11px] text-muted break-all">v1: {ptr.infohashV1} · v2: {ptr.infohashV2}</p>
                      </>
                    );
                  })()}
                </SubtlePanel>
              )}
              {insp.torrent && (
                <SubtlePanel className="p-2.5 text-[11.5px] space-y-1">
                  <p dir="auto" className="font-semibold">{insp.torrent.torrent ? `${insp.torrent.torrent.name} (${plural(insp.torrent.torrent.fileCount, "file", "files")})` : (insp.torrent.magnet?.displayName ?? "Magnet URI")} · Inspect Only</p>
                  <p className="font-mono-cloak text-[11px] text-muted break-all">v1: {(insp.torrent.torrent ?? insp.torrent.magnet)?.infohashV1}</p>
                </SubtlePanel>
              )}
              {insp.sha && (
                <SubtlePanel className="p-2.5 text-[11.5px] space-y-1">
                  {insp.sha.openfaceHits.map((h) => <p key={`${h.repoId}:${h.filePath}`}>OpenFace · <strong dir="auto">{h.repoId}</strong> · {h.filePath} ({plural(h.locallyVerifiedWitnesses, "verified signer", "verified signers")})</p>)}
                  {insp.sha.piratefaceHits.map((h) => <p key={`${h.repoId}:${h.path}`}>Pirate Face · <strong dir="auto">{h.repoId}</strong> · {h.path}</p>)}
                  {insp.nfSha.map((h) => (
                    <p key={`${h.event.eventId}:${h.event.repoId}`}>
                      NostrFace · <strong dir="auto">{h.event.repoId}</strong> · rev{" "}
                      {h.event.revision.slice(0, 10)} (cached BIP-340)
                    </p>
                  ))}
                  {insp.sha.openfaceHits.length === 0
                    && insp.sha.piratefaceHits.length === 0
                    && insp.nfSha.length === 0 && (
                      <p className="text-sec">
                        No matches found in local snapshot or cached NostrFace catalog.
                      </p>
                    )}
                  {posture.canQueryControlPlane && insp.lastSha && (
                    <button type="button" disabled={op.isBusy("shaOnline")} onClick={() => {
                      const seq = inspectSeq.next();
                      const sha = insp.lastSha;
                      void runSwarmOp("shaOnline", async () => {
                        const sh = await cloakIpc.findOpenFaceSha256({ sha256: sha, includePirateface: true, viaTor: posture.effectiveTor });
                        if (inspectSeq.isCurrent(seq)) setInsp((p) => ({ ...p, sha: sh }));
                      });
                    }} className="cloak-btn-secondary text-[11px]">{op.isBusy("shaOnline") ? "Searching Pirate Face…" : "Also Search Pirate Face Online"}</button>
                  )}
                </SubtlePanel>
              )}
            </SubtlePanel>

            <SubtlePanel className="p-3 space-y-2">
              <p className="font-semibold">Pack &amp; Share a Local Model (Hybrid v1+v2)</p>
              <p className="text-[11.5px] text-sec">Deterministically pack a local model directory into an OpenFace-compatible BEP-52 Hybrid v1+v2 bundle with automatic secret-file blocking and permissive SPDX verification.</p>
              <div className="flex gap-1.5">
                <input aria-label="Local model folder path" maxLength={1024} value={pack.folder} onChange={(e) => setPack((p) => ({ ...p, folder: e.target.value }))} placeholder="Folder containing weights + LICENSE…" className="cloak-input font-mono-cloak min-w-0 flex-1" />
                <button type="button" onClick={async () => { const dir = await pickFolderDialog(); if (dir) setPack((p) => ({ ...p, folder: dir, repoId: p.repoId || `local/${dir.split(/[\\/]/).pop() ?? "model"}` })); }} className="cloak-btn-secondary shrink-0">Browse…</button>
              </div>
              <div className="grid gap-1.5 sm:grid-cols-3">
                <input aria-label="Repository org/name" maxLength={160} value={pack.repoId} onChange={(e) => setPack((p) => ({ ...p, repoId: e.target.value }))} placeholder="org/model-name" className="cloak-input" />
                <input aria-label="Commit SHA" maxLength={40} value={pack.revision} onChange={(e) => setPack((p) => ({ ...p, revision: e.target.value }))} placeholder="40-hex SHA (optional)" className="cloak-input font-mono-cloak" />
                <select aria-label="Permissive SPDX license" value={pack.license} onChange={(e) => setPack((p) => ({ ...p, license: e.target.value }))} className="cloak-input">
                  {["Apache-2.0", "MIT", "BSD-3-Clause", "BSD-2-Clause", "CC0-1.0", "ISC"].map((l) => <option key={l} value={l}>{l}</option>)}
                </select>
              </div>
              <button type="button" disabled={op.isBusy("pack") || !pack.folder.trim() || !pack.repoId.trim()} onClick={() => void runSwarmOp("pack", async () => {
                const rev = /^[0-9a-f]{40}$/i.test(pack.revision.trim()) ? pack.revision.trim().toLowerCase() : "0".repeat(40);
                const inst = await cloakIpc.packLocalDirForSharing({ sourceDir: pack.folder.trim(), repoId: pack.repoId.trim(), revisionSha: rev, licenseSpdx: pack.license });
                setNotice(`Packed ${inst.repoId || inst.installId} (${formatBytes(inst.totalBytes)}). Ready in Library & Seeding.`);
                await refreshStatus();
              })} className="cloak-btn-primary text-[11.5px]">{op.isBusy("pack") ? "Packing…" : "Pack Hybrid v1+v2 Bundle"}</button>
            </SubtlePanel>
          </div>
        )}
      </SectionCard>

      {detailItem && (() => {
        const { quants, recId, selectedId: chosenQ, opt, targetBytes, disk } = resolveItemQuant(detailItem);
        const transport = transportByItem[detailItem.selection.id] ?? "httpsOnly";
        const previewables = (detailItem.files ?? []).filter((f) => isPreviewableTextPath(f.path));
        const p2pDisabled = transport !== "httpsOnly" && (!posture.p2pAllowed || detailItem.locallyVerifiedWitnesses === 0);
        return (
          <Modal open title={detailItem.repoId} subtitle={`rev ${detailItem.revision.slice(0, 12)} · ${cleanLicense(detailItem.license)} · ${seederClarityLabel(detailItem.seederCount)}`} onClose={() => { previewSeq.invalidate(); setDetailItem(null); }}>
            <div className="space-y-3 text-[12px] max-h-[75vh] overflow-y-auto pr-1">
              <div className="flex flex-wrap items-center gap-1.5">
                {detailItem.isOfficialOrg && <StatusPill tone="green">Official Org</StatusPill>}
                {detailItem.typosquatOf && <StatusPill tone="amber">Looks like {detailItem.typosquatOf}</StatusPill>}
                <StatusPill tone={detailItem.locallyVerifiedWitnesses > 0 ? "green" : "amber"}>{detailItem.locallyVerifiedWitnesses > 0 ? `Ed25519 Verified (${formatInt(detailItem.locallyVerifiedWitnesses)})` : "Unattested"}</StatusPill>
                {detailItem.hasPythonCode && <StatusPill tone="amber">Contains .py code</StatusPill>}
                <OutsideLink href={`https://huggingface.co/${detailItem.repoType === "dataset" ? "datasets/" : ""}${detailItem.repoId}/tree/${detailItem.revision}`} label="Hugging Face ↗" variant="inline" className="text-[11px] text-sec ml-auto" />
              </div>

              {quants.length > 0 && (
                <div className="space-y-1">
                  <p className="font-semibold text-[11.5px]">Hardware-Fit Quant Matrix</p>
                  {quants.map((q: SwarmQuantOption) => {
                    const fit = hardwareFitVerdict(q.totalBytes, hw.ramBytes);
                    return (
                      <button key={q.id} type="button" disabled={!q.isComplete} title={q.displayName} onClick={() => setSelectedQuantByItem((p) => ({ ...p, [detailItem.selection.id]: q.id }))} className={`w-full flex items-center justify-between gap-2 rounded-[6px] border px-2.5 py-1.5 text-left text-[11.5px] min-w-0 ${chosenQ === q.id ? "border-strong bg-subtle" : "border-hairline"}`}>
                        <span className="font-mono-cloak truncate min-w-0">{q.displayName}{q.id === recId ? " ★ Recommended" : ""}</span>
                        <span className="shrink-0 tabular-nums text-muted">{fit.label} · {formatBytes(q.totalBytes)}</span>
                      </button>
                    );
                  })}
                </div>
              )}

              <div className="flex flex-wrap items-center justify-between gap-2 border-y border-hairline py-2">
                <div className="flex flex-wrap gap-1.5">
                  {([["httpsOnly", "Fast HTTPS (8×)"], ["autoHybrid", "Hybrid P2P + HTTPS"], ["p2pConfined", "Confined P2P"]] as const).map(([m, lbl]) => (
                    <button key={m} type="button" onClick={() => setTransportByItem((p) => ({ ...p, [detailItem.selection.id]: m }))} className={transport === m ? "cloak-btn-primary text-[11px]" : "cloak-btn-secondary text-[11px]"}>{lbl}</button>
                  ))}
                </div>
                <button type="button" disabled={inProgress(detailItem.selection.infohashV1) || disk.status === "insufficient" || opt?.isComplete === false || p2pDisabled || (transport === "httpsOnly" && !posture.httpsAllowed)} onClick={() => {
                  const pats = opt?.includePatterns ?? [];
                  if (transport !== "httpsOnly") { setPendingP2p({ kind: "openface", transport, selection: detailItem.selection, includePatterns: pats }); setDetailItem(null); }
                  else { startOpenFaceDl(detailItem.selection, pats, "httpsOnly"); setDetailItem(null); }
                }} className="cloak-btn-primary text-[11.5px]">Download ({formatBytes(targetBytes)})</button>
              </div>

              <div className="space-y-1.5">
                <div className="flex items-center justify-between"><p className="font-semibold text-[11.5px]">SHA-256 Verified File Preview</p>{preview.data && <StatusPill tone="green">SHA-256 Verified</StatusPill>}</div>
                <div className="flex flex-wrap gap-1">
                  {previewables.slice(0, 16).map((f) => (
                    <button key={f.path} type="button" title={f.path} onClick={() => loadFilePreview(detailItem, f)} className={`max-w-full truncate ${preview.path === f.path ? "cloak-btn-primary text-[11px] font-mono-cloak" : "cloak-btn-secondary text-[11px] font-mono-cloak"}`}>{f.path.toLowerCase().endsWith(".py") ? `⚠ ${f.path}` : f.path}</button>
                  ))}
                </div>
                {preview.loading && <p className="text-sec">Fetching and verifying SHA-256…</p>}
                {preview.error && <p className="text-warn">{preview.error}</p>}
                {preview.data && (
                  <>
                    {preview.data.warning && <p className="text-warn text-[11.5px]">{preview.data.warning}</p>}
                    <pre className="cloak-subtle p-2.5 text-[11px] font-mono-cloak whitespace-pre-wrap break-words max-h-60 overflow-y-auto">{preview.data.content}</pre>
                  </>
                )}
              </div>
            </div>
          </Modal>
        );
      })()}

      <ConfirmModal open={pendingP2p !== null} title="Join BitTorrent Swarm?" confirmLabel="Download via Confined P2P" onClose={() => setPendingP2p(null)} onConfirm={() => {
        if (pendingP2p?.kind === "openface" && pendingP2p.selection) startOpenFaceDl(pendingP2p.selection, pendingP2p.includePatterns, pendingP2p.transport);
        else if (pendingP2p?.kind === "pirateface" && pendingP2p.pfLookup) startPfDl(pendingP2p.pfLookup, pendingP2p.transport);
        else if (pendingP2p?.kind === "nostrface" && pendingP2p.nfEvent) {
          startNfDl(pendingP2p.nfEvent, pendingP2p.transport, pendingP2p.rawEventJson);
        }
        setPendingP2p(null);
      }} body={<p className="text-[12.5px] text-sec">Joining a BitTorrent swarm exposes your IP address to public trackers and peers. Cloak runs the worker inside OS confinement with uploads disabled until every file passes SHA-256 verification. Seeding stays OFF afterward unless you separately enable it.</p>} />

      <ConfirmModal open={pendingSeedId !== null} title="Start Read-Only Seeding?" confirmLabel={`Start Seeding (${formatSpeedBps(policy.uploadCapBps)})`} onClose={() => setPendingSeedId(null)} onConfirm={() => {
        const id = pendingSeedId;
        setPendingSeedId(null);
        if (id) {
          void runSwarmOp(`seed:${id}`, async () => {
            await cloakIpc.startModelShareSeed({
              installId: id,
              uploadCapBps: policy.uploadCapBps,
              allowDht,
              explicitSeedConsent: true,
            });
            await refreshStatus();
            setNotice("Started confined read-only seeding.");
          });
        }
      }} body={<p className="text-[12.5px] text-sec">Public BitTorrent peers can see your IP address. Uploads are capped at {formatSpeedBps(policy.uploadCapBps)} up to {formatBytes(policy.byteBudget)} or {policy.ttlHours} h.</p>} />

      <ConfirmModal open={confirmDedupe} title="Apply Copy-on-Write Deduplication?" confirmLabel="Reclaim Disk Space" onClose={() => setConfirmDedupe(false)} onConfirm={() => {
        setConfirmDedupe(false);
        const seq = dedupeSeq.next();
        void runSwarmOp("dedupeApply", async () => { const r = await cloakIpc.dedupeLocalModelWeights({ applyCow: true }); if (dedupeSeq.isCurrent(seq)) setDedupe(r); });
      }} body={<p className="text-[12.5px] text-sec">Cloak replaces duplicate weights across local AI caches strictly using OS Copy-on-Write clones (independent inodes, zero hard-links across writable caches, never touching Cloak’s verified payload store).</p>} />

      <div className="flex items-center gap-1.5 text-[11px] text-muted"><Sparkles aria-hidden="true" className="h-3.5 w-3.5" /><span>Local MCP tools active for connected coding agents: cloak_swarm_search, cloak_swarm_status, cloak_swarm_inspect_sha256, cloak_swarm_propose_download, cloak_swarm_export_hf_cache, cloak_swarm_dedupe_scan.</span></div>
    </div>
  );
}
