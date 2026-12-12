import { lazy, Suspense, useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { AlertCircle, ArrowLeftRight, ArrowUpRight, CheckCircle2, Cloud, Download, FolderOpen, KeyRound, Lock, Play, Plus, QrCode, RefreshCw, ShieldCheck, Slash, Square, Upload, Wallet, XCircle } from "lucide-react";
import { PROOF_FRESHNESS_OPTS, SECURITY_PROFILE_META, VAULT_WALLET_KIND_META, dollarsToCents, firstStop, formatMicroUsd, formatRelativeTime, type AppStateSnapshot, type ChainBalanceSummaryDto, type CloudPrivacyTag, type EvaluatedPrivacyTaxonomyDto, type FirewallRulePatch, type MemoryDto, type NearAttestationResultDto, type PhalaCheckResultDto, type Phase3RuntimeStatusDto, type ProofFreshness, type ProviderCredentialsStatusDto, type ProviderDefinitionDto, type SecretsBrokerSnapshotDto, type SecurityProfile, type VaultExportResultDto, type VaultImportResultDto, type VaultInspectResultDto, type VaultWalletDto, type VaultWalletKind, type VeniceConnectionCheckDto, type VeniceCreditBalanceDto, type VenicePays } from "../types/cloak";
import type { Chat } from "../lib/chatHistory";
import { errText, formatBytes, formatInt, lastCheckText, memoryDetail, shortMiddle } from "../lib/format";
import { useAsyncAction, useKeyedAsync, usePolling } from "../lib/hooks";
import { cloakIpc, openVaultDialog, plural, saveVaultDialog } from "../lib/ipc";
import { deviceNoun, secretAccountLabel } from "../lib/platform";
import { BOUNDLESS_DEFAULT_MODEL, NEAR_CATALOG, NEAR_DEFAULT_MODEL, PHALA_DEFAULT_MODEL } from "../lib/models";
import { CLOUD_PROVIDER_GROUPS, CLOUD_PROVIDER_TABS, CLOUD_PROVIDER_URLS, allowedCloudTabsForProfile, resolveCloudTab, type CloudProviderTab } from "../lib/navigation";
import { CopySnippet, Disclosure, ExternalBrowserConfirmModal, Modal, SegmentedControl, StatusPill } from "../components/Controls";
import { AlertBanner, ConfirmActionBar, CopyButton, FormRow, KvList, MetricStrip, ProgressBar, SectionCard, ShowMoreFooter, SubtlePanel, ToggleRow } from "../components/primitives";
import { CloudSpendActivitySection } from "../components/CloudSpendActivitySection";
import { InlineTorBanner } from "../components/NetworkTrafficSigil";
import { OrbioSection } from "../components/OrbioSection";
import { PRIVACY_TAG_FALLBACK, PrivacyFactMatrix, ProviderPrivacyModes } from "../components/PrivacyFactMatrix";
import { CloudProviderLogo } from "../components/ProviderLogos";
import { ProviderApiKeyForm, SurplusProviderSection } from "../components/SurplusProviderSection";
import { OpenGradientSection } from "../components/OpenGradientSection";
import { VeniceAccountCreditSection } from "../components/VeniceAccountCreditSection";
import { WalletTermsGateCard, WalletTermsModal } from "../components/TermsGate";

const loadFunds = () => import("../components/FundsModals");
const BridgeModal = lazy(() => import("../components/BridgeModal").then((m) => ({ default: m.BridgeModal })));
const NearTracesModal = lazy(() => import("../components/NearTracesModal").then((m) => ({ default: m.NearTracesModal })));
const ArcTransfersModal = lazy(() => loadFunds().then((m) => ({ default: m.ArcTransfersModal })));
const PrivateKeyRevealModal = lazy(() => loadFunds().then((m) => ({ default: m.PrivateKeyRevealModal })));
const VeniceTopUpModal = lazy(() => loadFunds().then((m) => ({ default: m.VeniceTopUpModal })));
const WalletQrModal = lazy(() => loadFunds().then((m) => ({ default: m.WalletQrModal })));
const ZkApiFundsSection = lazy(() => loadFunds().then((m) => ({ default: m.ZkApiFundsSection })));

type CompatTab = "prime_inference" | "openrouter" | "engy" | "deepinfra" | "akashml" | "chutes";
const COMPAT_SUMMARIES: Record<CompatTab, string> = {
  prime_inference: "Prime Hosted vs Prime Gateway models are kept strictly separate. Local spend caps are enforced on-device.",
  openrouter: "Hard provider allowlist (allow_fallbacks: false), plugins disabled by default, zero attribution headers by default, honest ZDR/Safety Retention disclosure.",
  engy: "Independent ZDR, region, and TOPLOC proof toggles. Fails closed on 503; TOPLOC proofs are tagged unverified.",
  deepinfra: "Direct OpenAI-compatible serving host with no gateway intermediary.",
  akashml: "Direct AkashML host. Transient inputs with up to 30-day error-log exception; verification status: none.",
  chutes: "Standard HTTPS is strictly separated from Attested ML-KEM-768 E2EE (zero silent fallback to HTTPS).",
};
const isCompatTab = (tab: CloudProviderTab): tab is CompatTab => tab in COMPAT_SUMMARIES;
const keyPill = (has: boolean | undefined) => has ? <StatusPill tone="green" icon={<KeyRound aria-hidden="true" className="h-3 w-3" />}>Key saved</StatusPill> : <StatusPill tone="neutral">No key saved</StatusPill>;

const ProviderCard = ({ title, rail, summary, status, advancedOpen, onToggleAdvanced, advancedContent, children }: { title: string; rail: string; summary: string; status: ReactNode; advancedOpen: boolean; onToggleAdvanced: () => void; advancedContent: ReactNode; children?: ReactNode }) => (
  <section className="cloak-card p-5 space-y-3.5">
    <div className="flex flex-wrap items-start justify-between gap-2"><div className="min-w-0 flex-1"><h2 className="text-[15px] font-semibold tracking-tight break-words">{title}</h2><p className="text-[12px] text-muted break-words">{rail}</p></div>{status}</div>
    <p className="text-[12.5px] leading-relaxed text-sec">{summary}</p>{children}
    <Disclosure title="Advanced" open={advancedOpen} onToggle={onToggleAdvanced}>{advancedContent}</Disclosure>
  </section>
);
const DaemonToggleBtn = ({ running, busy, disabled, stopLabel, startLabel, onClick }: { running: boolean; busy: boolean; disabled: boolean; stopLabel: string; startLabel: string; onClick: () => void }) => <button type="button" disabled={disabled} onClick={onClick} className={`${running ? "cloak-btn-secondary" : "cloak-btn-primary"} inline-flex shrink-0 items-center gap-1.5`}>{running ? <><Square aria-hidden="true" className="h-3 w-3" />{busy ? "Stopping…" : stopLabel}</> : <><Play aria-hidden="true" className="h-3 w-3" />{busy ? "Starting…" : startLabel}</>}</button>;
const VaultPathRow = ({ id, label, value, placeholder, onChange, onBrowse }: { id: string; label: string; value: string; placeholder?: string; onChange: (v: string) => void; onBrowse: () => void }) => <FormRow label={label} htmlFor={id}><div className="flex gap-2"><input id={id} type="text" value={value} placeholder={placeholder} onChange={(e) => onChange(e.target.value)} className="cloak-input font-mono-cloak min-w-0 flex-1" /><button type="button" onClick={onBrowse} className="cloak-btn-secondary shrink-0 inline-flex items-center gap-1"><FolderOpen aria-hidden="true" className="h-3.5 w-3.5" />Browse…</button></div></FormRow>;
const DoneModalBody = ({ title, children, onClose }: { title: string; children?: ReactNode; onClose: () => void }) => <div className="space-y-4"><AlertBanner tone="ok" title={title}>{children}</AlertBanner><div className="flex justify-end"><button type="button" onClick={onClose} className="cloak-btn-primary">Done</button></div></div>;
const InlineSaveRow = ({ value, onChange, placeholder, btn, onSave }: { value: string; onChange: (v: string) => void; placeholder: string; btn: string; onSave: () => void }) => <div className="flex gap-2 items-center"><input value={value} onChange={(e) => onChange(e.target.value)} placeholder={placeholder} className="cloak-input min-w-0 flex-1" /><button type="button" className="cloak-btn-secondary shrink-0" onClick={onSave}>{btn}</button></div>;

function VaultModals({ modal, platform, initialKind, initialLabel, onClose, onCreated, onImported, onAnnounce }: {
  modal: "createWallet" | "exportVault" | "importVault"; platform: AppStateSnapshot["platform"]; initialKind: VaultWalletKind; initialLabel: string;
  onClose: () => void; onCreated: () => Promise<void>; onImported: (wallets: VaultWalletDto[]) => Promise<void>; onAnnounce: (msg: string) => void;
}) {
  const [nw, setNw] = useState({ kind: initialKind, label: initialLabel });
  const [exp, setExp] = useState<{ path: string; pass: string; confirm: string; res: VaultExportResultDto | null }>({ path: "regents-cloak-backup.cloakvault", pass: "", confirm: "", res: null });
  const [imp, setImp] = useState<{ path: string; pass: string; inspect: VaultInspectResultDto | null; res: VaultImportResultDto | null }>({ path: "", pass: "", inspect: null, res: null });
  const act = useAsyncAction(async (mode: "create" | "export" | "inspect" | "import") => {
    if (mode === "create") {
      if (!nw.label.trim()) throw new Error("Enter a label for this wallet.");
      const c = await cloakIpc.createLocalWallet(nw.kind, nw.label.trim()); await onCreated(); onClose(); onAnnounce(`Created ${c.label} (${VAULT_WALLET_KIND_META[c.kind].label})`);
    } else if (mode === "export") {
      if (exp.pass.length < 12) throw new Error("Passphrase must be at least 12 characters.");
      if (exp.pass !== exp.confirm) throw new Error("Passphrases do not match.");
      if (!exp.path.trim()) throw new Error("Choose where to save the backup.");
      const res = await cloakIpc.exportCloakvault(exp.pass, exp.path.trim()); setExp((x) => ({ ...x, pass: "", confirm: "", res })); onAnnounce(res.summary);
    } else {
      if (!imp.path.trim()) throw new Error("Choose a backup file.");
      if (!imp.pass) throw new Error("Enter the backup passphrase.");
      if (mode === "inspect") { setImp((x) => ({ ...x, res: null })); const inspect = await cloakIpc.inspectCloakvault(imp.path.trim(), imp.pass); setImp((x) => ({ ...x, inspect })); }
      else { const res = await cloakIpc.importCloakvault(imp.path.trim(), imp.pass); setImp((x) => ({ ...x, pass: "", res })); await onImported(res.wallets); onAnnounce(`Imported ${plural(res.importedCount, "wallet", "wallets")} (${plural(res.skippedDuplicates, "duplicate", "duplicates")} skipped)`); }
    }
  });
  if (modal === "createWallet") return (
    <Modal open title="New Wallet" subtitle={`Creates a new wallet, encrypted to ${secretAccountLabel(platform)} right away.`} onClose={onClose}>
      <form className="space-y-4" onSubmit={(e) => { e.preventDefault(); if (!act.busy) void act.run("create"); }}>
        <FormRow label="Network" htmlFor="wallet-kind-select"><select id="wallet-kind-select" value={nw.kind} onChange={(e) => setNw((w) => ({ ...w, kind: e.target.value as VaultWalletKind }))} className="cloak-input w-full">{(["venice", "surplus", "opengradient", "tempo", "arc"] as VaultWalletKind[]).map((k) => <option key={k} value={k}>{VAULT_WALLET_KIND_META[k].label} · {VAULT_WALLET_KIND_META[k].asset}</option>)}</select></FormRow>
        <FormRow label="Wallet label" htmlFor="wallet-label-input" error={act.error}><input id="wallet-label-input" type="text" data-autofocus value={nw.label} onChange={(e) => setNw((w) => ({ ...w, label: e.target.value }))} placeholder="e.g. Workstation Base Wallet" className="cloak-input w-full" /></FormRow>
        <ConfirmActionBar confirmLabel="Create Wallet" busyLabel="Creating…" busy={act.busy} submitType="submit" onCancel={onClose} />
      </form>
    </Modal>
  );
  if (modal === "exportVault") return (
    <Modal open title="Export Backup" subtitle="Opens in Regents Cloak on Mac, Windows, or Linux. Cloak cannot recover a forgotten passphrase." onClose={onClose}>
      {exp.res ? <DoneModalBody title={exp.res.summary} onClose={onClose}><p className="font-mono-cloak text-[11.5px] break-all">Path: {exp.res.path}</p><p className="font-mono-cloak text-[11.5px] text-sec">Fingerprint: {exp.res.sha256Prefix} · {plural(exp.res.entryCount, "wallet", "wallets")}</p></DoneModalBody> : (
        <form className="space-y-4" onSubmit={(e) => { e.preventDefault(); if (!act.busy) void act.run("export"); }}>
          <VaultPathRow id="export-vault-path" label="Destination file" value={exp.path} onChange={(path) => setExp((x) => ({ ...x, path }))} onBrowse={async () => { const c = await saveVaultDialog(); if (c) setExp((x) => ({ ...x, path: c })); }} />
          <FormRow label="Backup passphrase (minimum 12 characters)" htmlFor="export-vault-pass"><input id="export-vault-pass" type="password" autoComplete="new-password" value={exp.pass} onChange={(e) => setExp((x) => ({ ...x, pass: e.target.value }))} className="cloak-input w-full" /></FormRow>
          <FormRow label="Confirm passphrase" htmlFor="export-vault-pass-confirm" error={act.error}><input id="export-vault-pass-confirm" type="password" autoComplete="new-password" value={exp.confirm} onChange={(e) => setExp((x) => ({ ...x, confirm: e.target.value }))} className="cloak-input w-full" /></FormRow>
          <ConfirmActionBar confirmLabel="Export Backup" busyLabel="Encrypting…" busy={act.busy} submitType="submit" onCancel={onClose} />
        </form>
      )}
    </Modal>
  );
  return (
    <Modal open title="Import Backup" subtitle="Checked on this PC before any wallet is added." onClose={onClose}>
      {imp.res ? <DoneModalBody title={`Imported ${plural(imp.res.importedCount, "wallet", "wallets")} into Cloak.`} onClose={onClose}>{imp.res.skippedDuplicates > 0 && <p className="text-sec">Skipped {plural(imp.res.skippedDuplicates, "duplicate wallet", "duplicate wallets")} already present on this PC.</p>}</DoneModalBody> : (
        <div className="space-y-4">
          <form className="space-y-3.5" onSubmit={(e) => { e.preventDefault(); if (!act.busy) void act.run("inspect"); }}>
            <VaultPathRow id="import-vault-path" label="Backup file" value={imp.path} placeholder={platform === "linux" ? "/home/you/Downloads/regents-cloak-backup.cloakvault" : "C:\\Users\\you\\Downloads\\regents-cloak-backup.cloakvault"} onChange={(path) => setImp((x) => ({ ...x, path, inspect: null }))} onBrowse={async () => { const c = await openVaultDialog(); if (c) setImp((x) => ({ ...x, path: c, inspect: null, res: null })); }} />
            <FormRow label="Backup passphrase" htmlFor="import-vault-pass" error={act.error}><input id="import-vault-pass" type="password" autoComplete="current-password" value={imp.pass} onChange={(e) => setImp((x) => ({ ...x, pass: e.target.value, inspect: null }))} className="cloak-input w-full" /></FormRow>
            {!imp.inspect && <ConfirmActionBar confirmLabel="Inspect Backup" busyLabel="Decrypting…" busy={act.busy} submitType="submit" onCancel={onClose} />}
          </form>
          {imp.inspect && (
            <div className="rounded-[8px] border border-strong bg-subtle p-3.5 space-y-3">
              <div className="flex items-center justify-between text-[12px]"><span className="font-semibold">Backup checked · {plural(imp.inspect.entries.length, "wallet", "wallets")}</span><span className="text-muted">Exported {formatRelativeTime(imp.inspect.exportedAt)}</span></div>
              <ul className="space-y-1.5">{imp.inspect.entries.map((e) => <li key={`${e.kind}-${e.address}`} className="rounded-[6px] border border-hairline bg-card px-2.5 py-2 text-[12px]"><div className="flex items-center justify-between gap-2"><span className="min-w-0 font-semibold [overflow-wrap:anywhere]">{e.label}</span><StatusPill tone="neutral">{VAULT_WALLET_KIND_META[e.kind].label}</StatusPill></div><p className="font-mono-cloak text-[11px] truncate text-sec" title={e.address}>{shortMiddle(e.address, 10, 8)}</p></li>)}</ul>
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
  onUpdateRule, onSetVeniceAllTiers, onSetProofFreshness, onSelectProfile, onOpenGeneral, onOpenSecretsBroker, onOpenChat, onAnnounce,
}: {
  state: AppStateSnapshot; chats: Chat[]; phase3Status: Phase3RuntimeStatusDto | null; requestedTab?: { tab: CloudProviderTab; seq: number } | null;
  onStateUpdated: (next: AppStateSnapshot) => void; onPhase3StatusUpdated: (next: Phase3RuntimeStatusDto) => void; onCredentialsUpdated: (next: ProviderCredentialsStatusDto) => void;
  onUpdateRule: (patch: FirewallRulePatch) => Promise<void>; onSetVeniceAllTiers: (on: boolean) => Promise<void>; onSetProofFreshness: (freshness: ProofFreshness) => Promise<void>; onSelectProfile: (profile: SecurityProfile) => Promise<void>;
  onOpenGeneral: () => void; onOpenSecretsBroker?: () => void; onOpenChat: (chatId: string) => void; onAnnounce: (msg: string) => void;
}) {
  const [selectedTab, setSelectedTab] = useState<CloudProviderTab>(requestedTab?.tab ?? "wallets");
  useEffect(() => { if (requestedTab) setSelectedTab(requestedTab.tab); }, [requestedTab]);
  const [inspectOpen, setInspectOpen] = useState(false), [openAdv, setOpenAdv] = useState<Record<string, boolean>>({}), [walletLimit, setWalletLimit] = useState(50);
  const [creds, setCreds] = useState<ProviderCredentialsStatusDto | null>(null), [wallets, setWallets] = useState<VaultWalletDto[]>([]);
  const [balances, setBalances] = useState<ChainBalanceSummaryDto | null>(null), [balError, setBalError] = useState<string | null>(null), [veniceCredit, setVeniceCredit] = useState<VeniceCreditBalanceDto | null>(null);
  const [providerDefs, setProviderDefs] = useState<ProviderDefinitionDto[]>([]), [taxonomy, setTaxonomy] = useState<EvaluatedPrivacyTaxonomyDto | null>(null), [selectedTags, setSelectedTags] = useState<CloudPrivacyTag[]>([]), [compatNote, setCompatNote] = useState<string | null>(null), [pendingExternalUrl, setPendingExternalUrl] = useState<string | null>(null);
  const [primeTeamDraft, setPrimeTeamDraft] = useState(state.primeTeamId ?? ""), [orHostsDraft, setOrHostsDraft] = useState((state.openrouterAllowedHosts ?? []).join(", ")), [engyRegionsDraft, setEngyRegionsDraft] = useState((state.engyAllowedRegions ?? []).join(", "));
  const [modal, setModal] = useState<null | "bridge" | "arc" | "traces" | "terms" | "veniceTopUp" | "createWallet" | "exportVault" | "importVault">(null);
  const [createSeed, setCreateSeed] = useState<{ kind: VaultWalletKind; label: string }>({ kind: "venice", label: "" }), [veniceTopUpSeen, setVeniceTopUpSeen] = useState(false);
  const [qrTarget, setQrTarget] = useState<{ title: string; address: string; assetHint: string } | null>(null), [revealKeyWallet, setRevealKeyWallet] = useState<VaultWalletDto | null>(null);
  const [boundlessNote, setBoundlessNote] = useState<{ text: string; error: boolean } | null>(null), [phase3Error, setPhase3Error] = useState<string | null>(null), [memory, setMemory] = useState<MemoryDto | null>(null);
  const [nearModel, setNearModel] = useState(NEAR_DEFAULT_MODEL), [nearProof, setNearProof] = useState<NearAttestationResultDto | null>(null), [veniceCheck, setVeniceCheck] = useState<VeniceConnectionCheckDto | null>(null);
  const [brokerSnap, setBrokerSnap] = useState<SecretsBrokerSnapshotDto | null>(null);
  const brokerSeq = useRef(0);
  const brokerAct = useAsyncAction(async (action: "status" | "start_tunnel" | "stop_tunnel") => {
    const seq = ++brokerSeq.current;
    const next = await cloakIpc.secretsBrokerAction(action, action === "start_tunnel" ? { host: brokerSnap?.remoteHost } : {});
    if (seq === brokerSeq.current) setBrokerSnap(next);
  });
  const tunnel = brokerSnap?.tunnelState;
  const tunnelActive = tunnel?.state === "running" || tunnel?.state === "connecting" || tunnel?.state === "retrying";
  const [phalaModels, setPhalaModels] = useState<{ ids: string[]; error: string | null }>({ ids: [], error: null }), [phalaCheck, setPhalaCheck] = useState<PhalaCheckResultDto | null>(null);
  const [compatTest, setCompatTest] = useState<{ ok: boolean; text: string } | null>(null), [compatSaving, setCompatSaving] = useState(false), compatTestSeqRef = useRef(0);
  const fw = state.firewallSnapshot, profile = state.securityProfile, termsAccepted = state.walletTermsAccepted;
  const allowedTabs = allowedCloudTabsForProfile(profile), activeTab = resolveCloudTab(selectedTab, profile), daemonAct = useKeyedAsync();
  const balSeqRef = useRef(0), cloudSeqRef = useRef(0);

  const readBalances = useCallback(async () => { try { const b = await cloakIpc.getWalletBalances(); setBalError(null); return b; } catch (err) { setBalError(errText(err)); return null; } }, []);
  const refreshBalAct = useAsyncAction(async (): Promise<VeniceCreditBalanceDto | null> => {
    const canReadVenice = profile === "privateCloud" && (termsAccepted || Boolean(creds?.hasVeniceKey));
    if (!termsAccepted && !canReadVenice) return null;
    const seq = ++balSeqRef.current;
    const [next, vc] = await Promise.all([termsAccepted ? readBalances() : Promise.resolve(null), canReadVenice ? cloakIpc.getVeniceCreditBalance().catch(() => null) : Promise.resolve(null)]);
    if (balSeqRef.current !== seq) return null;
    if (next) setBalances(next); if (vc) setVeniceCredit(vc); return vc;
  });
  const refreshBalances = useCallback(async () => (await refreshBalAct.run()) ?? null, [refreshBalAct.run]);
  const refreshCloudState = useCallback(async () => {
    const seq = ++cloudSeqRef.current, balSeq = ++balSeqRef.current;
    const [status, list, bal, p3] = await Promise.all([cloakIpc.getProviderCredentialsStatus(), cloakIpc.listVaultWallets(), termsAccepted ? readBalances() : Promise.resolve(null), cloakIpc.getPhase3RuntimeStatus().catch(() => null)]);
    if (cloudSeqRef.current !== seq) return;
    const vc = profile === "privateCloud" && (termsAccepted || status.hasVeniceKey) ? await cloakIpc.getVeniceCreditBalance().catch(() => null) : null;
    if (cloudSeqRef.current !== seq) return;
    setCreds(status); onCredentialsUpdated(status); setWallets(list);
    if (balSeqRef.current === balSeq) { if (bal) setBalances(bal); if (vc) setVeniceCredit(vc); }
    if (p3) onPhase3StatusUpdated(p3);
  }, [onCredentialsUpdated, onPhase3StatusUpdated, readBalances, termsAccepted, profile]);
  useEffect(() => { void refreshCloudState(); }, [refreshCloudState, profile, termsAccepted]);
  useEffect(() => { void cloakIpc.listProviderDefinitions().then((list) => { if (Array.isArray(list)) setProviderDefs(list); }).catch(() => {}); }, []);
  useEffect(() => { void cloakIpc.getProviderPrivacyTaxonomy().then((t) => { if (t?.providers) setTaxonomy(t); }).catch(() => {}); }, [phase3Status?.torState, fw.tokenTor, fw.nearTor, state.orbioTor, state.primeTor, state.surplusRequireZdr, state.veniceAllTiers, state.openrouterRequireZdr, state.engyRequireZdr, state.primeShowGatewayModels, state.chutesE2eeEnabled]);
  useEffect(() => { if (activeTab === "wallets") void brokerAct.run("status"); }, [activeTab, profile, brokerAct.run]);
  usePolling(activeTab === "wallets" && tunnelActive && !brokerAct.busy && !brokerAct.error, 10_000, () => brokerAct.run("status"));
  useEffect(() => { setCompatNote(null); compatTestSeqRef.current += 1; setCompatTest(null); }, [activeTab]);

  const readMem = useCallback(() => { void cloakIpc.readMemory().then(setMemory, (e) => setPhase3Error(String(e))); }, []);
  useEffect(() => { if (activeTab === "zkapi") readMem(); }, [activeTab, readMem]);
  usePolling(activeTab === "zkapi", 3000, readMem);

  useEffect(() => {
    if (activeTab !== "phala" || profile !== "privateCloud") return;
    void cloakIpc.listProviderModels("phala").then((raw) => { const d = (raw as { data?: unknown } | null)?.data; setPhalaModels({ ids: Array.isArray(d) ? (d as Array<{ id?: unknown } | null>).flatMap((m) => typeof m?.id === "string" ? [m.id] : []) : [], error: null }); }, (err) => setPhalaModels({ ids: [], error: errText(err) }));
  }, [activeTab, profile, fw.tokenTor, phase3Status?.torState]);
  const phalaCheckAct = useAsyncAction(async () => { const r = await cloakIpc.verifyPhala(); setPhalaCheck(r); onAnnounce(r.summary); });
  const savePhalaKey = async (val: string | null) => { const next = await cloakIpc.setProviderApiKey("phala", val); setCreds(next); onCredentialsUpdated(next); onAnnounce(val ? "Phala key saved" : "Phala key cleared"); };
  const nearVerifyAct = useAsyncAction(async () => { const p = await cloakIpc.verifyNearTee(nearModel); setNearProof(p); onAnnounce(p.summary); });
  const veniceTestAct = useAsyncAction(async () => { const r = await cloakIpc.testVeniceConnection(); setVeniceCheck(r); onAnnounce(r.summary); });
  const boundlessAct = useAsyncAction(async (w: string, fn: () => Promise<string>) => { setBoundlessNote({ text: w, error: false }); const t = await fn(); setBoundlessNote({ text: t, error: false }); onAnnounce(t); await refreshBalances(); }, (text) => setBoundlessNote({ text, error: true }));
  const toggleAdv = (id: string) => setOpenAdv((p) => ({ ...p, [id]: !p[id] }));
  const toggleDaemon = (kind: "tor" | "vm") => void daemonAct.run(kind, async () => {
    const run = kind === "tor" ? phase3Status?.torState === "running" : phase3Status?.vmState === "running"; setPhase3Error(null);
    try {
      const next = kind === "tor" ? (run ? await cloakIpc.stopTorDaemon() : await cloakIpc.startTorDaemon()) : (run ? await cloakIpc.stopZkapiVm() : await cloakIpc.startZkapiVm());
      onPhase3StatusUpdated(next); onAnnounce(run ? (kind === "tor" ? "Tor stopped" : "Sealed VM stopped") : (kind === "tor" ? next.torSummary : next.vmSummary));
    } catch (err) { const r = await cloakIpc.getPhase3RuntimeStatus(); onPhase3StatusUpdated(r); if (!(kind === "tor" ? r.torStop : r.vmStop)) setPhase3Error(String(err)); }
  });
  const saveKey = async (kind: "near" | "venice", val: string | null) => {
    const u = kind === "near" ? await cloakIpc.setNearApiKey(val) : await cloakIpc.setVeniceApiKey(val);
    setCreds(u); onCredentialsUpdated(u); if (val === null) { if (kind === "near") setNearProof(null); else setVeniceCheck(null); }
    onAnnounce(`${val ? "Saved" : "Cleared"} ${kind === "near" ? "NEAR AI" : "Venice API"} key`);
  };
  const saveCompatKey = async (providerId: CompatTab, val: string | null) => {
    setCompatNote(null); compatTestSeqRef.current += 1; setCompatTest(null); setCompatSaving(true);
    try { const next = await cloakIpc.setProviderApiKey(providerId, val); setCreds(next); onCredentialsUpdated(next); onAnnounce(val ? "Provider key saved" : "Provider key cleared"); }
    finally { setCompatSaving(false); }
  };
  const compatTestAct = useAsyncAction(async (route: CompatTab) => {
    const seq = ++compatTestSeqRef.current, started = performance.now();
    setCompatTest(null);
    try {
      const raw = await cloakIpc.listProviderModels(route), ms = Math.max(1, Math.trunc(performance.now() - started)), list = (raw as { data?: unknown } | null)?.data;
      const text = `Connected · ${ms} ms${Array.isArray(list) ? ` · ${plural(list.length, "model", "models")}` : ""}`;
      if (compatTestSeqRef.current === seq) { setCompatTest({ ok: true, text }); onAnnounce(text); }
    } catch (err) { if (compatTestSeqRef.current === seq) setCompatTest({ ok: false, text: errText(err) }); }
  });
  const enableAllZdr = () => void cloakIpc.updateSettings({ openrouterRequireZdr: true, engyRequireZdr: true, surplusRequireZdr: true }).then((next) => { onStateUpdated(next); onAnnounce("ZDR required for OpenRouter, Engy, and Surplus"); }, (err) => onAnnounce(errText(err)));

  const someBalUnavailable = Boolean(balances && (balances.hasUnavailableChains || balances.chains.some((c) => c.unavailable))), allBalUnavailable = Boolean(balances && balances.chains.length > 0 && balances.chains.every((c) => c.unavailable));
  const totalHeadline = balances ? (allBalUnavailable ? "Total: Unknown" : `${balances.isEthOnly ? `Total: ${balances.totalEthText ?? "Unknown"}` : `Total: ${balances.totalFormattedUsd}`}${someBalUnavailable ? " (partial)" : ""}`) : (balError ? "Total: Unknown" : "Loading balances…");
  const secondaryEth = balances && !balances.isEthOnly && balances.totalEthText ? balances.totalEthText : null;
  const isLinux = state.platform === "linux", zkapiUnsupported = isLinux || phase3Status?.zkapiSupported === false, torRunning = phase3Status?.torState === "running", torBusy = daemonAct.isBusy("tor") || phase3Status?.torState === "bootstrapping";
  const sb = state.secretBacking ?? creds?.secretBacking ?? null;
  const cloudStop = phase3Status ? firstStop(phase3Status) : null, torStop = phase3Status?.torStop ?? null, vmStop = phase3Status?.vmStop ?? null, preflight = phase3Status?.hypervPreflight ?? null;
  const torWords = torStop ? `${torStop.title} ${torStop.remedy}` : (phase3Status?.torSummary ?? "Checking Tor status…");
  const vmWords = vmStop ? `${vmStop.title} ${vmStop.remedy}` : (phase3Status?.vmSummary ?? "Checking this PC…");
  const remediation = !isLinux && preflight && !preflight.ready && preflight.remediationPowershell
    ? ["To turn on Hyper-V and Virtual Machine Platform, run this in PowerShell as administrator:", preflight.remediationPowershell, "Hyper-V PowerShell command"] as const : null;
  const compatPill = (id: CompatTab) => creds?.configuredProviders?.includes(id) ? <StatusPill tone="green">Key saved</StatusPill> : <StatusPill tone="neutral">Not set</StatusPill>;
  const providerRowsByTab: Record<Exclude<CloudProviderTab, "wallets">, { title: string; rail: string; status: ReactNode }> = {
    zkapi: { title: "Anon Inference", rail: "Pays in ETH with unlinkable ZK proofs over Tor", status: zkapiUnsupported ? <StatusPill tone="amber">Unavailable</StatusPill> : phase3Status?.zkapiReady ? <StatusPill tone="green">Ready</StatusPill> : <StatusPill tone="neutral">{phase3Status?.vmState === "running" ? "VM running" : "Stopped"}</StatusPill> },
    boundless: { title: "Boundless", rail: "Pays per prompt in USDC.e on Tempo", status: creds?.senderSidecarAvailable ? <StatusPill tone="green">Ready</StatusPill> : <StatusPill tone="neutral">Unavailable</StatusPill> },
    surplus: { title: "Surplus", rail: creds?.hasSurplusKey && !wallets.some((w) => w.kind === "surplus") ? "Your Surplus API key" : "Discounted ZDR · Base USDC (x402) or API key", status: wallets.some((w) => w.kind === "surplus") ? <StatusPill tone="green">Wallet ready</StatusPill> : creds?.hasSurplusKey ? <StatusPill tone="green">Key saved</StatusPill> : <StatusPill tone="neutral">Not configured</StatusPill> },
    venice: { title: "Venice", rail: state.venicePays === "key" ? "Venice account — DIEM / USD credits" : "Pays in USDC on Base (x402)", status: state.venicePays === "key" ? (creds?.hasVeniceKey ? <StatusPill tone="green">Key saved</StatusPill> : <StatusPill tone="amber">Key missing</StatusPill>) : <StatusPill tone={veniceCredit?.walletCreditUsd ? "green" : "neutral"}>{veniceCredit?.walletCreditUsd != null ? `${dollarsToCents(veniceCredit.walletCreditUsd)} credit` : "Base USDC"}</StatusPill> },
    near: { title: "NEAR AI", rail: "Hardware-verified TEE · API key", status: creds?.hasNearKey ? <StatusPill tone="green">Key saved</StatusPill> : <StatusPill tone="amber">Key missing</StatusPill> },
    phala: { title: "Phala", rail: "Verified TEE · API key", status: keyPill(creds?.configuredProviders?.includes("phala")) },
    chutes: { title: "Chutes", rail: "Standard HTTPS · API key", status: compatPill("chutes") },
    orbio: { title: "Orbio", rail: "Attested Incognito · 737-Model Gateway · Tools & Infra (OAuth)", status: <StatusPill tone="neutral">OAuth Suite</StatusPill> },
    opengradient: { title: "OpenGradient", rail: "OHTTP Relay & Base $OPG x402", status: creds?.configuredProviders?.includes("opengradient_private") || wallets.some((w) => w.kind === "opengradient") ? <StatusPill tone="green">Configured</StatusPill> : <StatusPill tone="neutral">Not set</StatusPill> },
    prime_inference: { title: "Prime", rail: "Prime Hosted & Gateway · API key", status: compatPill("prime_inference") },
    openrouter: { title: "OpenRouter", rail: state.openrouterRequireZdr ? "ZDR pinned · API key" : "Multi-host router · API key", status: compatPill("openrouter") },
    engy: { title: "Engy", rail: (state.engyRequireZdr ?? true) ? "Certified ZDR · API key" : "Worker pool · API key", status: compatPill("engy") },
    deepinfra: { title: "DeepInfra", rail: "Direct OpenAI-compatible host · API key", status: compatPill("deepinfra") },
    akashml: { title: "AkashML", rail: "Direct AkashML host · API key", status: compatPill("akashml") },
  };
  const modesFor = (id: Exclude<CloudProviderTab, "wallets">) => taxonomy?.providers.find((p) => p.providerId === id)?.modes ?? [];
  const providerMatches = (id: Exclude<CloudProviderTab, "wallets">) => selectedTags.length === 0 || modesFor(id).some((m) => m.runnable && selectedTags.every((t) => m.enforcedTags.includes(t)));
  const displayModeFor = (id: Exclude<CloudProviderTab, "wallets">) => {
    const r = modesFor(id).filter((m) => m.runnable);
    return (selectedTags.length ? r.find((m) => selectedTags.every((t) => m.enforcedTags.includes(t))) : r[0]) ?? r[0] ?? null;
  };
  const toggleTagFilter = (t: CloudPrivacyTag) => setSelectedTags((prev) => (prev.includes(t) ? prev.filter((x) => x !== t) : [...prev, t]));
  const visibleProviderGroups = CLOUD_PROVIDER_GROUPS.map((g) => ({ ...g, providers: g.providers.filter((id) => allowedTabs.includes(id)) })).filter((g) => g.providers.length > 0);
  const galleryProviders = visibleProviderGroups.flatMap((g) => g.providers);
  const filteredGalleryProviders = galleryProviders.filter(providerMatches);
  const tabLabel = (id: CloudProviderTab) => CLOUD_PROVIDER_TABS.find((t) => t.id === id)?.label ?? id;
  const termsPrompt = <SubtlePanel className="flex flex-wrap items-center justify-between gap-3 p-3.5 text-[12.5px]"><span className="text-sec">Accept the Beta Wallet Terms in Overview to pay from a wallet.</span><button type="button" className="cloak-btn-primary shrink-0" onClick={() => setSelectedTab("wallets")}>Review Terms…</button></SubtlePanel>;
  const tokenTorToggle = <ToggleRow title="Route through Tor" description="Hides your IP from the cloud provider, but causes slower requests." disabled={profile !== "privateCloud"} checked={fw.tokenTor} onChange={(tokenTor) => void onUpdateRule({ tokenTor })} />;
  const anonNotice = (msg: string) => <SubtlePanel className="flex flex-wrap items-center justify-between gap-2 px-3.5 py-2.5 text-[12px] text-sec"><span>{msg}</span><button type="button" className="cloak-btn-secondary" onClick={onOpenGeneral}>Change…</button></SubtlePanel>;

  return (
    <div className="mx-auto max-w-[860px] space-y-4 pb-8">
      <header className="space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-2"><h1 className="text-[22px] font-semibold tracking-tight">Cloud AI</h1>{termsAccepted && profile !== "localOnly" && <button type="button" onClick={() => setModal("terms")} className="cloak-btn-secondary text-[12px]">Terms &amp; Privacy</button>}</div>
        {profile !== "localOnly" && (
          <div className="flex flex-wrap items-center gap-2" role="navigation" aria-label="Cloud AI section">
            <button type="button" onClick={() => setSelectedTab("wallets")} className={activeTab === "wallets" ? "cloak-btn-primary" : "cloak-btn-secondary"}>Overview</button>
            <select aria-label="Cloud AI provider" value={activeTab === "wallets" ? "" : activeTab} onChange={(e) => { if (e.target.value) setSelectedTab(e.target.value as CloudProviderTab); }} className={`cloak-input h-[31px] py-0 text-[12.5px] font-medium min-w-[175px] ${activeTab !== "wallets" ? "border-[var(--accent)]" : ""}`}>
              <option value="" disabled>Providers…</option>
              {visibleProviderGroups.map((g) => (
                <optgroup key={g.id} label={g.label}>{g.providers.map((id) => <option key={id} value={id}>{tabLabel(id)}</option>)}</optgroup>
              ))}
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
                        {profile === "privateCloud" && (<><button type="button" onClick={() => setModal("bridge")} className="cloak-btn-primary inline-flex items-center gap-1.5"><ArrowLeftRight aria-hidden="true" className="h-3.5 w-3.5" />Bridge…</button><button type="button" onClick={() => setModal("arc")} className="cloak-btn-secondary">Arc &amp; Gateway…</button></>)}
                        <button type="button" disabled={refreshBalAct.busy} onClick={() => void refreshBalances()} aria-label="Refresh wallet balances" title="Refresh balances" className="cloak-btn-secondary inline-flex h-[31px] w-[31px] items-center justify-center p-0"><RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${refreshBalAct.busy ? "animate-spin" : ""}`} /></button>
                      </div>
                    </div>
                    {balances?.chains.length ? <div className="divide-y divide-hairline border-t border-hairline">{balances.chains.map((c) => <div key={c.id} className="flex items-center justify-between gap-3 py-2.5"><div className="min-w-0 flex-1"><div className="flex flex-wrap items-baseline gap-2"><span className="min-w-0 text-[13.5px] font-medium [overflow-wrap:anywhere]">{c.name}</span><span className="text-[12px] text-muted">{c.assetLabel}</span></div>{(c.error || c.detailText) && <p className={`mt-0.5 min-w-0 text-[11.5px] tabular-nums [overflow-wrap:anywhere] ${c.unavailable ? "text-warn" : "text-sec"}`}>{c.error ?? c.detailText}</p>}</div><span className={`shrink-0 text-[13.5px] tabular-nums ${c.unavailable ? "font-medium text-warn" : c.hasBalance ? "font-semibold text-ink" : "font-normal text-muted"}`}>{c.unavailable ? "Unknown" : c.amountText}</span></div>)}</div> : null}
                    {(balError || someBalUnavailable) && <p role="alert" className="text-[12px] text-warn">{balError ? `Couldn't read wallet balances (${balError}).` : "One or more chain balances couldn't be read — totals may be incomplete."}</p>}
                    <p className="flex min-h-[18px] items-center gap-1.5 text-[12px] text-warn">{balances?.isLowBalance ? <><AlertCircle aria-hidden="true" className="h-3.5 w-3.5 shrink-0" /><span>Running low. Add $5 to $20 to the wallet your chats use.</span></> : balances?.exceedsBetaGuidance ? <><ShieldCheck aria-hidden="true" className="h-3.5 w-3.5 shrink-0" /><span>Beta: keep wallet balances small ($5 to $20) and keep an encrypted wallet backup.</span></> : null}</p>
                  </section>
                  {profile === "privateCloud" && state.venicePays === "key" && creds?.hasVeniceKey && <section className="cloak-card p-4"><VeniceAccountCreditSection hasVeniceKey canReachCloud credit={veniceCredit} refreshing={refreshBalAct.busy} onRefresh={() => void refreshBalances()} /></section>}
                  <SectionCard headingId="providers-gallery-heading" title={`Cloud Providers (${selectedTags.length ? `${filteredGalleryProviders.length} of ${galleryProviders.length}` : galleryProviders.length})`} className="p-5 space-y-3"
                    actions={selectedTags.length > 0 ? <button type="button" onClick={() => setSelectedTags([])} className="cloak-btn-secondary text-[11.5px]">Clear filters</button> : undefined}>
                    <div className="flex flex-wrap items-center gap-1.5" role="group" aria-label="Filter by privacy property">
                      <span className="text-[11.5px] font-medium text-muted mr-1">Filter by type</span>
                      {(taxonomy?.tags ?? Object.values(PRIVACY_TAG_FALLBACK)).map((tag) => { const on = selectedTags.includes(tag.id); return (
                        <button key={tag.id} type="button" aria-pressed={on} title={tag.tooltip} onClick={() => toggleTagFilter(tag.id)} className="inline-flex items-center gap-1.5 rounded-[7px] border px-2 py-1 text-[11.5px] font-medium transition-colors cursor-pointer" style={{ backgroundColor: on ? `${tag.darkHex}24` : undefined, borderColor: on ? `${tag.darkHex}80` : "var(--hairline)", color: on ? "var(--ink)" : "var(--sec)" }}><span aria-hidden="true" className="h-1.5 w-3 rounded-full" style={{ backgroundColor: tag.darkHex }} />{tag.label}</button>); })}
                    </div>
                    {selectedTags.includes("anonNet") && !torRunning && <InlineTorBanner message="Tor is stopped — start Tor to include Tor-routed providers under Anon Net." running={torRunning} starting={torBusy} onStart={() => toggleDaemon("tor")} />}
                    {selectedTags.includes("zdr") && profile === "privateCloud" && (!state.openrouterRequireZdr || !(state.engyRequireZdr ?? true) || !(state.surplusRequireZdr ?? true)) && <SubtlePanel className="flex flex-wrap items-center justify-between gap-2 p-3 text-[12px] text-sec"><span>ZDR enforcement is off for some providers (OpenRouter, Engy, or Surplus).</span><button type="button" onClick={enableAllZdr} className="cloak-btn-primary shrink-0">Enable ZDR</button></SubtlePanel>}
                    {filteredGalleryProviders.length === 0 ? (
                      <SubtlePanel className="flex flex-wrap items-center justify-between gap-2 p-3 text-[12px] text-sec"><span>{profile === "privateCloud" ? "No provider has a single runnable mode enforcing all selected properties." : `No provider matches these tags under ${SECURITY_PROFILE_META[profile].title}. Switch to ${SECURITY_PROFILE_META.privateCloud.title} or clear filters.`}</span><div className="flex flex-wrap items-center gap-2">{profile !== "privateCloud" && <button type="button" onClick={() => void onSelectProfile("privateCloud")} className="cloak-btn-primary">Switch to {SECURITY_PROFILE_META.privateCloud.title}</button>}<button type="button" onClick={() => setSelectedTags([])} className="cloak-btn-secondary">Show All</button></div></SubtlePanel>
                    ) : (
                      <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-2.5">{filteredGalleryProviders.map((tab) => {
                        const r = providerRowsByTab[tab], siteUrl = CLOUD_PROVIDER_URLS[tab], dm = displayModeFor(tab), tags = dm?.enforcedTags ?? ["standard" as CloudPrivacyTag];
                        return (
                          <div key={tab} onClick={() => setSelectedTab(tab)} className="group flex flex-col justify-between gap-2 rounded-[11px] border border-hairline bg-subtle/60 p-3 min-h-[138px] cursor-pointer transition-colors hover:border-[var(--accent)] hover:bg-hover/70">
                            <div className="flex items-start justify-between gap-2"><span className="inline-flex h-8 w-8 shrink-0 items-center justify-center rounded-[8px] border border-hairline bg-card text-ink"><CloudProviderLogo id={tab} /></span>
                              <div className="flex items-center gap-1 pt-1">{tags.map((t) => { const m = PRIVACY_TAG_FALLBACK[t]; return <span key={t} title={`${m.label}${dm ? ` (${dm.label})` : ""}: ${m.tooltip}`} aria-label={m.label} className="h-[5px] w-3 rounded-full" style={{ backgroundColor: m.darkHex, opacity: selectedTags.length > 0 && !selectedTags.includes(t) ? 0.25 : 0.95 }} />; })}</div>
                            </div>
                            <div className="min-w-0 space-y-0.5"><p className="text-[13px] font-semibold truncate">{r.title}</p>
                              <p className="text-[11px] text-sec line-clamp-2 group-hover:hidden">{selectedTags.length > 0 && dm && modesFor(tab).filter((x) => x.runnable).length > 1 ? `Via ${dm.label}` : r.rail}</p>
                              <div className="hidden group-hover:block pt-0.5"><button type="button" onClick={(e) => { e.stopPropagation(); setSelectedTab(tab); }} className="cloak-btn-primary text-[11px] py-0.5 px-2">Configure…</button></div>
                            </div>
                            <div className="flex items-center justify-end gap-1.5 pt-1">{r.status}<button type="button" onClick={(e) => { e.stopPropagation(); setPendingExternalUrl(siteUrl); }} aria-label={`Open ${r.title} website`} title={`Open ${siteUrl} in default browser…`} className="inline-flex h-6 w-6 items-center justify-center rounded-[6px] border border-hairline bg-card text-sec hover:border-[var(--accent)] hover:text-ink cursor-pointer"><ArrowUpRight aria-hidden="true" className="h-3 w-3" /></button></div>
                          </div>);
                      })}</div>
                    )}
                  </SectionCard>
                  {onOpenSecretsBroker && (
                    <SectionCard headingId="remote-cloud-credentials-heading" title="Remote Cloud Host Credentials" className="p-5">
                      <div className="flex flex-wrap items-center justify-between gap-3">
                        <div className="flex min-w-0 flex-1 items-start gap-2.5">
                          <span aria-hidden="true" className="mt-0.5 inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-[7px] border border-hairline bg-subtle text-ink"><KeyRound className="h-3.5 w-3.5" /></span>
                          <div className="min-w-0 space-y-0.5">
                            <div className="flex flex-wrap items-center gap-1.5">
                              <span className="text-[13px] font-medium">Secrets &amp; SSH Broker</span>
                              <StatusPill tone={tunnel?.state === "running" ? "neutral" : tunnelActive || tunnel?.state === "error" ? "amber" : brokerSnap?.isRunning ? "green" : "neutral"}>
                                {tunnel?.state === "running" ? "SSH running" : tunnel?.state === "connecting" ? "Connecting…" : tunnel?.state === "retrying" ? "Reconnecting…" : tunnel?.state === "error" ? "Tunnel error" : brokerSnap?.isRunning ? "Local Ready" : brokerSnap ? "Stopped" : brokerAct.busy ? "Checking…" : "Unavailable"}
                              </StatusPill>
                            </div>
                            {brokerAct.error && <p role="alert" className="text-[12px] text-err">{brokerAct.error}</p>}
                            <p className="text-[12px] text-sec">{state.platform === "windows" ? "Windows Hello" : "Linux Polkit"} approval for 1Password secrets &amp; hostbound SSH keys on remote Linux cloud VMs or local agents (credited to nearai/op-broker, MIT).</p>
                          </div>
                        </div>
                        <div className="flex shrink-0 flex-wrap items-center gap-1.5">
                          {tunnelActive ? (
                            <button type="button" disabled={brokerAct.busy} onClick={() => void brokerAct.run("stop_tunnel")} className="cloak-btn-secondary">Stop Tunnel</button>
                          ) : brokerSnap?.remoteHost.trim() ? (
                            <button type="button" disabled={brokerAct.busy} onClick={() => void brokerAct.run("start_tunnel")} className="cloak-btn-secondary">Start Tunnel</button>
                          ) : null}
                          <button type="button" onClick={onOpenSecretsBroker} className="cloak-btn-secondary">Manage…</button>
                        </div>
                      </div>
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
                      {!wallets.length ? <SubtlePanel className="p-4 text-[12.5px] text-sec">No wallets yet. Create one, or import a backup from Regents Cloak on Mac, Windows, or Linux.</SubtlePanel> : (
                        <div>
                          <div className="cloak-subtle divide-y divide-hairline">{wallets.slice(0, walletLimit).map((w) => { const m = VAULT_WALLET_KIND_META[w.kind]; return (
                            <div key={w.id} className="flex flex-wrap items-center justify-between gap-3 px-3.5 py-2.5">
                              <div className="min-w-0 flex-1 space-y-0.5"><div className="flex flex-wrap items-center gap-2"><Wallet aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-muted" /><span className="min-w-0 text-[13px] font-semibold [overflow-wrap:anywhere]">{w.label}</span><StatusPill tone="neutral">{m.label}</StatusPill><span className="text-[11.5px] text-muted">{m.asset}</span></div><p className="font-mono-cloak text-[12px] truncate text-sec" title={w.address}>{shortMiddle(w.address, 10, 8)}</p></div>
                              <div className="flex shrink-0 flex-wrap items-center gap-1.5"><span className="text-[11px] text-muted">{formatRelativeTime(w.createdAt)}</span><button type="button" onClick={() => setQrTarget({ title: w.label, address: w.address, assetHint: m.asset })} aria-label={`Show QR code for ${w.label}`} title="Show QR code" className="cloak-btn-secondary inline-flex items-center gap-1"><QrCode aria-hidden="true" className="h-3.5 w-3.5" />QR</button><CopyButton value={w.address} ariaLabel={`Copy address for ${w.label}`} announceMsg={`Copied ${w.label} address`} onAnnounce={onAnnounce} />{termsAccepted && <button type="button" onClick={() => setRevealKeyWallet(w)} aria-label={`Export private key for ${w.label}`} className="cloak-btn-secondary">Export Key…</button>}</div>
                            </div>
                          ); })}</div>
                          <ShowMoreFooter shown={Math.min(walletLimit, wallets.length)} total={wallets.length} onMore={() => setWalletLimit((n) => n + 50)} />
                        </div>
                      )}
                    </SectionCard>
                  </Disclosure>
                  <CloudSpendActivitySection recentReceipts={state.spendSnapshot.recentReceipts} onAnnounce={onAnnounce} />
                  {profile === "anonCloud" && anonNotice("Boundless, NEAR AI, Surplus, and Venice are hidden under zkAPI only.")}
                </>
              )}
            </div>
          )}

          {activeTab === "near" && (
            <ProviderCard title="NEAR AI" rail="NEAR AI Cloud API key · hardware TEE" summary="Cloak verifies the model key before encrypting the complete request. It accepts only an authenticated reply."
              status={<div className="flex flex-wrap items-center gap-1.5">{keyPill(creds?.hasNearKey)}<StatusPill tone={creds?.nearSidecarAvailable ? "green" : "amber"} icon={<ShieldCheck aria-hidden="true" className="h-3 w-3" />}>{creds?.nearSidecarAvailable ? "Helper ready" : "Helper missing"}</StatusPill></div>}
              advancedOpen={Boolean(openAdv.near)} onToggleAdvanced={() => toggleAdv("near")}
              advancedContent={<div className="space-y-3">
                {creds?.nearSidecarPath && <p className="font-mono-cloak text-[11.5px] min-w-0 truncate text-muted" title={creds.nearSidecarPath}>Helper: {creds.nearSidecarPath}</p>}
                <ToggleRow title="Tor for NEAR AI" description={`Hides your IP from NEAR and Intel attestation servers (${creds?.torSocksAvailable ? "Tor ready" : "needs Tor"}).`} disabled={profile !== "privateCloud"} checked={fw.nearTor} onChange={(nearTor) => void onUpdateRule({ nearTor })} />
                <ToggleRow title="Require NEAR response signature" description="Blocks NEAR replies that arrive unsigned. Replies with a bad signature are always blocked." disabled={profile !== "privateCloud"} checked={fw.nearRequireSignature} onChange={(nearRequireSignature) => void onUpdateRule({ nearRequireSignature })} />
                <div className="flex flex-wrap items-center justify-between gap-3"><div className="min-w-0"><label htmlFor="near-proof-freshness" className="text-[12.5px] font-medium block">Hardware check</label><p className="text-[11.5px] text-sec">How long a passed check counts before NEAR is checked again.</p></div><select id="near-proof-freshness" value={state.proofFreshness} disabled={profile !== "privateCloud"} onChange={(e) => void onSetProofFreshness(e.target.value as ProofFreshness)} className="cloak-input min-w-[150px]">{PROOF_FRESHNESS_OPTS.map(({ value, label }) => <option key={value} value={value}>{label}</option>)}</select></div>
              </div>}>
              <ProviderApiKeyForm id="near-api-key-input" label="NEAR AI API key" hasKey={Boolean(creds?.hasNearKey)} onSave={(k) => saveKey("near", k)} onClear={() => saveKey("near", null)} />
              {profile === "privateCloud" && fw.nearTor && <InlineTorBanner message="Tor for NEAR AI is enabled, but Tor is currently stopped." running={torRunning} starting={torBusy} onStart={() => toggleDaemon("tor")} />}
              <div className="flex flex-wrap items-center justify-between gap-2 border-t border-hairline pt-2">
                <div className="flex flex-wrap items-center gap-2"><label htmlFor="near-attest-model" className="text-[12px] text-sec">Model</label><select id="near-attest-model" value={nearModel} onChange={(e) => setNearModel(e.target.value)} className="cloak-input py-1 text-[12px]">{NEAR_CATALOG.map((m) => <option key={m.id} value={m.id}>{m.name}</option>)}</select></div>
                <div className="flex items-center gap-2"><button type="button" onClick={() => setModal("traces")} className="cloak-btn-secondary">Traces &amp; Usage…</button><button type="button" disabled={nearVerifyAct.busy || profile !== "privateCloud"} className="cloak-btn-secondary inline-flex items-center gap-1.5" onClick={() => void nearVerifyAct.run()}><RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${nearVerifyAct.busy ? "animate-spin" : ""}`} />{nearVerifyAct.busy ? "Verifying…" : "Verify Now"}</button></div>
              </div>
              {nearVerifyAct.error && <p role="alert" className="text-[12px] text-err">{nearVerifyAct.error}</p>}
              {nearProof && <div className={`rounded-[8px] p-3.5 space-y-2.5 text-[12px] ${nearProof.ok ? "cloak-tone-ok" : "cloak-tone-warn"}`}><div className="flex flex-wrap items-center justify-between gap-2"><span className="font-semibold">{nearProof.summary}</span>{nearProof.hybridPqc && <StatusPill tone="green" icon={<ShieldCheck aria-hidden="true" className="h-3 w-3" />}>{nearProof.tlsKeyExchange ?? "X25519MLKEM768"} · Quantum-resistant</StatusPill>}</div><MetricStrip cols="grid-cols-2 sm:grid-cols-4" items={[{ label: "Verified servers", value: formatInt(nearProof.modelServers) }, { label: "Verified GPUs", value: formatInt(nearProof.gpus) }, { label: "Model key", value: nearProof.modelKeyFingerprint ?? "Unavailable", mono: true }, { label: "Connection", value: [nearProof.tlsProtocol, nearProof.tlsKeyExchange].filter(Boolean).join(" · ") || "Verified", mono: true }]} /></div>}
            </ProviderCard>
          )}

          {activeTab === "phala" && (() => {
            const hasKey = Boolean(creds?.configuredProviders?.includes("phala")), model = state.chatModels.phala ?? PHALA_DEFAULT_MODEL, proof = phalaCheck?.proof ?? null;
            return (
              <ProviderCard title="Phala" rail="Verified TEE · zero retention · API key" summary="Cloak checks Phala's gateway hardware before sending, and shows a reply only with Phala's signed receipt."
                status={keyPill(hasKey)} advancedOpen={Boolean(openAdv.phala)} onToggleAdvanced={() => toggleAdv("phala")}
                advancedContent={<div className="space-y-3">
                  {creds?.nearSidecarPath && <p className="font-mono-cloak text-[11.5px] min-w-0 truncate text-muted" title={creds.nearSidecarPath}>Helper: {creds.nearSidecarPath}</p>}
                  {proof ? <KvList className="space-y-0.5 text-[11.5px]" rows={[{ label: "App", value: shortMiddle(proof.appId, 10, 8), mono: true }, { label: "Source", value: proof.repoUrl, mono: true }, { label: "Connection", value: [proof.tlsProtocol, proof.tlsKeyExchange].filter(Boolean).join(" · ") || "Verified", mono: true }]} /> : <p className="text-[12px] text-sec">Check Phala to see its proof.</p>}
                </div>}>
                <ProviderApiKeyForm id="phala-api-key-input" label="Phala API key" hasKey={hasKey} onSave={(k) => savePhalaKey(k)} onClear={() => savePhalaKey(null)} />
                <p className="text-[12px] text-sec">Get a key at <button type="button" onClick={() => setPendingExternalUrl("https://cloud.phala.com")} className="text-info hover:underline cursor-pointer">cloud.phala.com</button>.</p>
                {profile === "privateCloud" && fw.tokenTor && <InlineTorBanner message="Tor routing is enabled for Phala, but Tor is currently stopped." running={torRunning} starting={torBusy} onStart={() => toggleDaemon("tor")} />}
                <div className="flex flex-wrap items-center justify-between gap-2 border-t border-hairline pt-2 text-[12px]"><span className="text-sec">Tor</span><StatusPill tone={fw.tokenTor ? "green" : "neutral"}>{fw.tokenTor ? "On" : "Off"}</StatusPill></div>
                <div className="flex flex-wrap items-center justify-between gap-2 border-t border-hairline pt-2">
                  <div className="flex flex-wrap items-center gap-2"><label htmlFor="phala-model" className="text-[12px] text-sec">Model</label><select id="phala-model" value={model} disabled={profile !== "privateCloud"} onChange={(e) => void cloakIpc.setChatModel("phala", e.target.value).then(onStateUpdated, (err) => onAnnounce(errText(err)))} className="cloak-input py-1 text-[12px] max-w-[260px]">{[...new Set([model, ...phalaModels.ids])].map((id) => <option key={id} value={id}>{id}</option>)}</select></div>
                  <div className="flex flex-wrap items-center gap-2">{phalaCheck ? (phalaCheck.ok ? <StatusPill tone="green" icon={<ShieldCheck aria-hidden="true" className="h-3 w-3" />}>Verified</StatusPill> : <StatusPill tone="red">Failed</StatusPill>) : <StatusPill tone="neutral">Not checked</StatusPill>}{proof && <span className="font-mono-cloak text-[11.5px] text-sec" title={proof.repoCommit}>{proof.repoCommit.slice(0, 7)}</span>}<button type="button" disabled={phalaCheckAct.busy || profile !== "privateCloud"} className="cloak-btn-secondary inline-flex items-center gap-1.5" onClick={() => void phalaCheckAct.run()}><RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${phalaCheckAct.busy ? "animate-spin" : ""}`} />{phalaCheckAct.busy ? "Checking…" : "Check"}</button></div>
                </div>
                {(phalaCheckAct.error || (phalaCheck && !phalaCheck.ok) || phalaModels.error) && <p role="alert" className="text-[12px] text-warn [overflow-wrap:anywhere]">{phalaCheckAct.error ?? (phalaCheck && !phalaCheck.ok ? phalaCheck.summary : phalaModels.error)}</p>}
                <p className="text-[11.5px] text-muted">Phala's hardware check proves the gateway and its public code, not the model.</p>
              </ProviderCard>
            );
          })()}

          {activeTab === "boundless" && (
            <ProviderCard title="Boundless" rail="Tempo USDC.e · pay per prompt" summary="Pays per prompt in USDC.e on Tempo, with gas paid in USDC.e too. Cloak builds each payment on this PC and signs only those payments."
              status={creds?.senderSidecarAvailable ? <StatusPill tone="green" icon={<CheckCircle2 aria-hidden="true" className="h-3 w-3" />}>Ready</StatusPill> : <StatusPill tone="neutral">Unavailable</StatusPill>}
              advancedOpen={Boolean(openAdv.boundless)} onToggleAdvanced={() => toggleAdv("boundless")}
              advancedContent={<div className="space-y-3">{tokenTorToggle}<ToggleRow bordered title="Boundless attribution" description="Off by default. Tells Boundless your requests come from Cloak. Never sent to other providers, and always off under Local PC only and zkAPI only." disabled={profile !== "privateCloud"} checked={fw.boundlessAttribution} onChange={(boundlessAttribution) => void onUpdateRule({ boundlessAttribution })} /></div>}>
              {profile === "privateCloud" && fw.tokenTor && <InlineTorBanner message="Tor routing is enabled for Boundless, but Tor is currently stopped." running={torRunning} starting={torBusy} onStart={() => toggleDaemon("tor")} />}
              {!termsAccepted ? termsPrompt : (
                <div className="space-y-2">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <p className="text-[12px] text-sec">Close refunds what is unspent. Withdraw works without Boundless: it asks the network to close the deposit, then returns it 15 minutes later.</p>
                    <div className="flex items-center gap-1.5">
                      <button type="button" disabled={boundlessAct.busy} title="Refunds what's unspent." className="cloak-btn-secondary" onClick={() => void boundlessAct.run("Closing…", async () => { await cloakIpc.closeBoundlessChannel(state.chatModels.tempo ?? BOUNDLESS_DEFAULT_MODEL); return "Deposit closed. What was unspent went back to the wallet."; })}>Close Deposit</button>
                      <button type="button" disabled={boundlessAct.busy} title="Asks the network to close the deposit, then returns it 15 minutes later." className="cloak-btn-secondary" onClick={() => void boundlessAct.run("Submitting…", async () => (await cloakIpc.withdrawBoundlessChannel()).step === "requested" ? "Close requested. Press Withdraw again in 15 minutes to take the deposit back." : "Deposit returned to the wallet.")}>Withdraw</button>
                    </div>
                  </div>
                  <p role="status" aria-live="polite" className={`min-h-8 text-[12px] leading-4 ${boundlessNote?.error ? "text-err" : "text-sec"}`}>{boundlessNote?.text}</p>
                </div>
              )}
            </ProviderCard>
          )}

          {activeTab === "venice" && (
            <ProviderCard title="Venice" rail={state.venicePays === "key" ? "Venice account (DIEM / USD credits) · Private ZDR" : "Base USDC (x402 prepaid) · Private ZDR"} summary="Contract-enforced zero data retention on Private/TEE models. Cloak does not verify Venice TEE quotes yet."
              status={<div className="flex flex-wrap items-center gap-1.5">{keyPill(creds?.hasVeniceKey)}<StatusPill tone="green" icon={<Cloud aria-hidden="true" className="h-3 w-3" />}>{fw.tokenTor ? "Tor on" : "Tor off"}</StatusPill></div>}
              advancedOpen={Boolean(openAdv.venice)} onToggleAdvanced={() => toggleAdv("venice")}
              advancedContent={<div className="space-y-3">{tokenTorToggle}<ToggleRow bordered title="All tiers" description="Adds Anonymous models. The company that runs each one can read your messages and may keep them." disabled={profile !== "privateCloud"} checked={state.veniceAllTiers} onChange={(on) => void onSetVeniceAllTiers(on)} /></div>}>
              <div className="flex flex-wrap items-center justify-between gap-3"><p className="text-[12.5px] font-medium">Pay with</p><div className="w-[320px] max-w-full"><SegmentedControl<VenicePays> ariaLabel="Pay with" value={state.venicePays} onChange={(pays) => void cloakIpc.updateSettings({ venicePays: pays }).then((next) => { onStateUpdated(next); onAnnounce(pays === "wallet" ? "New Venice chats pay from the wallet" : "New Venice chats use your key"); })} options={[{ value: "wallet", label: "Base USDC (x402)" }, { value: "key", label: "Venice Account (DIEM)" }]} /></div></div>
              {profile === "privateCloud" && fw.tokenTor && <InlineTorBanner message="Tor routing is enabled for Venice, but Tor is currently stopped." running={torRunning} starting={torBusy} onStart={() => toggleDaemon("tor")} />}
              <ProviderApiKeyForm id="venice-api-key-input" label="Venice API key" hasKey={Boolean(creds?.hasVeniceKey)} onSave={(k) => saveKey("venice", k)} onClear={() => saveKey("venice", null)}
                extra={<button type="button" disabled={veniceTestAct.busy || profile !== "privateCloud"} className="cloak-btn-secondary inline-flex items-center gap-1.5" onClick={() => void veniceTestAct.run()}><RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${veniceTestAct.busy ? "animate-spin" : ""}`} />{veniceTestAct.busy ? "Testing…" : "Test Key"}</button>} />
              <VeniceAccountCreditSection hasVeniceKey={Boolean(creds?.hasVeniceKey)} canReachCloud={profile === "privateCloud"} credit={veniceCredit} refreshing={refreshBalAct.busy} onRefresh={() => void refreshBalances()} />
              {termsAccepted ? <div className="flex flex-wrap items-center justify-between gap-2 border-t border-hairline pt-2 text-[12px]"><div className="flex flex-wrap items-center gap-2 tabular-nums"><span className="text-sec">Venice x402 wallet credit (Base USDC):</span><span className="font-semibold">{veniceCredit?.walletCreditUsd != null ? dollarsToCents(veniceCredit.walletCreditUsd) : (veniceCredit?.walletCreditStop ?? "Not read")}</span>{veniceCredit?.walletBaseUsdcMicro != null && <span className="text-muted">· Base USDC: {formatMicroUsd(veniceCredit.walletBaseUsdcMicro)}</span>}</div><button type="button" onClick={() => { setVeniceTopUpSeen(true); setModal("veniceTopUp"); }} className="cloak-btn-secondary">Top Up…</button></div> : termsPrompt}
              {veniceTestAct.error && <p role="alert" className="text-[12px] text-err">{veniceTestAct.error}</p>}
              {veniceCheck && <div className={`rounded-[8px] p-3 space-y-2 text-[12px] ${veniceCheck.ok ? "cloak-tone-ok" : "cloak-tone-warn"}`}><div className="flex flex-wrap items-center justify-between gap-2"><span className="font-semibold">{veniceCheck.summary}</span><div className="flex items-center gap-2 tabular-nums"><StatusPill tone={veniceCheck.viaTor ? "green" : "neutral"}>{veniceCheck.viaTor ? "Tor on" : "Tor off"}</StatusPill>{veniceCheck.ok && <span className="text-sec">{plural(veniceCheck.modelCount, "model", "models")} · {formatInt(veniceCheck.latencyMs)}ms</span>}</div></div>{veniceCheck.sampleModels.length > 0 && <div className="flex flex-wrap gap-1.5">{veniceCheck.sampleModels.map((m) => <code key={m} className="font-mono-cloak rounded border border-hairline bg-card px-2 py-0.5 text-[11px]">{m}</code>)}</div>}</div>}
              <ProviderPrivacyModes modes={modesFor("venice")} />
            </ProviderCard>
          )}

          {activeTab === "surplus" && (
            <div className="space-y-4">
              {profile === "privateCloud" && fw.tokenTor && <InlineTorBanner message="Tor routing is enabled for Surplus, but Tor is currently stopped." running={torRunning} starting={torBusy} onStart={() => toggleDaemon("tor")} />}
              <SurplusProviderSection state={state} creds={creds} surplusWallet={wallets.find((w) => w.kind === "surplus") ?? null} canReachCloud={profile === "privateCloud"} onStateUpdated={onStateUpdated} onCredentialsUpdated={(u) => { setCreds(u); onCredentialsUpdated(u); }}
                onCreateSurplusWallet={() => { setCreateSeed({ kind: "surplus", label: "Surplus Base Wallet" }); setModal("createWallet"); }} onShowWalletQr={(w) => setQrTarget({ title: w.label, address: w.address, assetHint: VAULT_WALLET_KIND_META[w.kind].asset })} onRevealWalletKey={setRevealKeyWallet} onAnnounce={onAnnounce} />
              <Disclosure title={`Connection · ${fw.tokenTor ? "Tor" : "Direct"}`} open={Boolean(openAdv.surplus)} onToggle={() => toggleAdv("surplus")}><ToggleRow title="Route through Tor" description="Hides your IP from the cloud provider, but causes slower requests." disabled={profile !== "privateCloud"} checked={fw.tokenTor} onChange={(tokenTor) => void onUpdateRule({ tokenTor })} /></Disclosure>
            </div>
          )}

          {activeTab === "opengradient" && (
            <OpenGradientSection canReachCloud={profile === "privateCloud"} termsAccepted={termsAccepted} onOpenOverview={() => setSelectedTab("wallets")} onAnnounce={onAnnounce} />
          )}

          {isCompatTab(activeTab) && (() => {
            const def = Array.isArray(providerDefs) ? providerDefs.find((d) => d.id === activeTab) : undefined, hasKey = Boolean(creds?.configuredProviders?.includes(activeTab));
            const disclaimer = activeTab === "prime_inference" ? "This cap is enforced locally by Regents Cloak. Prime Inference API keys do not expose an automatic remote spend cap; review billing in your Prime Intellect account."
              : activeTab === "chutes" ? `Standard HTTPS — selecting a TEE model here does NOT enable client-side encryption.${state.platform === "windows" ? " Chutes Attested E2EE is unavailable on Windows." : ""}` : null;
            return (
              <ProviderCard title={def?.displayName ?? activeTab} rail={def?.baseUrl ?? ""} summary={COMPAT_SUMMARIES[activeTab]} status={<div className="flex items-center gap-2">{keyPill(hasKey)}<button type="button" onClick={() => setPendingExternalUrl(CLOUD_PROVIDER_URLS[activeTab])} aria-label={`Open ${def?.displayName ?? activeTab} website`} title={`Open ${CLOUD_PROVIDER_URLS[activeTab]} in default browser…`} className="inline-flex h-7 w-7 items-center justify-center rounded-[6px] border border-hairline bg-card text-sec transition-colors hover:border-[var(--accent)] hover:text-ink cursor-pointer"><ArrowUpRight aria-hidden="true" className="h-3.5 w-3.5" /></button></div>}
                advancedOpen={Boolean(openAdv[activeTab])} onToggleAdvanced={() => toggleAdv(activeTab)}
                advancedContent={
                  <div className="space-y-3">
                    {activeTab === "prime_inference" && <>
                      <ToggleRow title="Show Prime Gateway models" description="Shows third-party gateway models alongside Prime Hosted models (labeled separately)." checked={state.primeShowGatewayModels ?? true} onChange={(v) => void cloakIpc.updateSettings({ primeShowGatewayModels: v }).then(onStateUpdated)} />
                      <ToggleRow bordered title="Route Prime through Tor (experimental)" description="Off by default. Hides your IP via Sealed VM Tor." disabled={profile !== "privateCloud"} checked={state.primeTor ?? false} onChange={(v) => void cloakIpc.updateSettings({ primeTor: v }).then(onStateUpdated)} />
                      <InlineSaveRow value={primeTeamDraft} onChange={setPrimeTeamDraft} placeholder="Optional X-Prime-Team-ID" btn="Save Team ID" onSave={() => void cloakIpc.updateSettings({ primeTeamId: primeTeamDraft.trim() || null }).then(onStateUpdated)} />
                    </>}
                    {activeTab === "openrouter" && <>
                      <ToggleRow title="Request ZDR endpoints" description="Sets provider.zdr = true. Verify Safety Retention is disabled in your OpenRouter account for strict ZDR." checked={state.openrouterRequireZdr ?? false} onChange={(v) => void cloakIpc.updateSettings({ openrouterRequireZdr: v }).then(onStateUpdated)} />
                      <InlineSaveRow value={orHostsDraft} onChange={setOrHostsDraft} placeholder="Hard host allowlist (comma-separated, allow_fallbacks: false)" btn="Save Allowlist" onSave={() => void cloakIpc.updateSettings({ openrouterAllowedHosts: orHostsDraft.split(",").map((s) => s.trim()).filter(Boolean) }).then(onStateUpdated)} />
                      <button type="button" className="cloak-btn-secondary" onClick={() => void cloakIpc.startOpenRouterPkce(45123).then((p) => setCompatNote(`OpenRouter PKCE ready: ${p.authUrl}`)).catch((e) => setCompatNote(errText(e)))}>Connect via OpenRouter PKCE…</button>
                    </>}
                    {activeTab === "engy" && <>
                      <ToggleRow title="Require Certified ZDR (fail-closed 503)" description="Sends provider.zdr = true and refuses to relax constraints if no eligible ZDR worker is available." checked={state.engyRequireZdr ?? true} onChange={(v) => void cloakIpc.updateSettings({ engyRequireZdr: v }).then(onStateUpdated)} />
                      <ToggleRow bordered title="Request TOPLOC proof (unverified)" description="Requests TOPLOC receipt metadata; verifying TOPLOC requires rerunning the model on suitable hardware." checked={state.engyRequestToploc ?? false} onChange={(v) => void cloakIpc.updateSettings({ engyRequestToploc: v }).then(onStateUpdated)} />
                      <InlineSaveRow value={engyRegionsDraft} onChange={setEngyRegionsDraft} placeholder="Allowed regions (comma-separated, e.g. eu-west, us-east)" btn="Save Regions" onSave={() => void cloakIpc.updateSettings({ engyAllowedRegions: engyRegionsDraft.split(",").map((s) => s.trim()).filter(Boolean) }).then(onStateUpdated)} />
                    </>}
                    {activeTab !== "prime_inference" && activeTab !== "openrouter" && activeTab !== "engy" && <p className="text-[12px] text-sec">Origin-pinned direct HTTPS transport (`redirect::Policy::none()`). Interrupted streams mark usage CostPending/unresolved.</p>}
                  </div>
                }>
                {def && <PrivacyFactMatrix def={def} disclaimer={disclaimer} modes={modesFor(activeTab)} />}
                {profile === "privateCloud" && activeTab === "prime_inference" && state.primeTor && <InlineTorBanner message="Tor routing is enabled for Prime, but Tor is currently stopped." running={torRunning} starting={torBusy} onStart={() => toggleDaemon("tor")} />}
                <ProviderApiKeyForm key={activeTab} id={`${activeTab}-api-key`} label={`${def?.displayName ?? activeTab} API key`} hasKey={hasKey} onSave={(k) => saveCompatKey(activeTab, k)} onClear={() => saveCompatKey(activeTab, null)}
                  extra={hasKey ? <button type="button" disabled={compatSaving || compatTestAct.busy} title="Check live API key, transport policy, and model catalog." className="cloak-btn-secondary inline-flex items-center gap-1.5" onClick={() => void compatTestAct.run(activeTab)}><RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${compatTestAct.busy ? "animate-spin" : ""}`} />{compatTestAct.busy ? "Testing…" : "Test"}</button> : undefined} />
                {compatTest && <p role={compatTest.ok ? undefined : "alert"} className={`flex items-start gap-1.5 text-[12px] [overflow-wrap:anywhere] ${compatTest.ok ? "text-ok" : "text-warn"}`}>{compatTest.ok ? <CheckCircle2 aria-hidden="true" className="mt-px h-3.5 w-3.5 shrink-0" /> : <AlertCircle aria-hidden="true" className="mt-px h-3.5 w-3.5 shrink-0" />}<span>{compatTest.text}</span></p>}
                {compatNote && <p className="text-[12px] text-sec break-all">{compatNote}</p>}
              </ProviderCard>
            );
          })()}

          {activeTab === "orbio" && (
            <OrbioSection profile={profile} orbioTor={Boolean(state.orbioTor)} torRunning={torRunning} torBusy={torBusy} onToggleOrbioTor={(orbioTor) => void cloakIpc.updateSettings({ orbioTor }).then(onStateUpdated)} onStartTor={() => toggleDaemon("tor")} onOpenWebsite={() => setPendingExternalUrl(CLOUD_PROVIDER_URLS.orbio)} onAnnounce={onAnnounce} />
          )}

          {activeTab === "zkapi" && (
            <ProviderCard title="Anon Inference (zkAPI)" rail="Ethereum Mainnet ETH · unlinkable ZK proofs" summary={isLinux ? "Sealed VM and zkAPI Anon Inference are not available on Linux yet. Tor still works for Boundless, Venice, Surplus, and NEAR AI." : zkapiUnsupported ? "The Hyper-V Sealed VM isolates Tor-routed requests on this PC with no network card of its own. The encrypted zkAPI payment disk is currently macOS-only." : `Runs in a sealed virtual machine on this ${deviceNoun(state.platform)} with no network card of its own. All its traffic goes over Tor, and its payment disk is encrypted.`}
              status={isLinux ? <StatusPill tone="amber" icon={<Lock aria-hidden="true" className="h-3 w-3" />}>Unavailable on Linux</StatusPill> : phase3Status?.zkapiReady ? <StatusPill tone="green" icon={<ShieldCheck aria-hidden="true" className="h-3 w-3" />}>zkAPI Ready</StatusPill> : <StatusPill tone="amber" icon={<Lock aria-hidden="true" className="h-3 w-3" />}>{phase3Status?.vmState === "running" ? "VM running · zkAPI macOS-only" : "VM stopped"}</StatusPill>}
              advancedOpen={Boolean(openAdv.zkapi)} onToggleAdvanced={() => toggleAdv("zkapi")}
              advancedContent={<div className="space-y-3">
                {phase3Status?.torBinaryPath && <p className="font-mono-cloak text-[11.5px] min-w-0 truncate text-muted" title={phase3Status.torBinaryPath}>Tor: {phase3Status.torBinaryPath}</p>}
                <ToggleRow title="Cover traffic" description={`Fetches random public pages over Tor to blur prompt timing. Always on for zkAPI (${plural(phase3Status?.coverTargetCount ?? 0, "page", "pages")} loaded).`} disabled={profile !== "privateCloud"} checked={fw.cover} onChange={(cover) => void onUpdateRule({ cover })} />
                {phase3Status && <div className="space-y-1"><p className="text-[12.5px] font-medium">Technical details</p><p className="font-mono-cloak text-[11.5px] break-words select-text text-muted">Tor: {phase3Status.torSummary}</p><p className="font-mono-cloak text-[11.5px] break-words select-text text-muted">Sealed VM: {phase3Status.vmSummary}</p>{memory && <p className="font-mono-cloak text-[11.5px] break-words select-text text-muted">Memory: {memoryDetail(memory)}</p>}</div>}
              </div>}>
              <SubtlePanel className="p-3.5 space-y-2.5">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex flex-wrap items-center gap-2"><span className="text-[13px] font-semibold">Tor</span><StatusPill tone={phase3Status?.torState === "running" ? "green" : phase3Status?.torState === "error" ? "red" : "neutral"}>{phase3Status?.torState === "running" ? "Connected" : phase3Status?.torState === "bootstrapping" ? `Connecting ${phase3Status.torBootstrapPercent}%` : "Stopped"}</StatusPill></div>
                  <DaemonToggleBtn running={phase3Status?.torState === "running"} busy={daemonAct.isBusy("tor")} disabled={daemonAct.isBusy("tor") || (torStop !== null && !torStop.startAgain)} stopLabel="Stop Tor" startLabel={torStop?.startAgain ? "Start Again" : "Start Tor"} onClick={() => toggleDaemon("tor")} />
                </div>
                <div className="space-y-1"><ProgressBar percent={phase3Status?.torBootstrapPercent ?? 0} label="Tor connection progress" /><div className="flex flex-wrap items-start justify-between gap-3 text-[11.5px]"><p className="min-h-12 min-w-0 flex-1 leading-4 line-clamp-3 text-sec" title={torWords}>{torStop ? <><span className="font-medium text-ink">{torStop.title}</span> {torStop.remedy}</> : torWords}</p><span className="inline-flex shrink-0 items-center gap-1 leading-4 font-medium text-ok"><Lock aria-hidden="true" className="h-3 w-3" />Cover traffic always on ({plural(phase3Status?.coverTargetCount ?? 0, "page", "pages")})</span></div></div>
              </SubtlePanel>
              {isLinux ? (
                <AlertBanner tone="warn" title="Sealed VM & zkAPI unavailable on Linux">
                  <p className="text-sec">Linux builds do not ship a Sealed VM launcher yet. Use Tor above with Boundless, Venice, Surplus, or NEAR AI instead.</p>
                </AlertBanner>
              ) : <>
                <SubtlePanel className="p-3.5 space-y-3">
                  <div className="flex items-start justify-between gap-3">
                    <div className="min-w-0 flex-1 space-y-1">
                      <p className="text-[13px] font-semibold">Sealed VM</p>
                      <p className="min-h-12 text-[11.5px] leading-4 line-clamp-3 text-sec" title={vmWords}>{vmStop ? <><span className="font-medium text-ink">{vmStop.title}</span> {vmStop.remedy}</> : vmWords}</p>
                      <KvList className="space-y-0.5 text-[11.5px]" rows={[{ label: "Memory", value: memory ? (memory.total === null ? "Can't be measured" : formatBytes(memory.total)) : "Measuring…" }, { label: "Last check", value: lastCheckText(phase3Status?.vmLastCheck ?? null) }]} />
                    </div>
                    <DaemonToggleBtn running={phase3Status?.vmState === "running"} busy={daemonAct.isBusy("vm")} disabled={daemonAct.isBusy("vm") || (phase3Status?.vmState !== "running" && !preflight?.ready)} stopLabel="Stop VM" startLabel={vmStop?.startAgain ? "Start Again" : "Start Sealed VM"} onClick={() => toggleDaemon("vm")} />
                  </div>
                  {(preflight?.checks.length ?? 0) > 0 && <ul className="grid gap-1.5 sm:grid-cols-2">{preflight!.checks.map((item) => <li key={item.id} className="flex items-start gap-2 rounded-[6px] border border-hairline bg-card px-2.5 py-2 text-[11.5px]">{item.ok ? <CheckCircle2 aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0 text-ok" /> : <XCircle aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0 text-warn" />}<div className="min-w-0"><p className="font-medium leading-tight">{item.label}</p><p className="truncate text-[11px] text-muted" title={item.detail}>{item.detail}</p></div></li>)}</ul>}
                  {remediation && <div className="space-y-1.5"><p className="text-[11.5px] font-medium text-warn">{remediation[0]}</p><CopySnippet value={remediation[1]} label={remediation[2]} onCopied={onAnnounce} /></div>}
                  {phase3Error && <p role="alert" className="text-[12px] text-err">{phase3Error}</p>}
                </SubtlePanel>
                {zkapiUnsupported ? (
                  <AlertBanner tone="warn" title="zkAPI payment disk is macOS-only for now">
                    <p className="text-sec">The Hyper-V Sealed VM above isolates Tor-routed requests for Boundless, Venice, Surplus, and NEAR AI. Encrypted zkAPI payment disk deposits are currently macOS-only.</p>
                  </AlertBanner>
                ) : termsAccepted ? <Suspense fallback={null}><ZkApiFundsSection vmRunning={phase3Status?.vmState === "running"} stop={cloudStop?.stop ?? null} starting={daemonAct.isBusy(cloudStop?.part === "tor" ? "tor" : "vm")} onStartAgain={() => toggleDaemon(cloudStop?.part === "tor" ? "tor" : "vm")} autoWithdraw={state.autoWithdrawBeforeExpiry} onStateUpdated={onStateUpdated} onBalancesChanged={refreshBalances} onShowQr={(title, address, assetHint) => setQrTarget({ title, address, assetHint })} onAnnounce={onAnnounce} /></Suspense> : termsPrompt}
              </>}
            </ProviderCard>
          )}
        </>
      )}

      <Suspense fallback={null}>
        {modal === "bridge" && <BridgeModal open securityProfile={profile} balances={balances} onClose={() => setModal(null)} onBalancesChanged={async () => { await refreshBalances(); }} onAnnounce={onAnnounce} />}
        {modal === "arc" && <ArcTransfersModal open veniceAddress={wallets.find((w) => w.kind === "venice")?.address ?? null} onBalancesChanged={refreshBalances} onAnnounce={onAnnounce} onClose={() => setModal(null)} />}
        {veniceTopUpSeen && <VeniceTopUpModal open={modal === "veniceTopUp"} credit={veniceCredit} uncertainTopUp={state.veniceUncertainTopUp ?? null} onStateUpdated={onStateUpdated} onRefresh={refreshBalances} onAnnounce={onAnnounce} onClose={() => setModal(null)} />}
        {modal === "traces" && <NearTracesModal open chats={chats} onOpenChat={onOpenChat} onAnnounce={onAnnounce} onClose={() => setModal(null)} />}
        {qrTarget && <WalletQrModal open title={qrTarget.title} address={qrTarget.address} assetHint={qrTarget.assetHint} onAnnounce={onAnnounce} onClose={() => setQrTarget(null)} />}
        {revealKeyWallet && <PrivateKeyRevealModal wallet={revealKeyWallet} onAnnounce={onAnnounce} onClose={() => setRevealKeyWallet(null)} />}
      </Suspense>
      <WalletTermsModal open={modal === "terms"} acceptedAt={state.walletTermsAcceptedAt} onClose={() => setModal(null)} />
      <ExternalBrowserConfirmModal url={pendingExternalUrl} onClose={() => setPendingExternalUrl(null)} />
      {(modal === "createWallet" || modal === "exportVault" || modal === "importVault") && <VaultModals key={modal} modal={modal} platform={state.platform} initialKind={createSeed.kind} initialLabel={createSeed.label} onClose={() => setModal(null)} onCreated={refreshCloudState} onImported={async (w) => { setWallets(w); await refreshBalances(); }} onAnnounce={onAnnounce} />}
    </div>
  );
}
