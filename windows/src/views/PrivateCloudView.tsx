import { lazy, Suspense, useCallback, useEffect, useMemo, useState, type ComponentType, type ReactNode } from "react";
import { AlertCircle, ArrowLeftRight, CheckCircle2, Download, FolderOpen, KeyRound, Lock, Plus, QrCode, RefreshCw, ShieldCheck, Slash, Upload, Wallet, XCircle } from "lucide-react";
import {
  PROOF_FRESHNESS_OPTS, SECURITY_PROFILE_META, VAULT_WALLET_KIND_META, dollarsToCents, firstStop,
  formatMicroUsd, formatRelativeTime, secretsBrokerRemoteAccess,
  type AppSettingsPatch, type AppStateSnapshot, type ChainBalanceSummaryDto, type CloudPrivacyTag,
  type EvaluatedPrivacyTaxonomyDto, type FirewallRulePatch, type MemoryDto, type NearAttestationResultDto,
  type PhalaCheckResultDto, type Phase3RuntimeStatusDto, type ProofFreshness, type ProviderCredentialsStatusDto,
  type ProviderDefinitionDto, type SecretsBrokerSnapshotDto, type SecurityProfile, type VaultExportResultDto,
  type VaultImportResultDto, type VaultInspectResultDto, type VaultWalletDto, type VaultWalletKind,
  type VeniceConnectionCheckDto, type VeniceCreditBalanceDto, type VenicePays,
} from "../types/cloak";
import type { Chat } from "../lib/chatHistory";
import { errText, formatBytes, formatInt, lastCheckText, memoryDetail, shortMiddle } from "../lib/format";
import { useAsyncAction, useGuardedAsync, useKeyedAsync, usePolling, useSeqGuard } from "../lib/hooks";
import { cloakIpc, openVaultDialog, plural, saveVaultDialog } from "../lib/ipc";
import { runPhase3DaemonOp } from "../lib/phase3Daemon";
import { deviceNoun, secretAccountLabel } from "../lib/platform";
import { BOUNDLESS_DEFAULT_MODEL, NEAR_CATALOG, NEAR_DEFAULT_MODEL, PHALA_DEFAULT_MODEL } from "../lib/models";
import { CLOUD_PROVIDER_GROUPS, CLOUD_PROVIDER_TABS, CLOUD_PROVIDER_URLS, allowedCloudTabsForProfile, resolveCloudTab, type CloudProviderTab } from "../lib/navigation";
import { CopySnippet, Disclosure, Modal, SegmentedControl, StatusPill } from "../components/Controls";
import { OutsideLink } from "../components/Feedback";
import { AlertBanner, ConfirmActionBar, CopyButton, CopyablePathRow, DaemonToggleBtn, FormRow, InlineSaveField, ItemRow, KvList, MetricStrip, PaginatedList, ProgressBar, ProviderApiKeyForm, RefreshButton, SectionCard, StatusNote, SubtlePanel, ToggleRow } from "../components/primitives";
import { OperatingWalletCard } from "../components/WalletPrimitives";
import { CloudSpendActivitySection } from "../components/CloudSpendActivitySection";
import { InlineTorBanner } from "../components/NetworkTrafficSigil";
import { MalibuCloudPanel } from "../components/MalibuCloudPanel";
import { OrbioSection } from "../components/OrbioSection";
import { PRIVACY_TAG_FALLBACK, PrivacyFactMatrix, ProviderPrivacyModes } from "../components/PrivacyFactMatrix";
import { CloudProviderLogo } from "../components/ProviderLogos";
import { SurplusProviderSection } from "../components/SurplusProviderSection";
import { OpenGradientSection } from "../components/OpenGradientSection";
import { BlackthornCloudPanel } from "../components/BlackthornCloudPanel";
import { GrayPanel } from "../components/GrayPanel";
import { VeniceAccountCreditSection } from "../components/VeniceAccountCreditSection";
import { WalletTermsGateCard, WalletTermsModal } from "../components/TermsGate";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const lazyPick = <T extends ComponentType<any>>(load: () => Promise<T>) => lazy(() => load().then((d) => ({ default: d })));
const loadFunds = () => import("../components/FundsModals");
const BridgeModal = lazyPick(() => import("../components/BridgeModal").then((m) => m.BridgeModal));
const NearTracesModal = lazyPick(() => import("../components/NearTracesModal").then((m) => m.NearTracesModal));
const ArcTransfersModal = lazyPick(() => loadFunds().then((m) => m.ArcTransfersModal));
const PrivateKeyRevealModal = lazyPick(() => loadFunds().then((m) => m.PrivateKeyRevealModal));
const VeniceTopUpModal = lazyPick(() => loadFunds().then((m) => m.VeniceTopUpModal));
const WalletQrModal = lazyPick(() => loadFunds().then((m) => m.WalletQrModal));
const ZkApiFundsSection = lazyPick(() => loadFunds().then((m) => m.ZkApiFundsSection));

type CompatTab = "pearl" | "prime_inference" | "openrouter" | "engy" | "deepinfra" | "akashml" | "malibu" | "chutes";
const COMPAT_SUMMARIES: Record<CompatTab, string> = {
  pearl: "Prepaid USD cloud inference with Global or Enterprise EU residency, live GET /models discovery, zero silent fallback, and local JSON Schema & tool-call gates.",
  prime_inference: "Prime Hosted and third-party Gateway models are kept strictly separate. Spending limits are enforced on this device.",
  openrouter: "Zero-data-retention providers only when enabled — no fallback to logging hosts. Plugins and app headers stay off by default, with honest safety-retention disclosure.",
  engy: "Zero-data-retention, region, and optional execution receipt settings are independent. Requests stop if no eligible host is available; execution receipts are not verified locally.",
  deepinfra: "Connects directly to DeepInfra with no intermediary gateway. Zero-data-retention mode excludes third-party models.",
  akashml: "Connects directly to AkashML. Inputs are transient with up to a 30-day error-log exception, and hardware is not verified.",
  malibu:
    "Connects to Malibu's Apple Silicon inference pool with your API key (1M free tokens/day on GLM 5.3 Flash Uncensored). "
    + "Serving hosts see plaintext and compute integrity proofs are unavailable. Hosting a Malibu node remains macOS Apple Silicon only.",
  chutes: "Standard HTTPS is kept strictly separate from attested end-to-end encryption — Cloak never silently falls back to standard HTTPS.",
};
const isCompatTab = (tab: CloudProviderTab): tab is CompatTab => tab in COMPAT_SUMMARIES;
const WALLET_KINDS: VaultWalletKind[] = ["venice", "surplus", "opengradient", "arkhai", "tempo", "arc"];
const TUNNEL_LABELS: Record<string, string> = { running: "SSH running", connecting: "Connecting…", retrying: "Reconnecting…", error: "Tunnel error" };
const mutedNote = (text: string, title?: string) => <span className="text-[11.5px] text-muted shrink-0" title={title}>{text}</span>;
const pill = (tone: "green" | "amber" | "red", text: string, opts?: { icon?: ReactNode; title?: string }) => <StatusPill tone={tone} icon={opts?.icon} title={opts?.title}>{text}</StatusPill>;
const keyStatus = (has: boolean | undefined) => has ? pill("green", "Key saved", { icon: <KeyRound aria-hidden="true" className="h-3 w-3" /> }) : mutedNote("No key saved");
const stopCopy = (stop: { title: string; remedy: string } | null, fallback: string) => (stop ? <><span className="font-medium text-ink">{stop.title}</span> {stop.remedy}</> : fallback);
const InlineSaveRow = ({ value, onChange, placeholder, buttonLabel, onSubmit }: { value: string; onChange: (v: string) => void; placeholder: string; buttonLabel: string; onSubmit: () => void }) =>
  <InlineSaveField buttonLabel={buttonLabel} onSubmit={onSubmit}><input value={value} onChange={(e) => onChange(e.target.value)} placeholder={placeholder} className="cloak-input min-w-0 flex-1" /></InlineSaveField>;

const ProviderCard = ({ logoId, title, rail, summary, status, advancedOpen, onToggleAdvanced, advancedContent, children }: { logoId?: Exclude<CloudProviderTab, "wallets">; title: string; rail: ReactNode; summary: string; status: ReactNode; advancedOpen: boolean; onToggleAdvanced: () => void; advancedContent: ReactNode; children?: ReactNode }) => (
  <section className="cloak-card p-5 space-y-3.5">
    <div className="flex flex-wrap items-start justify-between gap-2"><div className="flex min-w-0 flex-1 items-start gap-2.5">{logoId && <span className="mt-0.5 inline-flex h-8 w-8 shrink-0 items-center justify-center rounded-[8px] border border-hairline bg-subtle text-ink"><CloudProviderLogo id={logoId} /></span>}<div className="min-w-0 flex-1"><h2 className="text-[15px] font-semibold tracking-tight break-words">{title}</h2><div className="text-[12px] text-muted break-words">{rail}</div></div></div>{status}</div>
    <p className="text-[12.5px] leading-relaxed text-sec">{summary}</p>{children}
    <Disclosure title="Advanced" open={advancedOpen} onToggle={onToggleAdvanced}>{advancedContent}</Disclosure>
  </section>
);

function VaultModals({ modal, platform, initialKind, initialLabel, onClose, onCreated, onImported, onAnnounce }: {
  modal: "createWallet" | "exportVault" | "importVault"; platform: AppStateSnapshot["platform"]; initialKind: VaultWalletKind; initialLabel: string;
  onClose: () => void; onCreated: () => Promise<void>; onImported: (wallets: VaultWalletDto[]) => Promise<void>; onAnnounce: (msg: string) => void;
}) {
  const isExport = modal === "exportVault", prefix = isExport ? "export-vault" : "import-vault";
  const [nw, setNw] = useState({ kind: initialKind, label: initialLabel });
  const [vault, setVault] = useState<{ path: string; pass: string; confirm: string; inspect: VaultInspectResultDto | null; expRes: VaultExportResultDto | null; impRes: VaultImportResultDto | null }>({ path: isExport ? "regents-cloak-backup.cloakvault" : "", pass: "", confirm: "", inspect: null, expRes: null, impRes: null });
  const act = useAsyncAction(async (mode: "create" | "export" | "inspect" | "import") => {
    if (mode === "create") {
      if (!nw.label.trim()) throw new Error("Enter a label for this wallet.");
      const c = await cloakIpc.createLocalWallet(nw.kind, nw.label.trim());
      await onCreated();
      onClose();
      onAnnounce(`Created ${c.label} (${VAULT_WALLET_KIND_META[c.kind].label})`);
      return;
    }
    const path = vault.path.trim();
    if (!path) throw new Error(mode === "export" ? "Choose where to save the backup." : "Choose a backup file.");
    if (mode === "export") {
      if (vault.pass.length < 12) throw new Error("Passphrase must be at least 12 characters.");
      if (vault.pass !== vault.confirm) throw new Error("Passphrases do not match.");
      const expRes = await cloakIpc.exportCloakvault(vault.pass, path);
      setVault((x) => ({ ...x, pass: "", confirm: "", expRes }));
      onAnnounce(expRes.summary);
    } else if (!vault.pass) {
      throw new Error("Enter the backup passphrase.");
    } else if (mode === "inspect") {
      setVault((x) => ({ ...x, impRes: null }));
      const inspect = await cloakIpc.inspectCloakvault(path, vault.pass);
      setVault((x) => ({ ...x, inspect }));
    } else {
      const impRes = await cloakIpc.importCloakvault(path, vault.pass);
      setVault((x) => ({ ...x, pass: "", impRes }));
      await onImported(impRes.wallets);
      onAnnounce(`Imported ${plural(impRes.importedCount, "wallet", "wallets")} (${plural(impRes.skippedDuplicates, "duplicate", "duplicates")} skipped)`);
    }
  });
  if (modal === "createWallet") return (
    <Modal open title="New Wallet" subtitle={`Creates a new wallet, encrypted to ${secretAccountLabel(platform)} right away.`} onClose={onClose}>
      <form className="space-y-4" onSubmit={(e) => { e.preventDefault(); if (!act.busy) void act.run("create"); }}>
        <FormRow label="Network" htmlFor="wallet-kind-select"><select id="wallet-kind-select" value={nw.kind} onChange={(e) => setNw((w) => ({ ...w, kind: e.target.value as VaultWalletKind }))} className="cloak-input w-full">{WALLET_KINDS.map((k) => <option key={k} value={k}>{VAULT_WALLET_KIND_META[k].label} · {VAULT_WALLET_KIND_META[k].asset}</option>)}</select></FormRow>
        <FormRow label="Wallet label" htmlFor="wallet-label-input" error={act.error}><input id="wallet-label-input" type="text" data-autofocus value={nw.label} onChange={(e) => setNw((w) => ({ ...w, label: e.target.value }))} placeholder="e.g. Workstation Base Wallet" className="cloak-input w-full" /></FormRow>
        <ConfirmActionBar confirmLabel="Create Wallet" busyLabel="Creating…" busy={act.busy} submitType="submit" onCancel={onClose} />
      </form>
    </Modal>
  );
  const setPath = (path: string) => setVault((x) => ({ ...x, path, inspect: null, impRes: null }));
  const doneTitle = vault.expRes ? vault.expRes.summary : vault.impRes ? `Imported ${plural(vault.impRes.importedCount, "wallet", "wallets")} into Cloak.` : null;
  const passRow = (id: string, label: string, val: string, onChange: (v: string) => void, error?: string | null) => (
    <FormRow label={label} htmlFor={id} error={error}><input id={id} type="password" autoComplete={isExport ? "new-password" : "current-password"} value={val} onChange={(e) => onChange(e.target.value)} className="cloak-input w-full" /></FormRow>
  );
  return (
    <Modal open title={isExport ? "Export Backup" : "Import Backup"} subtitle={isExport ? "Opens in Regents Cloak on Mac, Windows, or Linux. Cloak cannot recover a forgotten passphrase." : "Checked on this PC before any wallet is added."} onClose={onClose}>
      {doneTitle ? (
        <div className="space-y-4">
          <AlertBanner tone="ok" title={doneTitle}>{vault.expRes ? <><p className="font-mono-cloak text-[11.5px] break-all">Path: {vault.expRes.path}</p><p className="font-mono-cloak text-[11.5px] text-sec">Fingerprint: {vault.expRes.sha256Prefix} · {plural(vault.expRes.entryCount, "wallet", "wallets")}</p></> : vault.impRes && vault.impRes.skippedDuplicates > 0 && <p className="text-sec">Skipped {plural(vault.impRes.skippedDuplicates, "duplicate wallet", "duplicate wallets")} already present on this PC.</p>}</AlertBanner>
          <div className="flex justify-end"><button type="button" onClick={onClose} className="cloak-btn-primary">Done</button></div>
        </div>
      ) : (
        <div className="space-y-4">
          <form className={isExport ? "space-y-4" : "space-y-3.5"} onSubmit={(e) => { e.preventDefault(); if (!act.busy) void act.run(isExport ? "export" : "inspect"); }}>
            <FormRow label={isExport ? "Destination file" : "Backup file"} htmlFor={`${prefix}-path`}>
              <div className="flex gap-2">
                <input
                  id={`${prefix}-path`} type="text" value={vault.path}
                  placeholder={isExport ? undefined : (platform === "linux" ? "/home/you/Downloads/regents-cloak-backup.cloakvault" : "C:\\Users\\you\\Downloads\\regents-cloak-backup.cloakvault")}
                  onChange={(e) => setPath(e.target.value)} className="cloak-input font-mono-cloak min-w-0 flex-1"
                />
                <button type="button" onClick={async () => { const c = await (isExport ? saveVaultDialog() : openVaultDialog()); if (c) setPath(c); }} className="cloak-btn-secondary shrink-0 inline-flex items-center gap-1">
                  <FolderOpen aria-hidden="true" className="h-3.5 w-3.5" />Browse…
                </button>
              </div>
            </FormRow>
            {passRow(`${prefix}-pass`, isExport ? "Backup passphrase (minimum 12 characters)" : "Backup passphrase", vault.pass, (pass) => setVault((x) => ({ ...x, pass, inspect: null })), isExport ? undefined : act.error)}
            {isExport && passRow("export-vault-pass-confirm", "Confirm passphrase", vault.confirm, (confirm) => setVault((x) => ({ ...x, confirm })), act.error)}
            {(isExport || !vault.inspect) && <ConfirmActionBar confirmLabel={isExport ? "Export Backup" : "Inspect Backup"} busyLabel={isExport ? "Encrypting…" : "Decrypting…"} busy={act.busy} submitType="submit" onCancel={onClose} />}
          </form>
          {!isExport && vault.inspect && (
            <div className="rounded-[8px] border border-strong bg-subtle p-3.5 space-y-3">
              <div className="flex items-center justify-between text-[12px]"><span className="font-semibold">Backup checked · {plural(vault.inspect.entries.length, "wallet", "wallets")}</span><span className="text-muted">Exported {formatRelativeTime(vault.inspect.exportedAt)}</span></div>
              <ul className="space-y-1.5">{vault.inspect.entries.map((e) => <li key={`${e.kind}-${e.address}`} className="rounded-[6px] border border-hairline bg-card px-2.5 py-2 text-[12px]"><div className="flex items-center justify-between gap-2"><span className="min-w-0 font-semibold [overflow-wrap:anywhere]">{e.label}</span>{mutedNote(VAULT_WALLET_KIND_META[e.kind].label)}</div><p className="font-mono-cloak text-[11px] truncate text-sec" title={e.address}>{shortMiddle(e.address, 10, 8)}</p></li>)}</ul>
              <ConfirmActionBar confirmLabel="Import into Cloak" busyLabel="Importing…" busy={act.busy} onCancel={onClose} onConfirm={() => void act.run("import")} />
            </div>
          )}
        </div>
      )}
    </Modal>
  );
}

export function PrivateCloudView({
  state, chats, phase3Status, requestedTab, onStateUpdated, onPhase3StatusUpdated, onCredentialsUpdated,
  onUpdateRule, onSetVeniceAllTiers, onSetProofFreshness, onSelectProfile, onOpenGeneral, onOpenSecretsBroker, onOpenPearlWorkspace, onOpenChat, onAnnounce,
}: {
  state: AppStateSnapshot; chats: Chat[]; phase3Status: Phase3RuntimeStatusDto | null; requestedTab?: { tab: CloudProviderTab; seq: number } | null;
  onStateUpdated: (next: AppStateSnapshot) => void; onPhase3StatusUpdated: (next: Phase3RuntimeStatusDto) => void; onCredentialsUpdated: (next: ProviderCredentialsStatusDto) => void;
  onUpdateRule: (patch: FirewallRulePatch) => Promise<void>; onSetVeniceAllTiers: (on: boolean) => Promise<void>; onSetProofFreshness: (freshness: ProofFreshness) => Promise<void>; onSelectProfile: (profile: SecurityProfile) => Promise<void>;
  onOpenGeneral: () => void; onOpenSecretsBroker?: () => void; onOpenPearlWorkspace?: () => void; onOpenChat: (chatId: string) => void; onAnnounce: (msg: string) => void;
}) {
  const [selectedTab, setSelectedTab] = useState<CloudProviderTab>(requestedTab?.tab ?? "wallets");
  useEffect(() => { if (requestedTab) setSelectedTab(requestedTab.tab); }, [requestedTab]);
  const [inspectOpen, setInspectOpen] = useState(false), [openAdv, setOpenAdv] = useState<Record<string, boolean>>({});
  const [creds, setCreds] = useState<ProviderCredentialsStatusDto | null>(null), [wallets, setWallets] = useState<VaultWalletDto[]>([]);
  const [balances, setBalances] = useState<ChainBalanceSummaryDto | null>(null), [balError, setBalError] = useState<string | null>(null), [veniceCredit, setVeniceCredit] = useState<VeniceCreditBalanceDto | null>(null);
  const [providerDefs, setProviderDefs] = useState<ProviderDefinitionDto[]>([]), [taxonomy, setTaxonomy] = useState<EvaluatedPrivacyTaxonomyDto | null>(null), [selectedTags, setSelectedTags] = useState<CloudPrivacyTag[]>([]), [compatNote, setCompatNote] = useState<string | null>(null);
  const [primeTeamDraft, setPrimeTeamDraft] = useState(state.primeTeamId ?? ""), [orHostsDraft, setOrHostsDraft] = useState((state.openrouterAllowedHosts ?? []).join(", ")), [engyRegionsDraft, setEngyRegionsDraft] = useState((state.engyAllowedRegions ?? []).join(", "));
  const [modal, setModal] = useState<null | "bridge" | "arc" | "traces" | "terms" | "veniceTopUp" | "createWallet" | "exportVault" | "importVault">(null);
  const [createSeed, setCreateSeed] = useState<{ kind: VaultWalletKind; label: string }>({ kind: "venice", label: "" }), [veniceTopUpSeen, setVeniceTopUpSeen] = useState(false);
  const [qrTarget, setQrTarget] = useState<{ title: string; address: string; assetHint: string } | null>(null), [revealKeyWallet, setRevealKeyWallet] = useState<VaultWalletDto | null>(null);
  const [boundlessNote, setBoundlessNote] = useState<{ text: string; error: boolean } | null>(null), [phase3Error, setPhase3Error] = useState<string | null>(null), [memory, setMemory] = useState<MemoryDto | null>(null);
  const [nearModel, setNearModel] = useState(NEAR_DEFAULT_MODEL), [nearProof, setNearProof] = useState<NearAttestationResultDto | null>(null), [veniceCheck, setVeniceCheck] = useState<VeniceConnectionCheckDto | null>(null), [phalaCheck, setPhalaCheck] = useState<PhalaCheckResultDto | null>(null);
  const [routeModels, setRouteModels] = useState<Record<"near" | "phala", { ids: string[]; loading: boolean; error: string | null }>>({ near: { ids: [], loading: false, error: null }, phala: { ids: [], loading: false, error: null } });
  const [orPkceUrl, setOrPkceUrl] = useState<string | null>(null), [brokerSnap, setBrokerSnap] = useState<SecretsBrokerSnapshotDto | null>(null);
  const [compatTest, setCompatTest] = useState<{ ok: boolean; text: string } | null>(null), [compatSaving, setCompatSaving] = useState(false);
  const balSeq = useSeqGuard(), cloudSeq = useSeqGuard(), daemonAct = useKeyedAsync();
  const fw = state.firewallSnapshot, profile = state.securityProfile, termsAccepted = state.walletTermsAccepted, offlineSession = Boolean(state.offlineSessionEnforced);
  const brokerRemote = secretsBrokerRemoteAccess(state), allowedTabs = allowedCloudTabsForProfile(profile), activeTab = resolveCloudTab(selectedTab, profile);
  const tunnel = brokerSnap?.tunnelState, tunnelActive = tunnel?.state === "running" || tunnel?.state === "connecting" || tunnel?.state === "retrying";

  const brokerAct = useGuardedAsync(async (isCurrent, action: "status" | "start_tunnel" | "stop_tunnel") => {
    const next = await cloakIpc.secretsBrokerAction(action, action === "start_tunnel" ? { host: brokerSnap?.remoteHost } : {});
    if (isCurrent()) setBrokerSnap(next);
  });
  const fetchBalancesAndVenice = useCallback(async (hasVeniceKey: boolean): Promise<VeniceCreditBalanceDto | null> => {
    const canBal = profile !== "localOnly" && termsAccepted, canVenice = profile === "privateCloud" && (termsAccepted || hasVeniceKey);
    if (!canBal) setBalError(null);
    if (!canBal && !canVenice) return null;
    const seq = balSeq.next();
    const [next, vc] = await Promise.all([canBal ? cloakIpc.getWalletBalances().then((b) => { setBalError(null); return b; }, (e) => { setBalError(errText(e)); return null; }) : Promise.resolve(null), canVenice ? cloakIpc.getVeniceCreditBalance().catch(() => null) : Promise.resolve(null)]);
    if (!balSeq.isCurrent(seq)) return null;
    if (next) setBalances(next); if (vc) setVeniceCredit(vc); return vc;
  }, [balSeq, profile, termsAccepted]);
  const refreshBalAct = useAsyncAction(() => fetchBalancesAndVenice(Boolean(creds?.hasVeniceKey)));
  const refreshBalances = useCallback(async () => (await refreshBalAct.run()) ?? null, [refreshBalAct.run]);
  const refreshCloudState = useCallback(async () => {
    const seq = cloudSeq.next();
    const [status, list, p3] = await Promise.all([cloakIpc.getProviderCredentialsStatus(), cloakIpc.listVaultWallets(), cloakIpc.getPhase3RuntimeStatus().catch(() => null)]);
    if (!cloudSeq.isCurrent(seq)) return;
    setCreds(status); onCredentialsUpdated(status); setWallets(list); if (p3) onPhase3StatusUpdated(p3);
    await fetchBalancesAndVenice(status.hasVeniceKey);
  }, [cloudSeq, fetchBalancesAndVenice, onCredentialsUpdated, onPhase3StatusUpdated]);

  const compatTestAct = useGuardedAsync(async (isCurrent, route: CompatTab) => {
    const started = performance.now(); setCompatTest(null);
    try {
      const raw = await cloakIpc.listProviderModels(route), ms = Math.max(1, Math.trunc(performance.now() - started)), list = (raw as { data?: unknown } | null)?.data;
      const models = Array.isArray(list) ? list : [], firstId = typeof (models[0] as { id?: unknown } | undefined)?.id === "string" ? (models[0] as { id: string }).id : null;
      const e2eeBlocked = route === "chutes" && Boolean(state.chutesE2eeEnabled), ok = !e2eeBlocked && models.length > 0;
      const text = e2eeBlocked ? `End-to-end encryption required (chat blocked until supported) · catalog only (${ms} ms · ${plural(models.length, "model", "models")})`
        : models.length === 0 ? `Catalog reachable · ${ms} ms · 0 models returned` : `Catalog reachable · ${ms} ms · ${plural(models.length, "model", "models")}${firstId ? ` · e.g. ${firstId}` : ""}`;
      if (isCurrent()) { setCompatTest({ ok, text }); onAnnounce(text); }
    } catch (err) { if (isCurrent()) setCompatTest({ ok: false, text: errText(err) }); }
  });
  useEffect(() => { void refreshCloudState(); }, [refreshCloudState, profile, termsAccepted, state.credentialsLocked]);
  useEffect(() => { void cloakIpc.listProviderDefinitions().then((list) => { if (Array.isArray(list)) setProviderDefs(list); }).catch(() => {}); }, []);
  useEffect(() => { void cloakIpc.getProviderPrivacyTaxonomy().then((t) => { if (t?.providers) setTaxonomy(t); }).catch(() => {}); }, [phase3Status?.torState, fw.tokenTor, fw.nearTor, state.orbioTor, state.primeTor, state.surplusRequireZdr, state.veniceAllTiers, state.openrouterRequireZdr, state.engyRequireZdr, state.primeShowGatewayModels, state.chutesE2eeEnabled]);
  useEffect(() => { if (activeTab === "wallets" && profile === "privateCloud") void brokerAct.run("status"); }, [activeTab, profile, brokerAct.run]);
  usePolling(activeTab === "wallets" && profile === "privateCloud" && tunnelActive && !brokerAct.busy && !brokerAct.error, 10_000, () => brokerAct.run("status"));
  useEffect(() => { setCompatNote(null); setOrPkceUrl(null); compatTestAct.invalidate(); setCompatTest(null); }, [activeTab, compatTestAct.invalidate]);

  const readMem = useCallback(() => { void cloakIpc.readMemory().then(setMemory, (e) => setPhase3Error(String(e))); }, []);
  useEffect(() => { if (activeTab === "zkapi") readMem(); }, [activeTab, readMem]);
  usePolling(activeTab === "zkapi", 3000, readMem);

  const loadRouteModels = useCallback((route: "phala" | "near") => {
    setRouteModels((p) => ({ ...p, [route]: { ...p[route], loading: true, error: null } }));
    void cloakIpc.listProviderModels(route).then((raw) => {
      const d = (raw as { data?: unknown } | null)?.data;
      setRouteModels((p) => ({ ...p, [route]: { ids: Array.isArray(d) ? (d as Array<{ id?: unknown } | null>).flatMap((m) => (typeof m?.id === "string" ? [m.id] : [])) : [], loading: false, error: null } }));
    }, (err) => setRouteModels((p) => ({ ...p, [route]: { ...p[route], loading: false, error: errText(err) } })));
  }, []);
  const activeRouteTorBlocked = activeTab === "near" ? fw.nearTor && phase3Status?.torState !== "running" : activeTab === "phala" ? fw.tokenTor && phase3Status?.torState !== "running" : false;
  useEffect(() => { if ((activeTab === "phala" || activeTab === "near") && profile === "privateCloud" && !offlineSession && !activeRouteTorBlocked) loadRouteModels(activeTab); }, [activeTab, profile, offlineSession, activeRouteTorBlocked, loadRouteModels]);
  const phalaCheckAct = useAsyncAction(async () => { const r = await cloakIpc.verifyPhala(); setPhalaCheck(r); onAnnounce(r.summary); });
  const nearVerifyAct = useAsyncAction(async () => { const p = await cloakIpc.verifyNearTee(nearModel); setNearProof(p); onAnnounce(p.summary); });
  const veniceTestAct = useAsyncAction(async () => { const r = await cloakIpc.testVeniceConnection(); setVeniceCheck(r); onAnnounce(r.summary); });
  const boundlessAct = useAsyncAction(async (w: string, fn: () => Promise<string>) => { setBoundlessNote({ text: w, error: false }); const t = await fn(); setBoundlessNote({ text: t, error: false }); onAnnounce(t); await refreshBalances(); }, (text) => setBoundlessNote({ text, error: true }));
  const toggleAdv = (id: string) => setOpenAdv((p) => ({ ...p, [id]: !p[id] }));
  const toggleDaemon = (kind: "tor" | "vm") => void daemonAct.run(kind, async () => {
    const running = (kind === "tor" ? phase3Status?.torState : phase3Status?.vmState) === "running"; setPhase3Error(null);
    const res = await runPhase3DaemonOp(kind, running ? "stop" : "start");
    if (res.status) onPhase3StatusUpdated(res.status);
    if (!res.failed) onAnnounce(res.message); else if (!(kind === "tor" ? res.status?.torStop : res.status?.vmStop)) setPhase3Error(res.message);
  });
  const saveProviderKey = async (provider: "near" | "venice" | "phala" | CompatTab, val: string | null) => {
    const compat = isCompatTab(provider);
    if (compat) { setCompatNote(null); compatTestAct.invalidate(); setCompatTest(null); setCompatSaving(true); }
    try {
      const next = provider === "near" ? await cloakIpc.setNearApiKey(val) : provider === "venice" ? await cloakIpc.setVeniceApiKey(val) : await cloakIpc.setProviderApiKey(provider, val);
      setCreds(next); onCredentialsUpdated(next);
      if (val === null && provider === "near") setNearProof(null); else if (val === null && provider === "venice") setVeniceCheck(null);
      onAnnounce(`${val ? "Saved" : "Cleared"} ${provider === "near" ? "NEAR AI" : provider === "venice" ? "Venice API" : provider === "phala" ? "Phala" : "Provider"} key`);
    } finally { if (compat) setCompatSaving(false); }
  };
  const patchSettings = (patch: AppSettingsPatch, msg?: string, onOk?: () => void) => void cloakIpc.updateSettings(patch).then((next) => { onStateUpdated(next); if (msg) onAnnounce(msg); onOk?.(); }, (err) => onAnnounce(errText(err)));
  const boolRow = (key: keyof AppSettingsPatch, title: string, description: ReactNode, checked: boolean, opts?: { bordered?: boolean; disabled?: boolean }) =>
    <ToggleRow title={title} description={description} checked={checked} bordered={opts?.bordered} disabled={opts?.disabled} onChange={(v) => patchSettings({ [key]: v })} />;

  const someBalUnavailable = Boolean(balances && (balances.hasUnavailableChains || balances.chains.some((c) => c.unavailable))), allBalUnavailable = Boolean(balances && balances.chains.length > 0 && balances.chains.every((c) => c.unavailable));
  const totalHeadline = balances ? (allBalUnavailable ? "Total: Unknown" : `${balances.isEthOnly ? `Total: ${balances.totalEthText ?? "Unknown"}` : `Total: ${balances.totalFormattedUsd}`}${someBalUnavailable ? " (partial)" : ""}`) : (balError ? "Total: Unknown" : "Loading balances…");
  const secondaryEth = balances && !balances.isEthOnly && balances.totalEthText ? balances.totalEthText : null;
  const isLinux = state.platform === "linux", zkapiUnsupported = isLinux || phase3Status?.zkapiSupported === false, torRunning = phase3Status?.torState === "running", torBusy = daemonAct.isBusy("tor") || phase3Status?.torState === "bootstrapping";
  const sb = state.secretBacking ?? creds?.secretBacking ?? null, cloudStop = phase3Status ? firstStop(phase3Status) : null, torStop = phase3Status?.torStop ?? null, vmStop = phase3Status?.vmStop ?? null, preflight = phase3Status?.hypervPreflight ?? null;
  const torWords = torStop ? `${torStop.title} ${torStop.remedy}` : (phase3Status?.torSummary ?? "Checking Tor status…"), vmWords = vmStop ? `${vmStop.title} ${vmStop.remedy}` : (phase3Status?.vmSummary ?? "Checking this PC…");
  const compatStatus = (id: CompatTab) => creds?.configuredProviders?.includes(id) ? pill("green", "Key saved") : mutedNote("Not set");
  const hasSurplusWallet = wallets.some((w) => w.kind === "surplus"), tabLabel = (id: CloudProviderTab) => CLOUD_PROVIDER_TABS.find((t) => t.id === id)?.label ?? id;
  const providerRowsByTab: Record<Exclude<CloudProviderTab, "wallets">, { rail: string; status: ReactNode }> = {
    zkapi: { rail: "Pays in ETH with unlinkable proofs over Tor", status: zkapiUnsupported ? mutedNote("Unavailable") : phase3Status?.zkapiReady ? pill("green", "Ready") : mutedNote(phase3Status?.vmState === "running" ? "VM running" : "Stopped") },
    boundless: { rail: "Pays per prompt in USDC.e on Tempo", status: creds?.senderSidecarAvailable ? pill("green", "Ready") : mutedNote("Unavailable") },
    surplus: { rail: creds?.hasSurplusKey && !hasSurplusWallet ? "Your Surplus API key" : "Discounted zero-retention · Base USDC or API key", status: hasSurplusWallet ? pill("green", "Wallet ready") : creds?.hasSurplusKey ? pill("green", "Key saved") : mutedNote("Not configured") },
    venice: { rail: state.venicePays === "key" ? "Venice account — DIEM / USD credits" : "Pays in USDC on Base", status: state.venicePays === "key" ? (creds?.hasVeniceKey ? pill("green", "Key saved") : pill("amber", "Key missing")) : veniceCredit?.walletCreditUsd ? pill("green", `${dollarsToCents(veniceCredit.walletCreditUsd)} credit`) : mutedNote("Base USDC") },
    near: { rail: "Verified private enclave · API key", status: creds?.hasNearKey ? pill("green", "Key saved") : mutedNote("Not set") },
    phala: { rail: "Verified gateway · API key", status: creds?.configuredProviders?.includes("phala") ? pill("green", "Key saved") : mutedNote("Not set") },
    blackthorn: {
      rail: "Direct CVM (TDX + Blackwell B300) · Local bridge",
      status: creds?.configuredProviders?.includes("blackthorn") ? pill("green", "Key saved") : mutedNote("Not set"),
    },
    chutes: { rail: state.chutesE2eeEnabled ? "End-to-end encryption required (currently blocked)" : "Standard HTTPS · API key", status: state.chutesE2eeEnabled ? pill("amber", "Blocked", { title: "Blocked (HTTP 501) until encrypted sessions are supported." }) : compatStatus("chutes") },
    orbio: { rail: "Attested private AI · 737-model gateway · tools", status: mutedNote("OAuth Suite") },
    opengradient: { rail: "Oblivious relay & Base $OPG", status: creds?.configuredProviders?.includes("opengradient_private") || wallets.some((w) => w.kind === "opengradient") ? pill("green", "Configured") : mutedNote("Not set") },
    pearl: { rail: "Prepaid USD · Dynamic /models · Global/EU", status: compatStatus("pearl") },
    prime_inference: { rail: "Prime Hosted & Gateway · API key", status: compatStatus("prime_inference") },
    openrouter: { rail: state.openrouterRequireZdr ? "Zero-retention only · API key" : "Multi-host router · API key", status: compatStatus("openrouter") },
    engy: { rail: (state.engyRequireZdr ?? true) ? "Certified zero-retention · API key" : "Worker pool · API key", status: compatStatus("engy") },
    deepinfra: { rail: "Direct OpenAI-compatible host · API key", status: compatStatus("deepinfra") },
    akashml: { rail: "Direct AkashML host · API key", status: compatStatus("akashml") },
    malibu: { rail: "Apple Silicon pool · 1M free/day · API key", status: compatStatus("malibu") },
    gray: {
      rail: "Intel TDX gateway · gCREDIT on MegaETH",
      status: creds?.configuredProviders?.includes("gray") ? pill("green", "Key saved") : mutedNote("Not set"),
    },
  };
  const modesFor = (id: Exclude<CloudProviderTab, "wallets">) => taxonomy?.providers.find((p) => p.providerId === id)?.modes ?? [];
  const displayModeFor = (id: Exclude<CloudProviderTab, "wallets">) => { const r = modesFor(id).filter((m) => m.runnable); return (selectedTags.length ? r.find((m) => selectedTags.every((t) => m.enforcedTags.includes(t))) : r[0]) ?? r[0] ?? null; };
  const visibleProviderGroups = useMemo(() => CLOUD_PROVIDER_GROUPS.map((g) => ({ ...g, providers: g.providers.filter((id) => allowedTabs.includes(id)) })).filter((g) => g.providers.length > 0), [allowedTabs]);
  const galleryProviders = useMemo(() => visibleProviderGroups.flatMap((g) => g.providers), [visibleProviderGroups]);
  const filteredGalleryProviders = useMemo(() => galleryProviders.filter((id) => selectedTags.length === 0 || (taxonomy?.providers.find((p) => p.providerId === id)?.modes ?? []).some((m) => m.runnable && selectedTags.every((t) => m.enforcedTags.includes(t)))), [galleryProviders, selectedTags, taxonomy]);
  const torGate = (show: boolean, message: string) => (show ? <InlineTorBanner message={message} running={torRunning} starting={torBusy} onStart={() => toggleDaemon("tor")} /> : null);
  const termsPrompt = <SubtlePanel className="flex flex-wrap items-center justify-between gap-3 p-3.5 text-[12.5px]"><span className="text-sec">Accept the Beta Wallet Terms in Overview to pay from a wallet.</span><button type="button" className="cloak-btn-primary shrink-0" onClick={() => setSelectedTab("wallets")}>Review Terms…</button></SubtlePanel>;
  const tokenTorToggle = (
    <ToggleRow
      title="Route through Tor"
      description={
        fw.tokenTor
          ? "Currently using Tor. Providers can not see your IP address."
          : "Currently using direct HTTPS. Providers can see your IP address."
      }
      disabled={profile !== "privateCloud"}
      checked={fw.tokenTor}
      onChange={(tokenTor) => void onUpdateRule({ tokenTor })}
    />
  );
  const anonNotice = (msg: string) => <SubtlePanel className="flex flex-wrap items-center justify-between gap-2 px-3.5 py-2.5 text-[12px] text-sec"><span>{msg}</span><button type="button" className="cloak-btn-secondary" onClick={onOpenGeneral}>Change…</button></SubtlePanel>;
  const modelVerifyBar = (id: string, model: string, options: Array<[string, string]>, route: "near" | "phala", torBlocked: boolean, torMsg: string, onSelect: (v: string) => void, verify: { busy: boolean; label: string; busyLabel: string; onClick: () => void }, extraRight: ReactNode, selectDisabled = false) => {
    const off = offlineSession ? "Disabled while Offline Session is enabled." : undefined, disabled = offlineSession || profile !== "privateCloud" || torBlocked;
    return (
      <div className="flex flex-wrap items-center justify-between gap-2 border-t border-hairline pt-2">
        <div className="flex flex-wrap items-center gap-2"><label htmlFor={id} className="text-[12px] text-sec">Model</label><select id={id} value={model} disabled={selectDisabled} onChange={(e) => onSelect(e.target.value)} className="cloak-input py-1 text-[12px] max-w-[260px]">{options.map(([v, l]) => <option key={v} value={v}>{l}</option>)}</select><span title={off}><RefreshButton busy={routeModels[route].loading} disabled={disabled} label="Refresh Models" onClick={() => loadRouteModels(route)} className="cloak-btn-secondary py-1 text-[11.5px]" /></span></div>
        <div className="flex flex-wrap items-center gap-2">{extraRight}<span title={off ?? (torBlocked ? torMsg : undefined)}><RefreshButton busy={verify.busy} disabled={disabled} label={verify.label} busyLabel={verify.busyLabel} onClick={verify.onClick} /></span></div>
      </div>
    );
  };

  return (
    <div className="mx-auto max-w-[860px] space-y-4 pb-8">
      <header className="space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-2"><h1 className="text-[22px] font-semibold tracking-tight">Cloud AI</h1>{termsAccepted && profile !== "localOnly" && <button type="button" onClick={() => setModal("terms")} className="cloak-btn-secondary text-[12px]">Terms &amp; Privacy</button>}</div>
        {profile !== "localOnly" && (
          <div className="flex flex-wrap items-center gap-2" role="navigation" aria-label="Cloud AI section">
            <button type="button" onClick={() => setSelectedTab("wallets")} className={activeTab === "wallets" ? "cloak-btn-primary" : "cloak-btn-secondary"}>Overview</button>
            <select aria-label="Cloud AI provider" value={activeTab === "wallets" ? "" : activeTab} onChange={(e) => { if (e.target.value) setSelectedTab(e.target.value as CloudProviderTab); }} className={`cloak-input h-[31px] py-0 text-[12.5px] font-medium min-w-[175px] ${activeTab !== "wallets" ? "border-[var(--accent)]" : ""}`}>
              <option value="" disabled>Providers…</option>
              {visibleProviderGroups.map((g) => <optgroup key={g.id} label={g.label}>{g.providers.map((id) => <option key={id} value={id}>{tabLabel(id)}</option>)}</optgroup>)}
            </select>
          </div>
        )}
      </header>

      {profile === "localOnly" ? (
        <AlertBanner tone="warn" role="status" icon={<Slash aria-hidden="true" className="h-4 w-4" />} title="Cloud AI is disabled under ‘Local PC only’" actions={<button type="button" onClick={onOpenGeneral} className="cloak-btn-primary shrink-0">Open Preferences…</button>}><p className="text-sec">All cloud inference providers and cloud wallets are disabled.</p></AlertBanner>
      ) : (
        <>
          {profile === "anonCloud" && activeTab !== "wallets" && anonNotice("Only Anon Inference and Overview are active under zkAPI only.")}

          {activeTab === "wallets" && (
            <div className="space-y-4">
              {!termsAccepted ? <WalletTermsGateCard onAccepted={onStateUpdated} onAnnounce={onAnnounce} /> : (
                <>
                  <section aria-label="Wallet balances by chain" className="cloak-card p-5 space-y-3">
                    <div className="flex flex-wrap items-baseline justify-between gap-3">
                      <div className="flex flex-wrap items-baseline gap-2"><span className="text-[22px] font-semibold tracking-tight tabular-nums">{totalHeadline}</span>{secondaryEth && <span className="text-[13.5px] font-medium tabular-nums text-sec">+ {secondaryEth}</span>}</div>
                      <div className="flex flex-wrap items-center gap-2">
                        {profile === "privateCloud" && <><button type="button" onClick={() => setModal("bridge")} className="cloak-btn-primary inline-flex items-center gap-1.5"><ArrowLeftRight aria-hidden="true" className="h-3.5 w-3.5" />Bridge…</button><button type="button" onClick={() => setModal("arc")} className="cloak-btn-secondary">Arc &amp; Gateway…</button></>}
                        <button type="button" disabled={refreshBalAct.busy} onClick={() => void refreshBalances()} aria-label="Refresh wallet balances" title="Refresh balances" className="cloak-btn-secondary inline-flex h-[31px] w-[31px] items-center justify-center p-0"><RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${refreshBalAct.busy ? "animate-spin" : ""}`} /></button>
                      </div>
                    </div>
                    {balances?.chains.length ? <div className="divide-y divide-hairline border-t border-hairline">{balances.chains.map((c) => <div key={c.id} className="flex items-center justify-between gap-3 py-2.5"><div className="min-w-0 flex-1"><div className="flex flex-wrap items-baseline gap-2"><span className="min-w-0 text-[13.5px] font-medium [overflow-wrap:anywhere]">{c.name}</span><span className="text-[12px] text-muted">{c.assetLabel}</span></div>{(c.error || c.detailText) && <p className={`mt-0.5 min-w-0 text-[11.5px] tabular-nums [overflow-wrap:anywhere] ${c.unavailable ? "text-warn" : "text-sec"}`}>{c.error ?? c.detailText}</p>}</div><span className={`shrink-0 text-[13.5px] tabular-nums ${c.unavailable ? "font-medium text-warn" : c.hasBalance ? "font-semibold text-ink" : "font-normal text-muted"}`}>{c.unavailable ? "Unknown" : c.amountText}</span></div>)}</div> : null}
                    {(balError || someBalUnavailable) && <p role="alert" className="text-[12px] text-warn">{balError ? `Couldn't read wallet balances (${balError}).` : "One or more chain balances couldn't be read — totals may be incomplete."}</p>}
                    <p className="flex min-h-[18px] items-center gap-1.5 text-[12px] text-warn">{balances?.isLowBalance ? <><AlertCircle aria-hidden="true" className="h-3.5 w-3.5 shrink-0" /><span>Running low. Add $5 to $20 to the wallet your chats use.</span></> : balances?.exceedsBetaGuidance ? <><ShieldCheck aria-hidden="true" className="h-3.5 w-3.5 shrink-0" /><span>Beta: keep wallet balances small ($5 to $20) and keep an encrypted wallet backup.</span></> : null}</p>
                  </section>
                  {profile === "privateCloud" && state.venicePays === "key" && creds?.hasVeniceKey && (
                    <section className="cloak-card p-4">
                      <VeniceAccountCreditSection
                        hasVeniceKey canReachCloud={!offlineSession} isVisible={activeTab === "wallets"}
                        credit={veniceCredit} refreshing={refreshBalAct.busy} onRefresh={() => void refreshBalances()}
                      />
                    </section>
                  )}
                  <SectionCard headingId="providers-gallery-heading" title={`Cloud Providers (${selectedTags.length ? `${filteredGalleryProviders.length} of ${galleryProviders.length}` : galleryProviders.length})`} className="p-5 space-y-3" actions={selectedTags.length > 0 ? <button type="button" onClick={() => setSelectedTags([])} className="cloak-btn-secondary text-[11.5px]">Clear filters</button> : undefined}>
                    <div className="flex flex-wrap items-center gap-1.5" role="group" aria-label="Filter by privacy property">
                      <span className="text-[11.5px] font-medium text-muted mr-1">Filter by type</span>
                      {(taxonomy?.tags ?? Object.values(PRIVACY_TAG_FALLBACK)).map((tag) => { const on = selectedTags.includes(tag.id); return <button key={tag.id} type="button" aria-pressed={on} title={tag.tooltip} onClick={() => setSelectedTags((p) => (p.includes(tag.id) ? p.filter((x) => x !== tag.id) : [...p, tag.id]))} className="inline-flex items-center gap-1.5 rounded-[7px] border px-2 py-1 text-[11.5px] font-medium transition-colors cursor-pointer" style={{ backgroundColor: on ? `${tag.darkHex}24` : undefined, borderColor: on ? `${tag.darkHex}80` : "var(--hairline)", color: on ? "var(--ink)" : "var(--sec)" }}><span aria-hidden="true" className="h-1.5 w-3 rounded-full" style={{ backgroundColor: tag.darkHex }} />{tag.label}</button>; })}
                    </div>
                    {torGate(selectedTags.includes("anonNet") && !torRunning, "Tor is stopped — start Tor to include Tor-routed providers under Anon Net.")}
                    {selectedTags.includes("zdr") && profile === "privateCloud" && (!state.openrouterRequireZdr || !(state.engyRequireZdr ?? true) || !(state.surplusRequireZdr ?? true)) && <SubtlePanel className="flex flex-wrap items-center justify-between gap-2 p-3 text-[12px] text-sec"><span>Zero-data-retention enforcement is off for OpenRouter, Engy, or Surplus.</span><button type="button" onClick={() => patchSettings({ openrouterRequireZdr: true, engyRequireZdr: true, surplusRequireZdr: true }, "Zero-data-retention required for OpenRouter, Engy, and Surplus")} className="cloak-btn-primary shrink-0">Require Zero Retention</button></SubtlePanel>}
                    {filteredGalleryProviders.length === 0 ? (
                      <SubtlePanel className="flex flex-wrap items-center justify-between gap-2 p-3 text-[12px] text-sec"><span>{profile === "privateCloud" ? "No provider has a single runnable mode enforcing all selected properties." : `No provider matches these tags under ${SECURITY_PROFILE_META[profile].title}. Switch to ${SECURITY_PROFILE_META.privateCloud.title} or clear filters.`}</span><div className="flex flex-wrap items-center gap-2">{profile !== "privateCloud" && <button type="button" onClick={() => void onSelectProfile("privateCloud")} className="cloak-btn-primary">Switch to {SECURITY_PROFILE_META.privateCloud.title}</button>}<button type="button" onClick={() => setSelectedTags([])} className="cloak-btn-secondary">Show All</button></div></SubtlePanel>
                    ) : (
                      <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-2.5">{filteredGalleryProviders.map((tab) => {
                        const r = providerRowsByTab[tab], title = tabLabel(tab), dm = displayModeFor(tab), tags = dm?.enforcedTags ?? ["standard" as CloudPrivacyTag];
                        return (
                          <div key={tab} onClick={() => setSelectedTab(tab)} className="group flex flex-col justify-between gap-2 rounded-[11px] border border-hairline bg-subtle/60 p-3 min-h-[138px] cursor-pointer transition-colors hover:border-[var(--accent)] hover:bg-hover/70 focus-within:border-[var(--accent)]">
                            <div className="flex items-start justify-between gap-2"><span className="inline-flex h-8 w-8 shrink-0 items-center justify-center rounded-[8px] border border-hairline bg-card text-ink"><CloudProviderLogo id={tab} /></span><div className="flex items-center gap-1 pt-1">{tags.map((t) => { const m = PRIVACY_TAG_FALLBACK[t]; return <span key={t} title={`${m.label}${dm ? ` (${dm.label})` : ""}: ${m.tooltip}`} aria-label={m.label} className="h-[5px] w-3 rounded-full" style={{ backgroundColor: m.darkHex, opacity: selectedTags.length > 0 && !selectedTags.includes(t) ? 0.25 : 0.95 }} />; })}</div></div>
                            <div className="min-w-0 space-y-0.5"><div className="flex items-center justify-between gap-1.5"><p className="text-[13px] font-semibold truncate">{title}</p>{r.status}</div><p className="text-[11px] text-sec line-clamp-2">{selectedTags.length > 0 && dm && modesFor(tab).filter((x) => x.runnable).length > 1 ? `Via ${dm.label}` : r.rail}</p></div>
                            <div className="flex items-center justify-between gap-1.5 pt-1"><button type="button" onClick={(e) => { e.stopPropagation(); setSelectedTab(tab); }} className="cloak-btn-secondary text-[11px] py-0.5 px-2">Configure…</button><span onClick={(e) => e.stopPropagation()}><OutsideLink href={CLOUD_PROVIDER_URLS[tab]} label="Site" name={`Open ${title} website`} /></span></div>
                          </div>
                        );
                      })}</div>
                    )}
                  </SectionCard>
                  {onOpenSecretsBroker && profile === "privateCloud" && (
                    <SectionCard headingId="remote-cloud-credentials-heading" title="Remote Cloud Host Credentials" className="p-5">
                      <ItemRow className="p-0" primary={<span className="inline-flex items-center gap-2"><span aria-hidden="true" className="inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-[7px] border border-hairline bg-subtle text-ink"><KeyRound className="h-3.5 w-3.5" /></span><span className="text-[13px]">Secrets &amp; SSH Broker</span></span>}
                        badge={tunnel?.state === "running" || brokerSnap?.isRunning || tunnelActive || tunnel?.state === "error" ? pill(tunnel?.state === "error" || tunnel?.state === "connecting" || tunnel?.state === "retrying" ? "amber" : "green", TUNNEL_LABELS[tunnel?.state ?? ""] ?? "Local ready") : mutedNote(brokerSnap ? "Stopped" : brokerAct.busy ? "Checking…" : "Unavailable")}
                        secondary={<>{brokerAct.error && <p role="alert" className="text-[12px] text-err">{brokerAct.error}</p>}<p className="text-[12px] text-sec" title="Based on nearai/op-broker (MIT); see Credits.">{state.platform === "windows" ? "Windows Hello" : "Linux Polkit"} approval for 1Password secrets and SSH keys on remote cloud VMs or local agents.</p></>}
                        actions={<>{tunnelActive ? <button type="button" disabled={brokerAct.busy} onClick={() => void brokerAct.run("stop_tunnel")} className="cloak-btn-secondary">Stop Tunnel</button> : brokerSnap?.remoteHost.trim() ? (brokerRemote.allowed ? <button type="button" disabled={brokerAct.busy} onClick={() => void brokerAct.run("start_tunnel")} className="cloak-btn-secondary">Start Tunnel</button> : <button type="button" title={brokerRemote.blockedReason ?? undefined} onClick={onOpenGeneral} className="cloak-btn-secondary">Allowed connections…</button>) : null}<button type="button" onClick={onOpenSecretsBroker} className="cloak-btn-secondary">Manage…</button></>} />
                    </SectionCard>
                  )}
                  <Disclosure title="Inspect, Bridge & Backup" subtitle="Wallets · Arc · Cross-Rail · .cloakvault" open={inspectOpen} onToggle={() => setInspectOpen((v) => !v)}>
                    <SectionCard headingId="vault-heading" title="Wallets" className="p-5 space-y-4" actions={<>
                      <button type="button" onClick={() => { setCreateSeed({ kind: "venice", label: "" }); setModal("createWallet"); }} className="cloak-btn-primary inline-flex items-center gap-1.5"><Plus aria-hidden="true" className="h-3.5 w-3.5" />Create Wallet…</button>
                      <button type="button" disabled={!wallets.length} onClick={() => setModal("exportVault")} className="cloak-btn-secondary inline-flex items-center gap-1.5"><Download aria-hidden="true" className="h-3.5 w-3.5" />Export Backup…</button>
                      <button type="button" onClick={() => setModal("importVault")} className="cloak-btn-secondary inline-flex items-center gap-1.5"><Upload aria-hidden="true" className="h-3.5 w-3.5" />Import Backup…</button>
                    </>}>
                      {sb?.degradedFallback && <AlertBanner tone="warn" role="alert" title={sb.backingLabel || "Local key file fallback"}><p className="text-sec">{sb.warning || "OS keyring is unavailable; wallets are sealed with an owner-only local key file rather than your system keyring."}</p></AlertBanner>}
                      <p className="text-[12.5px] text-sec">Your wallets stay on this {deviceNoun(state.platform)}, {sb?.degradedFallback ? `sealed with ${sb.backingLabel || "a local key file"} (OS keyring unavailable)` : `encrypted to ${secretAccountLabel(state.platform)}`}. Private keys never appear in logs, settings files or on screen.</p>
                      <PaginatedList items={wallets} as="div" className="cloak-subtle divide-y divide-hairline" empty={<SubtlePanel className="p-4 text-[12.5px] text-sec">No wallets yet. Create one, or import a backup from Regents Cloak on Mac, Windows, or Linux.</SubtlePanel>} renderItem={(w) => {
                        const m = VAULT_WALLET_KIND_META[w.kind];
                        return (
                          <ItemRow key={w.id} className="px-3.5 py-2.5" primary={<span className="inline-flex items-center gap-2"><Wallet aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-muted" /><span className="text-[13px] font-semibold">{w.label}</span></span>} badge={<span className="text-[11.5px] text-muted">{m.label} · {m.asset}</span>} secondary={<p className="font-mono-cloak text-[12px] truncate text-sec" title={w.address}>{shortMiddle(w.address, 10, 8)}</p>}
                            actions={<><span className="text-[11px] text-muted">{formatRelativeTime(w.createdAt)}</span><button type="button" onClick={() => setQrTarget({ title: w.label, address: w.address, assetHint: m.asset })} aria-label={`Show QR code for ${w.label}`} title="Show QR code" className="cloak-btn-secondary inline-flex items-center gap-1"><QrCode aria-hidden="true" className="h-3.5 w-3.5" />QR</button><CopyButton value={w.address} ariaLabel={`Copy address for ${w.label}`} announceMsg={`Copied ${w.label} address`} onAnnounce={onAnnounce} />{termsAccepted && <button type="button" onClick={() => setRevealKeyWallet(w)} aria-label={`Export private key for ${w.label}`} className="cloak-btn-secondary">Export Key…</button>}</>} />
                        );
                      }} />
                    </SectionCard>
                  </Disclosure>
                  <CloudSpendActivitySection recentReceipts={state.spendSnapshot.recentReceipts} onAnnounce={onAnnounce} />
                  {profile === "anonCloud" && anonNotice("Boundless, NEAR AI, Surplus, and Venice are hidden under zkAPI only.")}
                </>
              )}
            </div>
          )}

          {activeTab === "near" && (
            <ProviderCard logoId="near" title="NEAR AI" rail="NEAR AI Cloud API key · verified private hardware" summary="Cloak verifies the model key before encrypting the complete request. It accepts only an authenticated reply."
              status={<div className="flex flex-wrap items-center gap-1.5">{keyStatus(creds?.hasNearKey)}{creds && !creds.nearSidecarAvailable && pill("amber", "Helper missing", { icon: <ShieldCheck aria-hidden="true" className="h-3 w-3" /> })}</div>}
              advancedOpen={Boolean(openAdv.near)} onToggleAdvanced={() => toggleAdv("near")}
              advancedContent={<div className="space-y-3">
                {creds?.nearSidecarPath && <CopyablePathRow label="Helper" path={creds.nearSidecarPath} onAnnounce={onAnnounce} />}
                {nearProof && (
                  <KvList
                    className="space-y-0.5 text-[11.5px]"
                    rows={[
                      { label: "Model key", value: nearProof.modelKeyFingerprint ?? "Unavailable", mono: true },
                      {
                        label: "Gateway TLS",
                        value: nearProof.gatewayTlsSha256 ?? "Unavailable",
                        mono: true,
                        show: Boolean(nearProof.gatewayTlsSha256),
                      },
                      {
                        label: "Connection",
                        value: [nearProof.tlsProtocol, nearProof.tlsKeyExchange].filter(Boolean).join(" · ") || "Verified",
                        mono: true,
                      },
                    ]}
                  />
                )}
                <ToggleRow title="Tor for NEAR AI" description={`Hides your IP from NEAR and hardware verification servers (${torRunning ? "Tor connected" : creds?.torSocksAvailable ? "Tor stopped" : "needs Tor"}).`} disabled={profile !== "privateCloud"} checked={fw.nearTor} onChange={(nearTor) => void onUpdateRule({ nearTor })} />
                <ToggleRow title="Require NEAR response signature" description="Blocks NEAR replies that arrive unsigned. Replies with a bad signature are always blocked." disabled={profile !== "privateCloud"} checked={fw.nearRequireSignature} onChange={(nearRequireSignature) => void onUpdateRule({ nearRequireSignature })} />
                <div className="flex flex-wrap items-center justify-between gap-3"><div className="min-w-0"><label htmlFor="near-proof-freshness" className="text-[12.5px] font-medium block">Hardware check</label><p className="text-[11.5px] text-sec">How long a passed check counts before NEAR is checked again.</p></div><select id="near-proof-freshness" value={state.proofFreshness} disabled={profile !== "privateCloud"} onChange={(e) => void onSetProofFreshness(e.target.value as ProofFreshness)} className="cloak-input min-w-[150px]">{PROOF_FRESHNESS_OPTS.map(({ value, label }) => <option key={value} value={value}>{label}</option>)}</select></div>
              </div>}>
              <ProviderApiKeyForm id="near-api-key-input" label="NEAR AI API key" hasKey={Boolean(creds?.hasNearKey)} onSave={(k) => saveProviderKey("near", k)} onClear={() => saveProviderKey("near", null)} />
              {torGate(profile === "privateCloud" && fw.nearTor, "Tor for NEAR AI is enabled, but Tor is currently stopped.")}
              {modelVerifyBar("near-attest-model", nearModel, [...new Set([nearModel, ...routeModels.near.ids, ...NEAR_CATALOG.map((m) => m.id)])].map((id) => [id, NEAR_CATALOG.find((m) => m.id === id)?.name ?? id]), "near", fw.nearTor && !torRunning, "Start Tor or disable NEAR Tor routing first.", setNearModel, { busy: nearVerifyAct.busy, label: "Verify Now", busyLabel: "Verifying…", onClick: () => void nearVerifyAct.run() }, <button type="button" onClick={() => setModal("traces")} className="cloak-btn-secondary">Traces &amp; Usage…</button>)}
              <div className="flex flex-wrap items-center justify-between gap-2 text-[11.5px] text-muted">
                <span title="Open-source Dstack TEE (Intel TDX + NVIDIA H100/H200 confidential compute).">
                  Hardware attestation proves the enclave server and its Ed25519 key, not model weights or host non-retention.
                </span>
                <OutsideLink href={CLOUD_PROVIDER_URLS.near} label="NEAR AI Cloud" name="Open NEAR AI Cloud website" />
              </div>
              {routeModels.near.error && <p role="alert" className="text-[12px] text-warn [overflow-wrap:anywhere]">Couldn&apos;t refresh live NEAR models: {routeModels.near.error}</p>}
              <StatusNote error={nearVerifyAct.error} />
              {nearProof && (
                <div className={`rounded-[8px] p-3.5 space-y-2.5 text-[12px] ${nearProof.ok ? "cloak-tone-ok" : "cloak-tone-warn"}`}>
                  <div className="flex flex-wrap items-center justify-between gap-2"><span className="font-semibold">{nearProof.summary}</span>{nearProof.hybridPqc && pill("green", "Quantum-resistant", { icon: <ShieldCheck aria-hidden="true" className="h-3 w-3" />, title: `Post-quantum key exchange: ${nearProof.tlsKeyExchange ?? "X25519MLKEM768"}` })}</div>
                  <MetricStrip cols="grid-cols-2 sm:grid-cols-4" items={[{ label: "Verified servers", value: formatInt(nearProof.modelServers) }, { label: "Verified GPUs", value: formatInt(nearProof.gpus) }, { label: "Model key", value: nearProof.modelKeyFingerprint ? <span title={nearProof.modelKeyFingerprint}>{shortMiddle(nearProof.modelKeyFingerprint, 8, 6)}</span> : "Unavailable", mono: Boolean(nearProof.modelKeyFingerprint) }, { label: "Connection", value: <span title={[nearProof.tlsProtocol, nearProof.tlsKeyExchange].filter(Boolean).join(" · ") || "Verified"}>{nearProof.hybridPqc ? "Quantum-resistant" : "Encrypted"}</span> }]} />
                </div>
              )}
            </ProviderCard>
          )}

          {activeTab === "phala" && (() => {
            const hasKey = Boolean(creds?.configuredProviders?.includes("phala")), model = state.chatModels.phala ?? PHALA_DEFAULT_MODEL, proof = phalaCheck?.proof ?? null;
            return (
              <ProviderCard logoId="phala" title="Phala" rail="Verified gateway · zero retention · API key" summary="Cloak checks Phala's gateway hardware before sending, and shows a reply only with Phala's signed receipt."
                status={keyStatus(hasKey)} advancedOpen={Boolean(openAdv.phala)} onToggleAdvanced={() => toggleAdv("phala")}
                advancedContent={<div className="space-y-3">{creds?.nearSidecarPath && <CopyablePathRow label="Helper" path={creds.nearSidecarPath} onAnnounce={onAnnounce} />}{proof ? <KvList className="space-y-0.5 text-[11.5px]" rows={[{ label: "App", value: shortMiddle(proof.appId, 10, 8), mono: true }, { label: "Commit", value: proof.repoCommit.slice(0, 7), mono: true }, { label: "Compose hash", value: shortMiddle(proof.composeSha256, 10, 6), mono: true }, { label: "Keyset digest", value: shortMiddle(proof.keysetDigest, 10, 6), mono: true }, { label: "Source", value: proof.repoUrl, mono: true }, { label: "Connection", value: [proof.tlsProtocol, proof.tlsKeyExchange].filter(Boolean).join(" · ") || "Verified", mono: true }]} /> : <p className="text-[12px] text-sec">Check Phala to inspect its verification details.</p>}</div>}>
                <ProviderApiKeyForm id="phala-api-key-input" label="Phala API key" hasKey={hasKey} onSave={(k) => saveProviderKey("phala", k)} onClear={() => saveProviderKey("phala", null)} />
                <div className="flex flex-wrap items-center justify-between gap-2 text-[12px] text-sec"><span>Get an API key on Phala.</span><OutsideLink href={CLOUD_PROVIDER_URLS.phala} label="Phala" name="Open Phala website" /></div>
                {torGate(profile === "privateCloud" && fw.tokenTor, "Tor routing is enabled for Phala, but Tor is currently stopped.")}
                <div className="border-t border-hairline pt-2">{tokenTorToggle}</div>
                {modelVerifyBar("phala-model", model, [...new Set([model, ...routeModels.phala.ids])].map((id) => [id, id]), "phala", fw.tokenTor && !torRunning, "Start Tor or disable Tor routing first.", (next) => void cloakIpc.setChatModel("phala", next).then(onStateUpdated, (err) => onAnnounce(errText(err))), { busy: phalaCheckAct.busy, label: "Check", busyLabel: "Checking…", onClick: () => void phalaCheckAct.run() }, phalaCheck ? pill(phalaCheck.ok ? "green" : "red", phalaCheck.ok ? "Verified" : "Failed", { icon: phalaCheck.ok ? <ShieldCheck aria-hidden="true" className="h-3 w-3" /> : undefined }) : mutedNote("Not checked"), profile !== "privateCloud")}
                {proof && <p className="text-[11.5px] text-sec" title={`dstack KMS verified · commit ${proof.repoCommit.slice(0, 7)} · compose ${shortMiddle(proof.composeSha256, 10, 6)} · keyset ${shortMiddle(proof.keysetDigest, 10, 6)}`}>Gateway hardware and published source verified. Technical hashes are in Advanced.</p>}
                {(phalaCheckAct.error || (phalaCheck && !phalaCheck.ok) || routeModels.phala.error) && <p role="alert" className="text-[12px] text-warn [overflow-wrap:anywhere]">{phalaCheckAct.error ?? (phalaCheck && !phalaCheck.ok ? phalaCheck.summary : routeModels.phala.error)}</p>}
                <p className="text-[11.5px] text-muted">Phala&apos;s hardware check proves the gateway and its public code, not the model.</p>
              </ProviderCard>
            );
          })()}

          {activeTab === "boundless" && (() => {
            const tempoWallet = wallets.find((w) => w.kind === "tempo") ?? null, tempoBal = balances?.chains.find((c) => c.id === "tempo") ?? null;
            const blocked = boundlessAct.busy || !tempoWallet || profile !== "privateCloud" || (fw.tokenTor && !torRunning);
            const tip = (action: string, okTip: string) => (!tempoWallet ? "Create a Tempo wallet first." : fw.tokenTor && !torRunning ? `Start Tor before ${action}.` : okTip);
            return (
              <ProviderCard logoId="boundless" title="Boundless" rail="Tempo USDC.e · pay per prompt" summary="Pays per prompt in USDC.e on Tempo, with gas paid in USDC.e too. Cloak builds each payment on this PC and signs only those payments."
                status={creds && !creds.senderSidecarAvailable ? pill("amber", "Unavailable") : mutedNote(creds?.senderSidecarAvailable ? "Ready" : "Checking…")}
                advancedOpen={Boolean(openAdv.boundless)} onToggleAdvanced={() => toggleAdv("boundless")}
                advancedContent={<div className="space-y-3">{tokenTorToggle}<ToggleRow bordered title="Boundless attribution" description="Off by default. Tells Boundless your requests come from Cloak. Never sent to other providers, and always off under Local PC only and zkAPI only." disabled={profile !== "privateCloud"} checked={fw.boundlessAttribution} onChange={(boundlessAttribution) => void onUpdateRule({ boundlessAttribution })} /></div>}>
                {torGate(profile === "privateCloud" && fw.tokenTor, "Tor routing is enabled for Boundless, but Tor is currently stopped.")}
                {!termsAccepted ? termsPrompt : (
                  <div className="space-y-2.5">
                    {tempoWallet ? <OperatingWalletCard title="Tempo USDC.e Wallet" address={tempoWallet.address} balance={tempoBal?.amountText ?? "Not read"} onAnnounce={onAnnounce} /> : <SubtlePanel className="p-3 flex flex-wrap items-center justify-between gap-2 text-[12px]"><span className="font-medium">Tempo USDC.e Wallet</span><button type="button" className="cloak-btn-primary text-[11.5px]" onClick={() => { setCreateSeed({ kind: "tempo", label: "Boundless Tempo Wallet" }); setModal("createWallet"); }}>Create Tempo Wallet</button></SubtlePanel>}
                    <p className="text-[11px] text-muted">Tempo MPP channels settle in Bridged USDC (USDC.e) on Tempo Mainnet (chain 4217), and Tempo gas is paid in USDC.e too.</p>
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <p className="text-[12px] text-sec">Close refunds what is unspent. Withdraw works without Boundless: it asks the network to close the deposit, then returns it 15 minutes later.</p>
                      <div className="flex items-center gap-1.5">
                        <button type="button" disabled={blocked} title={tip("closing deposit", "Refunds what's unspent.")} className="cloak-btn-secondary" onClick={() => void boundlessAct.run("Closing…", async () => { await cloakIpc.closeBoundlessChannel(state.chatModels.tempo ?? BOUNDLESS_DEFAULT_MODEL); return "Deposit closed. What was unspent went back to the wallet."; })}>Close Deposit</button>
                        <button type="button" disabled={blocked} title={tip("withdrawing", "Asks the network to close the deposit, then returns it 15 minutes later.")} className="cloak-btn-secondary" onClick={() => void boundlessAct.run("Submitting…", async () => (await cloakIpc.withdrawBoundlessChannel()).step === "requested" ? "Close requested. Press Withdraw again in 15 minutes to take the deposit back." : "Deposit returned to the wallet.")}>Withdraw</button>
                      </div>
                    </div>
                    <p role="status" aria-live="polite" className={`min-h-8 text-[12px] leading-4 ${boundlessNote?.error ? "text-err" : "text-sec"}`}>{boundlessNote?.text}</p>
                  </div>
                )}
              </ProviderCard>
            );
          })()}

          {activeTab === "venice" && (
            <ProviderCard logoId="venice" title="Venice" rail={state.venicePays === "key" ? "Venice account (DIEM / USD credits) · Private zero-retention" : "Base USDC prepaid · Private zero-retention"} summary="Contract-enforced zero data retention on Private models. Cloak does not verify Venice hardware quotes yet."
              status={<div className="flex flex-wrap items-center gap-1.5">{keyStatus(creds?.hasVeniceKey)}{fw.tokenTor && mutedNote(torRunning ? "via Tor" : "Tor required")}</div>}
              advancedOpen={Boolean(openAdv.venice)} onToggleAdvanced={() => toggleAdv("venice")}
              advancedContent={<div className="space-y-3">{tokenTorToggle}<ToggleRow bordered title="All tiers" description="Adds Anonymous models. The company that runs each one can read your messages and may keep them." disabled={profile !== "privateCloud"} checked={state.veniceAllTiers} onChange={(on) => void onSetVeniceAllTiers(on)} /></div>}>
              <div className="flex flex-wrap items-center justify-between gap-3"><p className="text-[12.5px] font-medium">Pay with</p><div className="w-[320px] max-w-full"><SegmentedControl<VenicePays> ariaLabel="Pay with" value={state.venicePays} onChange={(pays) => patchSettings({ venicePays: pays }, pays === "wallet" ? "New Venice chats pay from the wallet" : "New Venice chats use your key")} options={[{ value: "wallet", label: "Base USDC (x402)" }, { value: "key", label: "Venice Account (DIEM)" }]} /></div></div>
              {torGate(profile === "privateCloud" && fw.tokenTor, "Tor routing is enabled for Venice, but Tor is currently stopped.")}
              <ProviderApiKeyForm id="venice-api-key-input" label="Venice API key" hasKey={Boolean(creds?.hasVeniceKey)} onSave={(k) => saveProviderKey("venice", k)} onClear={() => saveProviderKey("venice", null)} extra={<RefreshButton busy={veniceTestAct.busy} disabled={profile !== "privateCloud"} label="Test Key" busyLabel="Testing…" onClick={() => void veniceTestAct.run()} />} />
              <VeniceAccountCreditSection
                hasVeniceKey={Boolean(creds?.hasVeniceKey)}
                canReachCloud={profile === "privateCloud" && !offlineSession} isVisible={activeTab === "venice"}
                credit={veniceCredit} refreshing={refreshBalAct.busy}
                veniceWalletAddress={wallets.find((w) => w.kind === "venice")?.address ?? null} onRefresh={() => void refreshBalances()}
              />
              {termsAccepted ? <div className="flex flex-wrap items-center justify-between gap-2 border-t border-hairline pt-2 text-[12px]"><div className="flex flex-wrap items-center gap-2 tabular-nums"><span className="text-sec">Venice wallet credit (Base USDC):</span><span className="font-semibold">{veniceCredit?.walletCreditUsd != null ? dollarsToCents(veniceCredit.walletCreditUsd) : (veniceCredit?.walletCreditStop ?? "Not read")}</span>{veniceCredit?.walletBaseUsdcMicro != null && <span className="text-muted">· Base USDC: {formatMicroUsd(veniceCredit.walletBaseUsdcMicro)}</span>}</div><button type="button" onClick={() => { setVeniceTopUpSeen(true); setModal("veniceTopUp"); }} className="cloak-btn-secondary">Top Up…</button></div> : termsPrompt}
              <StatusNote error={veniceTestAct.error} />
              {veniceCheck && <div className={`rounded-[8px] p-3 space-y-2 text-[12px] ${veniceCheck.ok ? "cloak-tone-ok" : "cloak-tone-warn"}`}><div className="flex flex-wrap items-center justify-between gap-2"><span className="font-semibold">{veniceCheck.summary}</span><div className="flex items-center gap-2 tabular-nums text-[11.5px] text-sec"><span>{veniceCheck.viaTor ? "via Tor" : "Direct"}</span>{veniceCheck.ok && <span>· {plural(veniceCheck.modelCount, "model", "models")} · {formatInt(veniceCheck.latencyMs)}ms</span>}</div></div>{veniceCheck.sampleModels.length > 0 && <div className="flex flex-wrap gap-1.5">{veniceCheck.sampleModels.map((m) => <code key={m} className="font-mono-cloak rounded border border-hairline bg-card px-2 py-0.5 text-[11px]">{m}</code>)}</div>}</div>}
              <ProviderPrivacyModes modes={modesFor("venice")} />
            </ProviderCard>
          )}

          {activeTab === "surplus" && (
            <div className="space-y-4">
              {torGate(profile === "privateCloud" && fw.tokenTor, "Tor routing is enabled for Surplus, but Tor is currently stopped.")}
              <SurplusProviderSection state={state} creds={creds} surplusWallet={wallets.find((w) => w.kind === "surplus") ?? null} canReachCloud={profile === "privateCloud"} onStateUpdated={onStateUpdated} onCredentialsUpdated={(u) => { setCreds(u); onCredentialsUpdated(u); }} onCreateSurplusWallet={() => { setCreateSeed({ kind: "surplus", label: "Surplus Base Wallet" }); setModal("createWallet"); }} onShowWalletQr={(w) => setQrTarget({ title: w.label, address: w.address, assetHint: VAULT_WALLET_KIND_META[w.kind].asset })} onRevealWalletKey={setRevealKeyWallet} onAnnounce={onAnnounce} />
              <Disclosure title={`Connection · ${fw.tokenTor ? "Tor" : "Direct"}`} open={Boolean(openAdv.surplus)} onToggle={() => toggleAdv("surplus")}>{tokenTorToggle}</Disclosure>
            </div>
          )}

          {activeTab === "opengradient" && <OpenGradientSection canReachCloud={profile === "privateCloud"} termsAccepted={termsAccepted} onOpenOverview={() => setSelectedTab("wallets")} onAnnounce={onAnnounce} />}

          {activeTab === "blackthorn" && (
            <BlackthornCloudPanel
              state={state}
              creds={creds}
              torRunning={torRunning}
              isVisible={activeTab === "blackthorn"}
              modes={modesFor("blackthorn")}
              onCredentialsUpdated={(u) => {
                setCreds(u);
                onCredentialsUpdated(u);
              }}
              onStateUpdated={onStateUpdated}
              onAnnounce={onAnnounce}
            />
          )}
          {activeTab === "gray" && (
            <GrayPanel
              mode="cloud"
              state={state}
              creds={creds}
              torRunning={torRunning}
              isVisible={activeTab === "gray"}
              modes={modesFor("gray")}
              onCredentialsUpdated={(u) => {
                setCreds(u);
                onCredentialsUpdated(u);
              }}
              onAnnounce={onAnnounce}
            />
          )}

          {isCompatTab(activeTab) && (() => {
            const def = Array.isArray(providerDefs) ? providerDefs.find((d) => d.id === activeTab) : undefined, hasKey = Boolean(creds?.configuredProviders?.includes(activeTab));
            const compatTor = activeTab === "prime_inference" ? Boolean(state.primeTor) : activeTab === "pearl" ? Boolean(state.pearlTor) : fw.tokenTor, displayName = def?.displayName ?? activeTab;
            const disclaimer = activeTab === "prime_inference" ? "This cap is enforced locally by Regents Cloak. Prime Inference API keys do not expose an automatic remote spend cap; review billing in your Prime Intellect account."
              : activeTab === "chutes" ? (state.chutesE2eeEnabled ? "End-to-end encryption is required: Chutes chat stays blocked until encrypted sessions are supported. Cloak never falls back to standard HTTPS." : `Standard HTTPS only — picking an enclave model here does not add client-side encryption.${state.platform === "windows" ? " End-to-end encryption for Chutes is unavailable on Windows." : ""}`) : null;
            const rawRegions = engyRegionsDraft.split(",").map((s) => s.trim()).filter(Boolean), badRegions = rawRegions.filter((r) => !/^[a-z]{2}(-[a-z0-9]+)*$/i.test(r));
            return (
              <ProviderCard logoId={activeTab} title={displayName} rail={def?.baseUrl ? <span className="inline-flex flex-wrap items-center gap-1.5"><span className="font-mono-cloak text-[11.5px] break-all">{def.baseUrl}</span><CopyButton value={def.baseUrl} label="Copy" ariaLabel={`Copy ${def.displayName} base URL`} announceMsg={`Copied ${def.displayName} base URL`} onAnnounce={onAnnounce} size="xs" /></span> : ""} summary={COMPAT_SUMMARIES[activeTab]} status={<div className="flex items-center gap-2">{activeTab === "chutes" && state.chutesE2eeEnabled && pill("amber", "Blocked", { title: "Blocked (HTTP 501) until live ML-KEM-768 negotiation is available." })}{keyStatus(hasKey)}<OutsideLink href={CLOUD_PROVIDER_URLS[activeTab]} label="Website" name={`Open ${displayName} website`} /></div>} advancedOpen={Boolean(openAdv[activeTab])} onToggleAdvanced={() => toggleAdv(activeTab)} advancedContent={
                <div className="space-y-3">
                  {activeTab === "pearl" && (
                    <div className="space-y-2.5 text-[12px] text-sec">
                      <ToggleRow title="Route Pearl through Tor (blocks requests if Tor is stopped)" checked={Boolean(state.pearlTor)} onChange={(pearlTor) => void cloakIpc.updateSettings({ pearlTor }).then((next) => { onStateUpdated(next); setCompatNote(null); }).catch((e) => setCompatNote(errText(e)))} />
                      <p>Residency: <strong className="text-ink">{state.pearlResidency === "enterpriseEu" ? "Enterprise EU" : state.pearlResidency === "enterpriseCustom" ? "Enterprise Custom HTTPS" : "Global (US / Global)"}</strong> · Store prompts: <strong className="text-ink">{state.pearlStorePrompts === "declaredOff" ? "User declared Off" : state.pearlStorePrompts === "declaredOn" ? "User declared On" : "Unknown / user declared"}</strong></p>
                      <div className="flex flex-wrap items-center gap-2">
                        {onOpenPearlWorkspace && <button type="button" onClick={onOpenPearlWorkspace} className="cloak-btn-primary">Configure in Pearl Workspace…</button>}
                        <OutsideLink href={CLOUD_PROVIDER_URLS.pearl} label="Top Up Credits" name="Open Pearl dashboard to top up USD credits" />
                      </div>
                    </div>
                  )}
                  {activeTab === "prime_inference" && <>
                    {boolRow("primeShowGatewayModels", "Show Prime Gateway models", "Shows third-party gateway models alongside Prime Hosted models (labeled separately).", state.primeShowGatewayModels ?? true)}
                    {boolRow("primeTor", "Route Prime through Tor (experimental)", "Off by default. Hides your IP via Tor.", state.primeTor ?? false, { bordered: true, disabled: profile !== "privateCloud" })}
                    <InlineSaveRow value={primeTeamDraft} onChange={setPrimeTeamDraft} placeholder="Optional team ID" buttonLabel="Save Team ID" onSubmit={() => { const t = primeTeamDraft.trim(); if (/\s/.test(t)) return setCompatNote("Team ID cannot contain spaces."); setPrimeTeamDraft(t); patchSettings({ primeTeamId: t || null }, undefined, () => setCompatNote(t ? "Saved team ID." : "Cleared team ID.")); }} />
                  </>}
                  {activeTab === "openrouter" && <>
                    {boolRow("openrouterRequireZdr", "Zero-data-retention providers only", <span title="Sends provider.zdr = true">Zero-data-retention providers only — no fallback to logging hosts. Also confirm Safety Retention is off in your OpenRouter privacy settings.</span>, state.openrouterRequireZdr ?? false)}
                    {boolRow("openrouterAttribution", "Identify Cloak to OpenRouter", <span title="Sends HTTP-Referer and X-Title headers.">Off by default. Lets OpenRouter see that requests came from Cloak.</span>, state.openrouterAttribution ?? false, { bordered: true })}
                    <InlineSaveRow value={orHostsDraft} onChange={setOrHostsDraft} placeholder="Allowed hosts only, comma-separated (no fallbacks)" buttonLabel="Save Allowlist" onSubmit={() => patchSettings({ openrouterAllowedHosts: orHostsDraft.split(",").map((s) => s.trim()).filter(Boolean) })} />
                    <div className="flex flex-wrap items-center gap-2">
                      <button type="button" className="cloak-btn-secondary" title="Connect via OpenRouter PKCE OAuth flow." onClick={() => void cloakIpc.startOpenRouterPkce(45123).then((p) => { setOrPkceUrl(p.authUrl); setCompatNote(null); }).catch((e) => setCompatNote(errText(e)))}>Sign in with OpenRouter…</button>
                      <OutsideLink href={CLOUD_PROVIDER_URLS.openrouter} label="OpenRouter" name="Open OpenRouter website" />
                      {orPkceUrl && <><OutsideLink href={orPkceUrl} label="Open OpenRouter Login" primary /><CopyButton value={orPkceUrl} label="Copy URL" ariaLabel="Copy OpenRouter login URL" onAnnounce={onAnnounce} /></>}
                    </div>
                  </>}
                  {activeTab === "engy" && <>
                    {boolRow("engyRequireZdr", "Zero-data-retention providers only", <span title="Sends provider.zdr = true and blocks with HTTP 503 if unavailable.">Zero-data-retention providers only — stops the request if no eligible host is available.</span>, state.engyRequireZdr ?? true)}
                    {boolRow("engyRequestToploc", "Request execution receipt (unverified)", <span title="Requests TOPLOC proof metadata.">Asks Engy for an execution receipt. Cloak cannot verify these receipts locally yet.</span>, state.engyRequestToploc ?? false, { bordered: true })}
                    <InlineSaveRow value={engyRegionsDraft} onChange={setEngyRegionsDraft} placeholder="Allowed regions (comma-separated, e.g. eu-west, us-east)" buttonLabel="Save Regions" onSubmit={() => { if (badRegions.length) return setCompatNote(`Invalid region code(s): ${badRegions.join(", ")}. Use comma-separated codes like eu-west, us-east.`); setCompatNote(null); patchSettings({ engyAllowedRegions: rawRegions }); }} />
                    {badRegions.length > 0 && <p role="alert" className="text-[11px] text-warn">Invalid region code(s): {badRegions.join(", ")}. Use comma-separated region codes like eu-west, us-east.</p>}
                  </>}
                  {activeTab === "chutes" && boolRow("chutesE2eeEnabled", "Require attested end-to-end encryption", <span title="Requires ML-KEM-768 E2EE; blocks Standard HTTPS fallback with HTTP 501.">{state.platform === "windows" ? "End-to-end encryption for Chutes is unavailable on Windows. Standard HTTPS only." : "Encrypted sessions are not supported yet; turning this on blocks Chutes chat so Cloak never falls back to standard HTTPS."}</span>, Boolean(state.chutesE2eeEnabled), { disabled: state.platform === "windows" })}
                  {activeTab === "akashml" && <p className="text-[12px] text-sec">Default chat model: <code className="font-mono-cloak">{state.chatModels.akashml ?? "Configured after catalog check"}</code>. Redirects are blocked so your API key can&apos;t be sent elsewhere.</p>}
                  {activeTab === "malibu" && (
                    <div className="space-y-2.5 text-[12px] text-sec">
                      {tokenTorToggle}
                      <p>
                        Redirects are blocked so your Malibu API key (<code className="font-mono-cloak">mp_…</code>)
                        cannot be forwarded elsewhere.
                      </p>
                    </div>
                  )}
                  {activeTab === "deepinfra" && <p className="text-[12px] text-sec">Zero-data-retention mode excludes third-party models. Redirects are blocked so your API key can&apos;t be sent elsewhere.</p>}
                </div>
              }>
                {def && <PrivacyFactMatrix def={def} disclaimer={disclaimer} modes={modesFor(activeTab)} />}
                {torGate(profile === "privateCloud" && compatTor, `Tor routing is enabled for ${displayName}, but Tor is currently stopped.`)}
                <ProviderApiKeyForm key={activeTab} id={`${activeTab}-api-key`} label={`${displayName} API key`} hasKey={hasKey} onSave={(k) => saveProviderKey(activeTab, k)} onClear={() => saveProviderKey(activeTab, null)}
                  extra={hasKey ? <span title={profile !== "privateCloud" ? "Switch Allowed connections to Cloud allowed to test this provider." : compatTor && !torRunning ? "Start Tor or disable Tor routing first." : "Check live API key and model catalog."}><RefreshButton busy={compatTestAct.busy} disabled={compatSaving || profile !== "privateCloud" || (compatTor && !torRunning)} label="Test" busyLabel="Testing…" onClick={() => void compatTestAct.run(activeTab)} /></span> : undefined} />
                {compatTest && <p role={compatTest.ok ? undefined : "alert"} className={`flex items-start gap-1.5 text-[12px] [overflow-wrap:anywhere] ${compatTest.ok ? "text-ok" : "text-warn"}`}>{compatTest.ok ? <CheckCircle2 aria-hidden="true" className="mt-px h-3.5 w-3.5 shrink-0" /> : <AlertCircle aria-hidden="true" className="mt-px h-3.5 w-3.5 shrink-0" />}<span>{compatTest.text}</span></p>}
                {compatNote && <p className="text-[12px] text-sec break-all">{compatNote}</p>}
                {activeTab === "malibu" && (
                  <MalibuCloudPanel
                    state={state}
                    hasKey={hasKey}
                    torRunning={torRunning}
                    onStateUpdated={onStateUpdated}
                    onPatchSettings={(p, msg) => patchSettings(p, msg)}
                    onAnnounce={onAnnounce}
                  />
                )}
              </ProviderCard>
            );
          })()}

          {activeTab === "orbio" && <OrbioSection profile={profile} orbioTor={Boolean(state.orbioTor)} torRunning={torRunning} torBusy={torBusy} onToggleOrbioTor={(orbioTor) => patchSettings({ orbioTor })} onStartTor={() => toggleDaemon("tor")} onAnnounce={onAnnounce} />}

          {activeTab === "zkapi" && (
            <ProviderCard logoId="zkapi" title="Anon Inference (zkAPI)" rail="Ethereum Mainnet ETH · unlinkable proofs" summary={isLinux ? "Sealed VM and zkAPI Anon Inference are not available on Linux yet. Tor still works for Boundless, Venice, Surplus, and NEAR AI." : zkapiUnsupported ? "The Hyper-V Sealed VM isolates Tor-routed requests on this PC with no network card of its own. The encrypted zkAPI payment disk is currently macOS-only." : `Runs in a sealed virtual machine on this ${deviceNoun(state.platform)} with no network card of its own. All its traffic goes over Tor, and its payment disk is encrypted.`}
              status={phase3Status?.zkapiReady || isLinux || zkapiUnsupported ? pill(phase3Status?.zkapiReady ? "green" : "amber", phase3Status?.zkapiReady ? "zkAPI Ready" : isLinux ? "Unavailable on Linux" : phase3Status?.vmState === "running" ? "VM running · macOS-only" : "macOS-only", { icon: phase3Status?.zkapiReady ? <ShieldCheck aria-hidden="true" className="h-3 w-3" /> : <Lock aria-hidden="true" className="h-3 w-3" /> }) : mutedNote("VM stopped")}
              advancedOpen={Boolean(openAdv.zkapi)} onToggleAdvanced={() => toggleAdv("zkapi")}
              advancedContent={<div className="space-y-3">
                {phase3Status?.torBinaryPath && <CopyablePathRow label="Tor" path={phase3Status.torBinaryPath} onAnnounce={onAnnounce} />}
                <ToggleRow title="Cover traffic" description={`Fetches random public pages over Tor to blur prompt timing. Always on for zkAPI (${plural(phase3Status?.coverTargetCount ?? 0, "page", "pages")} loaded).`} disabled={profile !== "privateCloud"} checked={fw.cover} onChange={(cover) => void onUpdateRule({ cover })} />
                {phase3Status && <div className="space-y-1"><p className="text-[12.5px] font-medium">Technical details</p><p className="font-mono-cloak text-[11.5px] break-words select-text text-muted">Tor: {phase3Status.torSummary}</p><p className="font-mono-cloak text-[11.5px] break-words select-text text-muted">Sealed VM: {phase3Status.vmSummary}</p>{memory && <p className="font-mono-cloak text-[11.5px] break-words select-text text-muted">Memory: {memoryDetail(memory)}</p>}</div>}
              </div>}>
              <SubtlePanel className="p-3.5 space-y-2.5">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex flex-wrap items-center gap-2"><span className="text-[13px] font-semibold">Tor</span>{phase3Status?.torState === "running" || phase3Status?.torState === "error" || phase3Status?.torState === "bootstrapping" ? pill(phase3Status.torState === "running" ? "green" : phase3Status.torState === "error" ? "red" : "amber", phase3Status.torState === "running" ? "Connected" : phase3Status.torState === "error" ? "Error" : `Connecting ${phase3Status.torBootstrapPercent}%`) : mutedNote("Stopped")}</div>
                  <DaemonToggleBtn running={torRunning} busy={daemonAct.isBusy("tor")} disabled={daemonAct.isBusy("tor") || (torStop !== null && !torStop.startAgain)} stopLabel="Stop Tor" startLabel={torStop?.startAgain ? "Start Again" : "Start Tor"} onClick={() => toggleDaemon("tor")} />
                </div>
                <div className="space-y-1"><ProgressBar percent={phase3Status?.torBootstrapPercent ?? 0} label="Tor connection progress" /><div className="flex flex-wrap items-start justify-between gap-3 text-[11.5px]"><p className="min-h-12 min-w-0 flex-1 leading-4 line-clamp-3 text-sec" title={torWords}>{stopCopy(torStop, torWords)}</p><span className="inline-flex shrink-0 items-center gap-1 leading-4 font-medium text-ok"><Lock aria-hidden="true" className="h-3 w-3" />Cover traffic always on ({plural(phase3Status?.coverTargetCount ?? 0, "page", "pages")})</span></div></div>
              </SubtlePanel>
              {isLinux ? <AlertBanner tone="warn" title="Sealed VM & zkAPI unavailable on Linux"><p className="text-sec">Linux builds do not ship a Sealed VM launcher yet. Use Tor above with Boundless, Venice, Surplus, or NEAR AI instead.</p></AlertBanner> : <>
                <SubtlePanel className="p-3.5 space-y-3">
                  <div className="flex items-start justify-between gap-3">
                    <div className="min-w-0 flex-1 space-y-1">
                      <p className="text-[13px] font-semibold">Sealed VM</p>
                      <p className="min-h-12 text-[11.5px] leading-4 line-clamp-3 text-sec" title={vmWords}>{stopCopy(vmStop, vmWords)}</p>
                      <KvList className="space-y-0.5 text-[11.5px]" rows={[{ label: "Memory", value: memory ? (memory.total === null ? "Can't be measured" : formatBytes(memory.total)) : "Measuring…" }, { label: "Last check", value: lastCheckText(phase3Status?.vmLastCheck ?? null) }]} />
                    </div>
                    <DaemonToggleBtn running={phase3Status?.vmState === "running"} busy={daemonAct.isBusy("vm")} disabled={daemonAct.isBusy("vm") || (phase3Status?.vmState !== "running" && !preflight?.ready)} stopLabel="Stop VM" startLabel={vmStop?.startAgain ? "Start Again" : "Start Sealed VM"} onClick={() => toggleDaemon("vm")} />
                  </div>
                  {(preflight?.checks.length ?? 0) > 0 && <ul className="grid gap-1.5 sm:grid-cols-2">{preflight!.checks.map((item) => <li key={item.id} className="flex items-start gap-2 rounded-[6px] border border-hairline bg-card px-2.5 py-2 text-[11.5px]">{item.ok ? <CheckCircle2 aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0 text-ok" /> : <XCircle aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0 text-warn" />}<div className="min-w-0"><p className="font-medium leading-tight">{item.label}</p><p className="truncate text-[11px] text-muted" title={item.detail}>{item.detail}</p></div></li>)}</ul>}
                  {preflight && !preflight.ready && preflight.remediationPowershell && <div className="space-y-1.5"><p className="text-[11.5px] font-medium text-warn">To turn on Hyper-V and Virtual Machine Platform, run this in PowerShell as administrator:</p><CopySnippet value={preflight.remediationPowershell} label="Hyper-V PowerShell command" onCopied={onAnnounce} /></div>}
                  <StatusNote error={phase3Error} />
                </SubtlePanel>
                {zkapiUnsupported ? <AlertBanner tone="warn" title="zkAPI payment disk is macOS-only for now"><p className="text-sec">The Hyper-V Sealed VM above isolates Tor-routed requests for Boundless, Venice, Surplus, and NEAR AI. Encrypted zkAPI payment disk deposits are currently macOS-only.</p></AlertBanner>
                  : termsAccepted ? <Suspense fallback={null}><ZkApiFundsSection vmRunning={phase3Status?.vmState === "running"} stop={cloudStop?.stop ?? null} starting={daemonAct.isBusy(cloudStop?.part === "tor" ? "tor" : "vm")} onStartAgain={() => toggleDaemon(cloudStop?.part === "tor" ? "tor" : "vm")} autoWithdraw={state.autoWithdrawBeforeExpiry} onStateUpdated={onStateUpdated} onBalancesChanged={refreshBalances} onShowQr={(title, address, assetHint) => setQrTarget({ title, address, assetHint })} onAnnounce={onAnnounce} /></Suspense> : termsPrompt}
              </>}
            </ProviderCard>
          )}
        </>
      )}

      <Suspense fallback={null}>
        {modal === "bridge" && <BridgeModal open securityProfile={profile} balances={balances} torRequired={fw.tokenTor} torRunning={torRunning} torStarting={torBusy} onStartTor={() => toggleDaemon("tor")} onOpenConnections={onOpenGeneral} onClose={() => setModal(null)} onBalancesChanged={async () => { await refreshBalances(); }} onAnnounce={onAnnounce} />}
        {modal === "arc" && <ArcTransfersModal open veniceAddress={wallets.find((w) => w.kind === "venice")?.address ?? null} balances={balances} onBalancesChanged={refreshBalances} onAnnounce={onAnnounce} onClose={() => setModal(null)} />}
        {veniceTopUpSeen && <VeniceTopUpModal open={modal === "veniceTopUp"} credit={veniceCredit} uncertainTopUp={state.veniceUncertainTopUp ?? null} onStateUpdated={onStateUpdated} onRefresh={refreshBalances} onAnnounce={onAnnounce} onClose={() => setModal(null)} />}
        {modal === "traces" && <NearTracesModal open chats={chats} onOpenChat={onOpenChat} onAnnounce={onAnnounce} onClose={() => setModal(null)} />}
        {qrTarget && <WalletQrModal open title={qrTarget.title} address={qrTarget.address} assetHint={qrTarget.assetHint} onAnnounce={onAnnounce} onClose={() => setQrTarget(null)} />}
        {revealKeyWallet && <PrivateKeyRevealModal wallet={revealKeyWallet} onAnnounce={onAnnounce} onClose={() => setRevealKeyWallet(null)} />}
      </Suspense>
      <WalletTermsModal open={modal === "terms"} acceptedAt={state.walletTermsAcceptedAt} onClose={() => setModal(null)} />
      {(modal === "createWallet" || modal === "exportVault" || modal === "importVault") && <VaultModals key={modal} modal={modal} platform={state.platform} initialKind={createSeed.kind} initialLabel={createSeed.label} onClose={() => setModal(null)} onCreated={refreshCloudState} onImported={async (w) => { setWallets(w); await refreshBalances(); }} onAnnounce={onAnnounce} />}
    </div>
  );
}
