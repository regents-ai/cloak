import { useCallback, useEffect, useState, type ReactNode } from "react";
import { AlertCircle, ArrowLeftRight, CheckCircle2, Cloud, Download, FolderOpen, KeyRound, Lock, Play, Plus, QrCode, RefreshCw, ShieldCheck, Slash, Square, Upload, Wallet, XCircle } from "lucide-react";
import {
  VAULT_WALLET_KIND_META, dollarsToCents, firstStop, formatMicroUsd, formatRelativeTime,
  type AppStateSnapshot, type ChainBalanceSummaryDto, type FirewallRulePatch,
  type MemoryDto, type NearAttestationResultDto, type Phase3RuntimeStatusDto, type ProofFreshness,
  type ProviderCredentialsStatusDto, type ProviderDefinitionDto, type StartupCheck, type VaultExportResultDto, type VaultImportResultDto,
  type VaultInspectResultDto, type VaultWalletDto, type VaultWalletKind, type VeniceConnectionCheckDto,
  type VeniceCreditBalanceDto, type VenicePays,
} from "../types/cloak";
import type { Chat } from "../lib/chatHistory";
import { errText } from "../lib/format";
import { cloakIpc, openVaultDialog, plural, saveVaultDialog } from "../lib/ipc";
import { deviceNoun, secretAccountLabel } from "../lib/platform";
import { BOUNDLESS_DEFAULT_MODEL, NEAR_CATALOG, NEAR_DEFAULT_MODEL } from "../lib/models";
import {
  CLOUD_PROVIDER_TABS, allowedCloudTabsForProfile, resolveCloudTab, type CloudProviderTab,
} from "../lib/navigation";
import { CopySnippet, Disclosure, Modal, SegmentedControl, StatusPill } from "../components/Controls";
import { AlertBanner, ConfirmActionBar, CopyButton, FormRow, MetricStrip, ProgressBar, SectionCard, SubtlePanel, ToggleRow } from "../components/primitives";
import { BridgeModal } from "../components/BridgeModal";
import { CloudSpendActivitySection } from "../components/CloudSpendActivitySection";
import { NearTracesModal } from "../components/NearTracesModal";
import { PrivacyFactMatrix } from "../components/PrivacyFactMatrix";
import { SurplusProviderSection } from "../components/SurplusProviderSection";
import { VeniceAccountCreditSection } from "../components/VeniceAccountCreditSection";
import { WalletTermsGateCard, WalletTermsModal } from "../components/WalletTermsGate";
import { ArcTransfersModal, PrivateKeyRevealModal, VeniceTopUpModal, WalletQrModal, ZkApiFundsSection } from "../components/FundsModals";

const PROOF_FRESHNESS: Array<{ value: ProofFreshness; label: string }> = [{ value: "everyMessage", label: "Every message" }, { value: "tenMinutes", label: "10 minutes" }, { value: "oneHour", label: "1 hour" }];
const lastCheckText = (c: StartupCheck | null) => (!c ? "Not yet" : `${c.passed ? "Passed" : "Failed"} at ${new Date(c.at).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" })}`);
const memoryText = (bytes: number) => { const u = bytes < 1024 ** 2 ? 0 : bytes < 1024 ** 3 ? 1 : 2; return `${(bytes / 1024 ** (u + 1)).toLocaleString(undefined, { maximumFractionDigits: u })} ${["KB", "MB", "GB"][u]}`; };
const memoryDetail = (m: MemoryDto) => `${m.parts.map((p) => `${p.name} ${p.bytes === null ? "cannot be read" : memoryText(p.bytes)}`).join(", ")}; ${m.total === null ? "no total, as a part cannot be read" : `${memoryText(m.total)} in all`}`;

const ApiKeyForm = ({ id, label, hasKey, draft, busy, onChange, onSave, onClear, extra }: {
  id: string; label: string; hasKey: boolean; draft: string; busy: boolean; onChange: (v: string) => void; onSave: () => Promise<void>; onClear: () => Promise<void>; extra?: ReactNode;
}) => (
  <form onSubmit={(e) => { e.preventDefault(); if (draft.trim()) void onSave(); }} className="space-y-2">
    <label htmlFor={id} className="text-[12.5px] font-medium block">{label}</label>
    <div className="flex flex-wrap gap-2">
      <input id={id} type="password" autoComplete="off" value={draft} onChange={(e) => onChange(e.target.value)} placeholder={hasKey ? "Saved encrypted. Paste a new key to replace it" : "Paste key. Saved encrypted and never shown again"} className="cloak-input flex-1 min-w-[220px]" />
      <button type="submit" disabled={busy || !draft.trim()} className="cloak-btn-primary">{busy ? "Saving…" : "Save key"}</button>
      {hasKey && <button type="button" disabled={busy} onClick={() => void onClear()} className="cloak-btn-secondary">Clear key</button>}
      {extra}
    </div>
  </form>
);
const ProviderCard = ({ title, rail, summary, status, advancedOpen, onToggleAdvanced, advancedContent, children }: {
  title: string; rail: string; summary: string; status: ReactNode; advancedOpen: boolean; onToggleAdvanced: () => void; advancedContent: ReactNode; children?: ReactNode;
}) => (
  <section className="cloak-card p-5 space-y-3.5">
    <div className="flex flex-wrap items-start justify-between gap-2">
      <div><h2 className="text-[15px] font-semibold tracking-tight">{title}</h2><p className="text-[12px] text-muted">{rail}</p></div>
      {status}
    </div>
    <p className="text-[12.5px] leading-relaxed text-sec">{summary}</p>
    {children}
    <Disclosure title="Advanced" open={advancedOpen} onToggle={onToggleAdvanced}>{advancedContent}</Disclosure>
  </section>
);
const DaemonToggleBtn = ({ running, busy, disabled, stopLabel, startLabel, onClick }: { running: boolean; busy: boolean; disabled: boolean; stopLabel: string; startLabel: string; onClick: () => void }) => (
  <button type="button" disabled={disabled} onClick={onClick} className={`${running ? "cloak-btn-secondary" : "cloak-btn-primary"} inline-flex shrink-0 items-center gap-1.5`}>
    {running ? <><Square aria-hidden="true" className="h-3 w-3" />{busy ? "Stopping…" : stopLabel}</> : <><Play aria-hidden="true" className="h-3 w-3" />{busy ? "Starting…" : startLabel}</>}
  </button>
);

export function PrivateCloudView({
  state, chats, phase3Status, requestedTab, onStateUpdated, onPhase3StatusUpdated, onCredentialsUpdated,
  onUpdateRule, onSetVeniceAllTiers, onSetProofFreshness, onOpenGeneral, onOpenChat, onAnnounce,
}: {
  state: AppStateSnapshot; chats: Chat[]; phase3Status: Phase3RuntimeStatusDto | null;
  requestedTab?: { tab: CloudProviderTab; seq: number } | null;
  onStateUpdated: (next: AppStateSnapshot) => void; onPhase3StatusUpdated: (next: Phase3RuntimeStatusDto) => void;
  onCredentialsUpdated: (next: ProviderCredentialsStatusDto) => void; onUpdateRule: (patch: FirewallRulePatch) => Promise<void>;
  onSetVeniceAllTiers: (on: boolean) => Promise<void>; onSetProofFreshness: (freshness: ProofFreshness) => Promise<void>;
  onOpenGeneral: () => void; onOpenChat: (chatId: string) => void; onAnnounce: (msg: string) => void;
}) {
  const [selectedTab, setSelectedTab] = useState<CloudProviderTab>(requestedTab?.tab ?? "wallets");
  useEffect(() => { if (requestedTab) setSelectedTab(requestedTab.tab); }, [requestedTab]);
  const [inspectBackupOpen, setInspectBackupOpen] = useState(false);
  const [openAdvanced, setOpenAdvanced] = useState<Record<string, boolean>>({});
  const [creds, setCreds] = useState<ProviderCredentialsStatusDto | null>(null), [wallets, setWallets] = useState<VaultWalletDto[]>([]);
  const [balances, setBalances] = useState<ChainBalanceSummaryDto | null>(null), [refreshingBalances, setRefreshingBalances] = useState(false);
  const [modal, setModal] = useState<null | "bridge" | "arc" | "traces" | "terms" | "veniceTopUp" | "createWallet" | "exportVault" | "importVault">(null);
  const [qrTarget, setQrTarget] = useState<{ title: string; address: string; assetHint: string } | null>(null);
  const [revealKeyWallet, setRevealKeyWallet] = useState<VaultWalletDto | null>(null), [veniceCredit, setVeniceCredit] = useState<VeniceCreditBalanceDto | null>(null);
  const [boundlessNote, setBoundlessNote] = useState<{ text: string; error: boolean } | null>(null), [boundlessBusy, setBoundlessBusy] = useState(false);
  const [daemonBusy, setDaemonBusy] = useState<{ tor?: boolean; vm?: boolean }>({}), [phase3Error, setPhase3Error] = useState<string | null>(null), [memory, setMemory] = useState<MemoryDto | null>(null);
  const [nearKeyDraft, setNearKeyDraft] = useState(""), [nearModel, setNearModel] = useState(NEAR_DEFAULT_MODEL), [nearBusy, setNearBusy] = useState<"key" | "verify" | null>(null), [nearProof, setNearProof] = useState<NearAttestationResultDto | null>(null), [nearError, setNearError] = useState<string | null>(null);
  const [veniceKeyDraft, setVeniceKeyDraft] = useState(""), [veniceBusy, setVeniceBusy] = useState<"key" | "test" | null>(null), [veniceCheck, setVeniceCheck] = useState<VeniceConnectionCheckDto | null>(null), [veniceError, setVeniceError] = useState<string | null>(null);
  const [providerDefs, setProviderDefs] = useState<ProviderDefinitionDto[]>([]), [compatDraft, setCompatDraft] = useState(""), [compatBusy, setCompatBusy] = useState(false), [compatNote, setCompatNote] = useState<string | null>(null);
  const [primeTeamDraft, setPrimeTeamDraft] = useState(state.primeTeamId ?? ""), [orHostsDraft, setOrHostsDraft] = useState((state.openrouterAllowedHosts ?? []).join(", ")), [engyRegionsDraft, setEngyRegionsDraft] = useState((state.engyAllowedRegions ?? []).join(", "));
  const [newWallet, setNewWallet] = useState<{ kind: VaultWalletKind; label: string; busy: boolean; error: string | null }>({ kind: "venice", label: "", busy: false, error: null });
  const [exp, setExp] = useState<{ path: string; pass: string; confirm: string; busy: boolean; error: string | null; res: VaultExportResultDto | null }>({ path: "regents-cloak-backup.cloakvault", pass: "", confirm: "", busy: false, error: null, res: null });
  const [imp, setImp] = useState<{ path: string; pass: string; busy: boolean; error: string | null; inspect: VaultInspectResultDto | null; res: VaultImportResultDto | null }>({ path: "", pass: "", busy: false, error: null, inspect: null, res: null });
  const fw = state.firewallSnapshot, profile = state.securityProfile, termsAccepted = state.walletTermsAccepted;

  const allowedTabs = allowedCloudTabsForProfile(profile);
  const activeTab = resolveCloudTab(selectedTab, profile);

  const refreshBalances = useCallback(async (): Promise<VeniceCreditBalanceDto | null> => {
    const canReadVenice = profile === "privateCloud" && (termsAccepted || Boolean(creds?.hasVeniceKey));
    if (!termsAccepted && !canReadVenice) return null;
    setRefreshingBalances(true);
    try {
      const [next, vCredit] = await Promise.all([termsAccepted ? cloakIpc.getWalletBalances().catch(() => null) : Promise.resolve(null), canReadVenice ? cloakIpc.getVeniceCreditBalance().catch(() => null) : Promise.resolve(null)]);
      if (next) setBalances(next); if (vCredit) setVeniceCredit(vCredit);
      return vCredit;
    } catch { return null; } finally { setRefreshingBalances(false); }
  }, [termsAccepted, profile, creds?.hasVeniceKey]);

  const refreshCloudState = useCallback(async () => {
    const [status, list, bal, p3] = await Promise.all([cloakIpc.getProviderCredentialsStatus(), cloakIpc.listVaultWallets(), termsAccepted ? cloakIpc.getWalletBalances().catch(() => null) : Promise.resolve(null), cloakIpc.getPhase3RuntimeStatus().catch(() => null)]);
    const vCredit = profile === "privateCloud" && (termsAccepted || status.hasVeniceKey) ? await cloakIpc.getVeniceCreditBalance().catch(() => null) : null;
    setCreds(status); onCredentialsUpdated(status); setWallets(list);
    if (bal) setBalances(bal); if (vCredit) setVeniceCredit(vCredit); if (p3) onPhase3StatusUpdated(p3);
  }, [onCredentialsUpdated, onPhase3StatusUpdated, termsAccepted, profile]);

  useEffect(() => { void refreshCloudState(); }, [refreshCloudState, profile, termsAccepted]);
  useEffect(() => { void cloakIpc.listProviderDefinitions().then(setProviderDefs).catch(() => {}); }, []);
  useEffect(() => {
    if (activeTab !== "zkapi") return;
    let live = true, timer: number | undefined;
    const read = () => { cloakIpc.readMemory().then((n) => { if (live) setMemory(n); }, (err) => { if (live) setPhase3Error(String(err)); }).finally(() => { if (live) timer = window.setTimeout(read, 3000); }); };
    read(); return () => { live = false; window.clearTimeout(timer); };
  }, [activeTab]);

  const toggleAdv = (id: string) => setOpenAdvanced((p) => ({ ...p, [id]: !p[id] }));
  const handleToggleDaemon = async (kind: "tor" | "vm") => {
    const running = kind === "tor" ? phase3Status?.torState === "running" : phase3Status?.vmState === "running";
    setDaemonBusy((p) => ({ ...p, [kind]: true })); setPhase3Error(null);
    try {
      const next = kind === "tor" ? (running ? await cloakIpc.stopTorDaemon() : await cloakIpc.startTorDaemon()) : (running ? await cloakIpc.stopZkapiVm() : await cloakIpc.startZkapiVm());
      onPhase3StatusUpdated(next); onAnnounce(running ? (kind === "tor" ? "Tor stopped" : "Sealed VM stopped") : (kind === "tor" ? next.torSummary : next.vmSummary));
    } catch (err) {
      const refreshed = await cloakIpc.getPhase3RuntimeStatus(); onPhase3StatusUpdated(refreshed);
      if (!(kind === "tor" ? refreshed.torStop : refreshed.vmStop)) setPhase3Error(String(err));
    } finally { setDaemonBusy((p) => ({ ...p, [kind]: false })); }
  };
  const handleSaveKey = async (kind: "near" | "venice", value: string | null) => {
    const setBusy = kind === "near" ? (b: boolean) => setNearBusy(b ? "key" : null) : (b: boolean) => setVeniceBusy(b ? "key" : null);
    const setErr = kind === "near" ? setNearError : setVeniceError;
    setBusy(true); setErr(null);
    try {
      const updated = kind === "near" ? await cloakIpc.setNearApiKey(value) : await cloakIpc.setVeniceApiKey(value);
      setCreds(updated); onCredentialsUpdated(updated);
      if (kind === "near") { setNearKeyDraft(""); if (value === null) setNearProof(null); } else { setVeniceKeyDraft(""); if (value === null) setVeniceCheck(null); }
      onAnnounce(`${value ? "Saved" : "Cleared"} ${kind === "near" ? "NEAR AI" : "Venice API"} key`);
    } catch (err) { setErr(String(err)); } finally { setBusy(false); }
  };
  const runBoundless = async (working: string, fn: () => Promise<string>) => {
    if (boundlessBusy) return;
    setBoundlessBusy(true); setBoundlessNote({ text: working, error: false });
    try { const t = await fn(); setBoundlessNote({ text: t, error: false }); onAnnounce(t); await refreshBalances(); }
    catch (e) { setBoundlessNote({ text: errText(e), error: true }); } finally { setBoundlessBusy(false); }
  };

  const totalHeadline = balances ? (balances.isEthOnly ? `Total: ${balances.totalEthText ?? "0.0000 ETH"}` : `Total: ${balances.totalFormattedUsd}`) : "Total: $0.00";
  const secondaryEthText = balances && !balances.isEthOnly && balances.totalEthText ? balances.totalEthText : null;
  const cloudStop = phase3Status ? firstStop(phase3Status) : null, torStop = phase3Status?.torStop ?? null, vmStop = phase3Status?.vmStop ?? null;
  const torWords = torStop ? `${torStop.title} ${torStop.remedy}` : (phase3Status?.torSummary ?? "Checking Tor status…");
  const vmWords = vmStop ? `${vmStop.title} ${vmStop.remedy}` : (phase3Status?.vmSummary ?? "Checking this PC…");
  const preflight = phase3Status?.hypervPreflight ?? null;

  const providerOverviewRows: Array<{ tab: CloudProviderTab; title: string; rail: string; status: ReactNode }> = [
    ...(profile === "privateCloud" ? [
      {
        tab: "near" as const, title: "NEAR AI", rail: "Your NEAR AI key · hardware TEE",
        status: creds?.hasNearKey ? <StatusPill tone="green">Key saved</StatusPill> : <StatusPill tone="amber">Key missing</StatusPill>,
      },
      {
        tab: "boundless" as const, title: "Boundless", rail: "Pays per prompt in USDC.e on Tempo",
        status: creds?.senderSidecarAvailable ? <StatusPill tone="green">Ready</StatusPill> : <StatusPill tone="neutral">Unavailable</StatusPill>,
      },
      {
        tab: "venice" as const, title: "Venice", rail: state.venicePays === "key" ? "Venice account — DIEM / USD credits" : "Pays in USDC on Base (x402)",
        status: state.venicePays === "key"
          ? (creds?.hasVeniceKey ? <StatusPill tone="green">Key saved</StatusPill> : <StatusPill tone="amber">Key missing</StatusPill>)
          : <StatusPill tone={veniceCredit?.walletCreditUsd ? "green" : "neutral"}>{veniceCredit?.walletCreditUsd != null ? `${dollarsToCents(veniceCredit.walletCreditUsd)} credit` : "Base USDC"}</StatusPill>,
      },
      {
        tab: "surplus" as const, title: "Surplus",
        rail: creds?.hasSurplusKey && !wallets.some((w) => w.kind === "surplus") ? "Your Surplus API key" : "Discounted ZDR · Base USDC (x402) or API key",
        status: wallets.some((w) => w.kind === "surplus")
          ? <StatusPill tone="green">Wallet ready</StatusPill>
          : creds?.hasSurplusKey ? <StatusPill tone="green">Key saved</StatusPill> : <StatusPill tone="neutral">Not configured</StatusPill>,
      },
    ] : []),
    {
      tab: "zkapi" as const, title: "Anon Inference", rail: "Pays in ETH with unlinkable ZK proofs over Tor",
      status: phase3Status?.zkapiReady ? <StatusPill tone="green">Ready</StatusPill> : <StatusPill tone="neutral">{phase3Status?.vmState === "running" ? "VM running" : "Stopped"}</StatusPill>,
    },
  ];

  const termsPromptBanner = (
    <SubtlePanel className="flex flex-wrap items-center justify-between gap-3 p-3.5 text-[12.5px]">
      <span className="text-sec">Accept the Beta Wallet Terms in AI Credits to pay from a wallet.</span>
      <button type="button" className="cloak-btn-primary shrink-0" onClick={() => setSelectedTab("wallets")}>Review Terms…</button>
    </SubtlePanel>
  );

  return (
    <div className="mx-auto max-w-[860px] space-y-4 pb-8">
      <header className="space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h1 className="text-[22px] font-semibold tracking-tight">Cloud &amp; Credits</h1>
          {termsAccepted && profile !== "localOnly" && <button type="button" onClick={() => setModal("terms")} className="cloak-btn-secondary text-[12px]">Terms &amp; Privacy</button>}
        </div>
        {profile !== "localOnly" && (
          <div className="max-w-[760px]">
            <SegmentedControl<CloudProviderTab>
              ariaLabel="Cloud & Credits section"
              value={activeTab}
              onChange={setSelectedTab}
              options={CLOUD_PROVIDER_TABS.filter((t) => allowedTabs.includes(t.id)).map((t) => ({ value: t.id, label: t.label }))}
            />
          </div>
        )}
      </header>

      {profile === "localOnly" ? (
        <AlertBanner tone="warn" role="status" icon={<Slash aria-hidden="true" className="h-4 w-4" />} title="Cloud & Credits is disabled under ‘Local PC only’" actions={<button type="button" onClick={onOpenGeneral} className="cloak-btn-primary shrink-0">Open Preferences…</button>}>
          <p className="text-sec">All cloud inference providers (NEAR AI, Boundless, Venice, Surplus, and Anon Inference) and cloud wallets are disabled.</p>
        </AlertBanner>
      ) : (
        <>
          {profile === "anonCloud" && activeTab !== "wallets" && (
            <SubtlePanel className="flex flex-wrap items-center justify-between gap-2 px-3.5 py-2.5 text-[12px] text-sec">
              <span>Only Anon Inference and AI Credits are active under zkAPI only.</span>
              <button type="button" className="cloak-btn-secondary" onClick={onOpenGeneral}>Change…</button>
            </SubtlePanel>
          )}

          {activeTab === "wallets" && (
            <div className="space-y-4">
              {!termsAccepted ? (
                <WalletTermsGateCard onAccepted={onStateUpdated} onAnnounce={onAnnounce} />
              ) : (
                <>
                  <section aria-label="Wallet balances by chain" className="cloak-card p-5 space-y-3">
                    <div className="flex flex-wrap items-baseline justify-between gap-3">
                      <div className="flex flex-wrap items-baseline gap-2">
                        <span className="text-[22px] font-semibold tracking-tight tabular-nums">{totalHeadline}</span>
                        {secondaryEthText && <span className="text-[13.5px] font-medium tabular-nums text-sec">+ {secondaryEthText}</span>}
                      </div>
                      <div className="flex flex-wrap items-center gap-2">
                        {profile === "privateCloud" && (<><button type="button" onClick={() => setModal("bridge")} className="cloak-btn-primary inline-flex items-center gap-1.5"><ArrowLeftRight aria-hidden="true" className="h-3.5 w-3.5" />Bridge…</button><button type="button" onClick={() => setModal("arc")} className="cloak-btn-secondary">Arc &amp; Gateway…</button></>)}
                        <button type="button" disabled={refreshingBalances} onClick={() => void refreshBalances()} aria-label="Refresh wallet balances" title="Refresh balances" className="cloak-btn-secondary inline-flex h-[31px] w-[31px] items-center justify-center p-0"><RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${refreshingBalances ? "animate-spin" : ""}`} /></button>
                      </div>
                    </div>
                    {balances && balances.chains.length > 0 && (
                      <div className="divide-y divide-hairline border-t border-hairline">
                        {balances.chains.map((chain) => (
                          <div key={chain.id} className="flex items-center justify-between gap-3 py-2.5">
                            <div className="min-w-0">
                              <div className="flex flex-wrap items-baseline gap-2"><span className="text-[13.5px] font-medium">{chain.name}</span><span className="text-[12px] text-muted">{chain.assetLabel}</span></div>
                              {chain.detailText && <p className="mt-0.5 text-[11.5px] tabular-nums text-sec">{chain.detailText}</p>}
                            </div>
                            <span className={`shrink-0 text-[13.5px] tabular-nums ${chain.hasBalance ? "font-semibold text-ink" : "font-normal text-muted"}`}>{chain.amountText}</span>
                          </div>
                        ))}
                      </div>
                    )}
                    <p className="flex min-h-[18px] items-center gap-1.5 text-[12px] text-warn">
                      {balances?.isLowBalance ? <><AlertCircle aria-hidden="true" className="h-3.5 w-3.5 shrink-0" /><span>Running low. Add $5 to $20 to the wallet your chats use.</span></>
                        : balances?.exceedsBetaGuidance ? <><ShieldCheck aria-hidden="true" className="h-3.5 w-3.5 shrink-0" /><span>Beta: keep wallet balances small ($5 to $20) and keep an encrypted wallet backup.</span></> : null}
                    </p>
                  </section>

                  {profile === "privateCloud" && state.venicePays === "key" && creds?.hasVeniceKey && (
                    <section className="cloak-card p-4">
                      <VeniceAccountCreditSection hasVeniceKey={Boolean(creds?.hasVeniceKey)} canReachCloud={profile === "privateCloud"} credit={veniceCredit} refreshing={refreshingBalances} onRefresh={() => void refreshBalances()} />
                    </section>
                  )}

                  <SectionCard headingId="providers-overview-heading" title="Providers" subtitle="Keys, balances, models, and Tor routing live together inside each provider's tab." className="p-5 space-y-2.5">
                    <div className="cloak-subtle divide-y divide-hairline">
                      {providerOverviewRows.map((row) => (
                        <div key={row.tab} className="flex flex-wrap items-center justify-between gap-3 px-3.5 py-2.5">
                          <div className="min-w-0">
                            <p className="text-[13px] font-medium">{row.title}</p>
                            <p className="text-[11.5px] text-sec">{row.rail}</p>
                          </div>
                          <div className="flex shrink-0 items-center gap-2">
                            {row.status}
                            <button type="button" className="cloak-btn-secondary" onClick={() => setSelectedTab(row.tab)}>Configure…</button>
                          </div>
                        </div>
                      ))}
                    </div>
                  </SectionCard>

                  <Disclosure title="Inspect, Bridge & Backup" subtitle="Wallets · Arc · Cross-Rail · .cloakvault" open={inspectBackupOpen} onToggle={() => setInspectBackupOpen((v) => !v)}>
                    <SectionCard headingId="vault-heading" title="Wallets" className="p-5 space-y-4" actions={<>
                      <button type="button" onClick={() => { setNewWallet({ kind: "venice", label: "", busy: false, error: null }); setModal("createWallet"); }} className="cloak-btn-primary inline-flex items-center gap-1.5"><Plus aria-hidden="true" className="h-3.5 w-3.5" />Create Wallet…</button>
                      <button type="button" disabled={wallets.length === 0} onClick={() => { setExp((e) => ({ ...e, error: null, res: null })); setModal("exportVault"); }} className="cloak-btn-secondary inline-flex items-center gap-1.5"><Download aria-hidden="true" className="h-3.5 w-3.5" />Export Backup…</button>
                      <button type="button" onClick={() => { setImp((i) => ({ ...i, error: null, inspect: null, res: null })); setModal("importVault"); }} className="cloak-btn-secondary inline-flex items-center gap-1.5"><Upload aria-hidden="true" className="h-3.5 w-3.5" />Import Backup…</button>
                    </>}>
                      <p className="text-[12.5px] text-sec">Your wallets stay on this {deviceNoun(state.platform)}, encrypted to {secretAccountLabel(state.platform)}. Private keys never appear in logs, settings files or on screen.</p>
                      {wallets.length === 0 ? <SubtlePanel className="p-4 text-[12.5px] text-sec">No wallets yet. Create one, or import a backup from Regents Cloak on Mac, Windows, or Linux.</SubtlePanel> : (
                        <div className="cloak-subtle divide-y divide-hairline">
                          {wallets.map((w) => {
                            const meta = VAULT_WALLET_KIND_META[w.kind];
                            return (
                              <div key={w.id} className="flex flex-wrap items-center justify-between gap-3 px-3.5 py-2.5">
                                <div className="min-w-0 flex-1 space-y-0.5">
                                  <div className="flex flex-wrap items-center gap-2"><Wallet aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-muted" /><span className="text-[13px] font-semibold">{w.label}</span><StatusPill tone="neutral">{meta.label}</StatusPill><span className="text-[11.5px] text-muted">{meta.asset}</span></div>
                                  <p className="font-mono-cloak text-[12px] truncate text-sec">{w.address}</p>
                                </div>
                                <div className="flex shrink-0 items-center gap-1.5">
                                  <span className="text-[11px] text-muted">{formatRelativeTime(w.createdAt)}</span>
                                  <button type="button" onClick={() => setQrTarget({ title: w.label, address: w.address, assetHint: meta.asset })} aria-label={`Show QR code for ${w.label}`} title="Show QR code" className="cloak-btn-secondary inline-flex items-center gap-1"><QrCode aria-hidden="true" className="h-3.5 w-3.5" />QR</button>
                                  <CopyButton value={w.address} ariaLabel={`Copy address for ${w.label}`} announceMsg={`Copied ${w.label} address`} onAnnounce={onAnnounce} />
                                  {termsAccepted && <button type="button" onClick={() => setRevealKeyWallet(w)} aria-label={`Export private key for ${w.label}`} className="cloak-btn-secondary">Export Key…</button>}
                                </div>
                              </div>
                            );
                          })}
                        </div>
                      )}
                    </SectionCard>
                  </Disclosure>

                  <CloudSpendActivitySection recentReceipts={state.spendSnapshot.recentReceipts} onAnnounce={onAnnounce} />

                  {profile === "anonCloud" && (
                    <SubtlePanel className="flex flex-wrap items-center justify-between gap-2 px-3.5 py-2.5 text-[12px] text-sec">
                      <span>Boundless, NEAR AI, Surplus, and Venice are hidden under zkAPI only.</span>
                      <button type="button" className="cloak-btn-secondary" onClick={onOpenGeneral}>Change…</button>
                    </SubtlePanel>
                  )}
                </>
              )}
            </div>
          )}

          {activeTab === "near" && (
            <ProviderCard title="NEAR AI" rail="NEAR AI Cloud API key · hardware TEE" summary="Cloak verifies the model key before encrypting the complete request. It accepts only an authenticated reply."
              status={<div className="flex flex-wrap items-center gap-1.5">{creds?.hasNearKey ? <StatusPill tone="green" icon={<KeyRound aria-hidden="true" className="h-3 w-3" />}>Key saved</StatusPill> : <StatusPill tone="neutral">No key saved</StatusPill>}<StatusPill tone={creds?.nearSidecarAvailable ? "green" : "amber"} icon={<ShieldCheck aria-hidden="true" className="h-3 w-3" />}>{creds?.nearSidecarAvailable ? "Helper ready" : "Helper missing"}</StatusPill></div>}
              advancedOpen={Boolean(openAdvanced.near)} onToggleAdvanced={() => toggleAdv("near")}
              advancedContent={
                <div className="space-y-3">
                  {creds?.nearSidecarPath && <p className="font-mono-cloak text-[11.5px] truncate text-muted">Helper: {creds.nearSidecarPath}</p>}
                  <ToggleRow title="Tor for NEAR AI" description={`Hides your IP from NEAR and Intel attestation servers (${creds?.torSocksAvailable ? "Tor ready" : "needs Tor"}).`} disabled={profile !== "privateCloud"} checked={fw.nearTor} onChange={(nearTor) => void onUpdateRule({ nearTor })} />
                  <ToggleRow title="Require NEAR response signature" description="Blocks NEAR replies that arrive unsigned. Replies with a bad signature are always blocked." disabled={profile !== "privateCloud"} checked={fw.nearRequireSignature} onChange={(nearRequireSignature) => void onUpdateRule({ nearRequireSignature })} />
                  <div className="flex items-center justify-between gap-3">
                    <div><label htmlFor="near-proof-freshness" className="text-[12.5px] font-medium block">Hardware check</label><p className="text-[11.5px] text-sec">How long a passed check counts before NEAR is checked again.</p></div>
                    <select id="near-proof-freshness" value={state.proofFreshness} disabled={profile !== "privateCloud"} onChange={(e) => void onSetProofFreshness(e.target.value as ProofFreshness)} className="cloak-input min-w-[150px]">{PROOF_FRESHNESS.map(({ value, label }) => <option key={value} value={value}>{label}</option>)}</select>
                  </div>
                </div>
              }>
              <ApiKeyForm id="near-api-key-input" label="NEAR AI API key" hasKey={Boolean(creds?.hasNearKey)} draft={nearKeyDraft} busy={nearBusy === "key"} onChange={setNearKeyDraft} onSave={() => handleSaveKey("near", nearKeyDraft.trim())} onClear={() => handleSaveKey("near", null)} />
              <div className="flex flex-wrap items-center justify-between gap-2 border-t border-hairline pt-2">
                <div className="flex flex-wrap items-center gap-2"><label htmlFor="near-attest-model" className="text-[12px] text-sec">Model</label><select id="near-attest-model" value={nearModel} onChange={(e) => setNearModel(e.target.value)} className="cloak-input py-1 text-[12px]">{NEAR_CATALOG.map((m) => <option key={m.id} value={m.id}>{m.name}</option>)}</select></div>
                <div className="flex items-center gap-2">
                  <button type="button" onClick={() => setModal("traces")} className="cloak-btn-secondary">Traces &amp; Usage…</button>
                  <button type="button" disabled={nearBusy === "verify" || profile !== "privateCloud"} className="cloak-btn-secondary inline-flex items-center gap-1.5" onClick={async () => { setNearBusy("verify"); setNearError(null); try { const p = await cloakIpc.verifyNearTee(nearModel); setNearProof(p); onAnnounce(p.summary); } catch (e) { setNearError(String(e)); } finally { setNearBusy(null); } }}>
                    <RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${nearBusy === "verify" ? "animate-spin" : ""}`} />{nearBusy === "verify" ? "Verifying…" : "Verify Now"}
                  </button>
                </div>
              </div>
              {nearError && <p role="alert" className="text-[12px] text-err">{nearError}</p>}
              {nearProof && (
                <div className={`rounded-[8px] p-3.5 space-y-2.5 text-[12px] ${nearProof.ok ? "cloak-tone-ok" : "cloak-tone-warn"}`}>
                  <div className="flex flex-wrap items-center justify-between gap-2"><span className="font-semibold">{nearProof.summary}</span>{nearProof.hybridPqc && <StatusPill tone="green" icon={<ShieldCheck aria-hidden="true" className="h-3 w-3" />}>{nearProof.tlsKeyExchange ?? "X25519MLKEM768"} · Quantum-resistant</StatusPill>}</div>
                  <MetricStrip cols="grid-cols-2 sm:grid-cols-4" items={[
                    { label: "Verified servers", value: String(nearProof.modelServers) }, { label: "Verified GPUs", value: String(nearProof.gpus) },
                    { label: "Model key", value: nearProof.modelKeyFingerprint ?? "Unavailable", mono: true }, { label: "Connection", value: [nearProof.tlsProtocol, nearProof.tlsKeyExchange].filter(Boolean).join(" · ") || "Verified", mono: true },
                  ]} />
                </div>
              )}
            </ProviderCard>
          )}

          {activeTab === "boundless" && (
            <ProviderCard title="Boundless" rail="Tempo USDC.e · pay per prompt" summary="Pays per prompt in USDC.e on Tempo, with gas paid in USDC.e too. Cloak builds each payment on this PC and signs only those payments."
              status={creds?.senderSidecarAvailable ? <StatusPill tone="green" icon={<CheckCircle2 aria-hidden="true" className="h-3 w-3" />}>Ready</StatusPill> : <StatusPill tone="neutral">Unavailable</StatusPill>}
              advancedOpen={Boolean(openAdvanced.boundless)} onToggleAdvanced={() => toggleAdv("boundless")}
              advancedContent={
                <div className="space-y-3">
                  <ToggleRow title="Tor for Boundless & Venice" description="Hides your IP from Boundless and Venice (off uses faster direct HTTPS)." disabled={profile !== "privateCloud"} checked={fw.tokenTor} onChange={(tokenTor) => void onUpdateRule({ tokenTor })} />
                  <ToggleRow bordered title="Boundless attribution" description="Off by default. Tells Boundless your requests come from Cloak. Never sent to other providers, and always off under Local PC only and zkAPI only." disabled={profile !== "privateCloud"} checked={fw.boundlessAttribution} onChange={(boundlessAttribution) => void onUpdateRule({ boundlessAttribution })} />
                </div>
              }>
              {!termsAccepted ? termsPromptBanner : (
                <div className="space-y-2">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <p className="text-[12px] text-sec">Close refunds what is unspent. Withdraw works without Boundless: it asks the network to close the deposit, then returns it 15 minutes later.</p>
                    <div className="flex items-center gap-1.5">
                      <button type="button" disabled={boundlessBusy} title="Refunds what's unspent." className="cloak-btn-secondary" onClick={() => void runBoundless("Closing…", async () => { await cloakIpc.closeBoundlessChannel(state.chatModels.tempo ?? BOUNDLESS_DEFAULT_MODEL); return "Deposit closed. What was unspent went back to the wallet."; })}>Close Deposit</button>
                      <button type="button" disabled={boundlessBusy} title="Asks the network to close the deposit, then returns it 15 minutes later." className="cloak-btn-secondary" onClick={() => void runBoundless("Submitting…", async () => (await cloakIpc.withdrawBoundlessChannel()).step === "requested" ? "Close requested. Press Withdraw again in 15 minutes to take the deposit back." : "Deposit returned to the wallet.")}>Withdraw</button>
                    </div>
                  </div>
                  <p role="status" aria-live="polite" className={`min-h-8 text-[12px] leading-4 ${boundlessNote?.error ? "text-err" : "text-sec"}`}>{boundlessNote?.text}</p>
                </div>
              )}
            </ProviderCard>
          )}

          {activeTab === "venice" && (
            <ProviderCard title="Venice" rail={state.venicePays === "key" ? "Venice account (DIEM / USD credits) · zero-retention" : "Base USDC (x402 prepaid) · zero-retention"} summary="Venice says it does not keep your prompts."
              status={<div className="flex flex-wrap items-center gap-1.5">{creds?.hasVeniceKey ? <StatusPill tone="green" icon={<KeyRound aria-hidden="true" className="h-3 w-3" />}>Key saved</StatusPill> : <StatusPill tone="neutral">No key saved</StatusPill>}<StatusPill tone="green" icon={<Cloud aria-hidden="true" className="h-3 w-3" />}>{fw.tokenTor ? "Tor on" : "Tor off"}</StatusPill></div>}
              advancedOpen={Boolean(openAdvanced.venice)} onToggleAdvanced={() => toggleAdv("venice")}
              advancedContent={
                <div className="space-y-3">
                  <ToggleRow title="Tor for Boundless & Venice" description="Hides your IP from Boundless and Venice (off uses faster direct HTTPS)." disabled={profile !== "privateCloud"} checked={fw.tokenTor} onChange={(tokenTor) => void onUpdateRule({ tokenTor })} />
                  <ToggleRow bordered title="All tiers" description="Adds Anonymous models. The company that runs each one can read your messages and may keep them." disabled={profile !== "privateCloud"} checked={state.veniceAllTiers} onChange={(on) => void onSetVeniceAllTiers(on)} />
                </div>
              }>
              <div className="flex flex-wrap items-center justify-between gap-3">
                <p className="text-[12.5px] font-medium">Pay with</p>
                <div className="w-[320px] max-w-full"><SegmentedControl<VenicePays> ariaLabel="Pay with" value={state.venicePays} onChange={(pays) => void cloakIpc.updateSettings({ venicePays: pays }).then((next) => { onStateUpdated(next); onAnnounce(pays === "wallet" ? "New Venice chats pay from the wallet" : "New Venice chats use your key"); })} options={[{ value: "wallet", label: "Base USDC (x402)" }, { value: "key", label: "Venice Account (DIEM)" }]} /></div>
              </div>
              <ApiKeyForm id="venice-api-key-input" label="Venice API key" hasKey={Boolean(creds?.hasVeniceKey)} draft={veniceKeyDraft} busy={veniceBusy === "key"} onChange={setVeniceKeyDraft} onSave={() => handleSaveKey("venice", veniceKeyDraft.trim())} onClear={() => handleSaveKey("venice", null)}
                extra={<button type="button" disabled={veniceBusy === "test" || profile !== "privateCloud"} className="cloak-btn-secondary inline-flex items-center gap-1.5" onClick={async () => { setVeniceBusy("test"); setVeniceError(null); try { const r = await cloakIpc.testVeniceConnection(); setVeniceCheck(r); onAnnounce(r.summary); } catch (e) { setVeniceError(String(e)); } finally { setVeniceBusy(null); } }}><RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${veniceBusy === "test" ? "animate-spin" : ""}`} />{veniceBusy === "test" ? "Testing…" : "Test Key"}</button>} />
              <VeniceAccountCreditSection hasVeniceKey={Boolean(creds?.hasVeniceKey)} canReachCloud={profile === "privateCloud"} credit={veniceCredit} refreshing={refreshingBalances} onRefresh={() => void refreshBalances()} />
              {termsAccepted ? (
                <div className="flex flex-wrap items-center justify-between gap-2 border-t border-hairline pt-2 text-[12px]">
                  <div className="flex flex-wrap items-center gap-2 tabular-nums"><span className="text-sec">Venice x402 wallet credit (Base USDC):</span><span className="font-semibold">{veniceCredit?.walletCreditUsd != null ? dollarsToCents(veniceCredit.walletCreditUsd) : (veniceCredit?.walletCreditStop ?? "Not read")}</span>{veniceCredit?.walletBaseUsdcMicro != null && <span className="text-muted">· Base USDC: {formatMicroUsd(veniceCredit.walletBaseUsdcMicro)}</span>}</div>
                  <button type="button" onClick={() => setModal("veniceTopUp")} className="cloak-btn-secondary">Top Up…</button>
                </div>
              ) : termsPromptBanner}
              {veniceError && <p role="alert" className="text-[12px] text-err">{veniceError}</p>}
              {veniceCheck && (
                <div className={`rounded-[8px] p-3 space-y-2 text-[12px] ${veniceCheck.ok ? "cloak-tone-ok" : "cloak-tone-warn"}`}>
                  <div className="flex flex-wrap items-center justify-between gap-2"><span className="font-semibold">{veniceCheck.summary}</span><div className="flex items-center gap-2 tabular-nums"><StatusPill tone={veniceCheck.viaTor ? "green" : "neutral"}>{veniceCheck.viaTor ? "Tor on" : "Tor off"}</StatusPill>{veniceCheck.ok && <span className="text-sec">{veniceCheck.modelCount} models · {veniceCheck.latencyMs}ms</span>}</div></div>
                  {veniceCheck.sampleModels.length > 0 && <div className="flex flex-wrap gap-1.5">{veniceCheck.sampleModels.map((m) => <code key={m} className="font-mono-cloak rounded border border-hairline bg-card px-2 py-0.5 text-[11px]">{m}</code>)}</div>}
                </div>
              )}
            </ProviderCard>
          )}

          {activeTab === "surplus" && (
            <div className="space-y-4">
              <SurplusProviderSection state={state} creds={creds} surplusWallet={wallets.find((w) => w.kind === "surplus") ?? null} canReachCloud={profile === "privateCloud"} onStateUpdated={onStateUpdated} onCredentialsUpdated={(u) => { setCreds(u); onCredentialsUpdated(u); }}
                onCreateSurplusWallet={() => { setNewWallet({ kind: "surplus", label: "Surplus Base Wallet", busy: false, error: null }); setModal("createWallet"); }} onShowWalletQr={(w) => setQrTarget({ title: w.label, address: w.address, assetHint: VAULT_WALLET_KIND_META[w.kind].asset })} onRevealWalletKey={setRevealKeyWallet} onAnnounce={onAnnounce} />
              <Disclosure title={`Connection · ${fw.tokenTor ? "Tor" : "Direct"}`} open={Boolean(openAdvanced.surplus)} onToggle={() => toggleAdv("surplus")}>
                <ToggleRow title="Route through Tor" description="Hides your IP from Boundless, Venice, and Surplus (off uses faster direct HTTPS)." disabled={profile !== "privateCloud"} checked={fw.tokenTor} onChange={(tokenTor) => void onUpdateRule({ tokenTor })} />
              </Disclosure>
            </div>
          )}

          {(activeTab === "prime_inference" || activeTab === "openrouter" || activeTab === "engy" || activeTab === "deepinfra" || activeTab === "akashml" || activeTab === "chutes") && (() => {
            const def = providerDefs.find((d) => d.id === activeTab);
            const hasKey = Boolean(creds?.configuredProviders?.includes(activeTab));
            const saveCompat = async (val: string | null) => {
              setCompatBusy(true); setCompatNote(null);
              try { const next = await cloakIpc.setProviderApiKey(activeTab, val); setCreds(next); onCredentialsUpdated(next); setCompatDraft(""); onAnnounce(val ? "Provider key saved" : "Provider key cleared"); }
              catch (e) { setCompatNote(errText(e)); } finally { setCompatBusy(false); }
            };
            const disclaimer = activeTab === "prime_inference" ? "This cap is enforced locally by Regents Cloak. Prime Inference API keys do not expose an automatic remote spend cap; review billing in your Prime Intellect account."
              : activeTab === "chutes" ? `Standard HTTPS — selecting a TEE model here does NOT enable client-side encryption.${state.platform === "windows" ? " Chutes Attested E2EE is unavailable on Windows." : ""}` : null;
            return (
              <ProviderCard title={def?.displayName ?? activeTab} rail={def?.baseUrl ?? ""} summary={activeTab === "prime_inference" ? "Prime Hosted vs Prime Gateway models are kept strictly separate. Local spend caps are enforced on-device." : activeTab === "openrouter" ? "Hard provider allowlist (allow_fallbacks: false), plugins disabled by default, zero attribution headers by default, honest ZDR/Safety Retention disclosure." : activeTab === "engy" ? "Independent ZDR, region, and TOPLOC proof toggles. Fails closed on 503; TOPLOC proofs are tagged unverified." : activeTab === "akashml" ? "Direct AkashML host. Transient inputs with up to 30-day error-log exception; verification status: none." : activeTab === "chutes" ? "Standard HTTPS is strictly separated from Attested ML-KEM-768 E2EE (zero silent fallback to HTTPS)." : "Direct OpenAI-compatible serving host with no gateway intermediary."}
                status={hasKey ? <StatusPill tone="green" icon={<KeyRound aria-hidden="true" className="h-3 w-3" />}>Key saved</StatusPill> : <StatusPill tone="neutral">No key saved</StatusPill>}
                advancedOpen={Boolean(openAdvanced[activeTab])} onToggleAdvanced={() => toggleAdv(activeTab)}
                advancedContent={
                  <div className="space-y-3">
                    {activeTab === "prime_inference" && <>
                      <ToggleRow title="Show Prime Gateway models" description="Shows third-party gateway models alongside Prime Hosted models (labeled separately)." checked={state.primeShowGatewayModels ?? true} onChange={(v) => void cloakIpc.updateSettings({ primeShowGatewayModels: v }).then(onStateUpdated)} />
                      <ToggleRow bordered title="Route Prime through Tor (experimental)" description="Off by default. Hides your IP via Sealed VM Tor." disabled={profile !== "privateCloud"} checked={state.primeTor ?? false} onChange={(v) => void cloakIpc.updateSettings({ primeTor: v }).then(onStateUpdated)} />
                      <div className="flex gap-2 items-center"><input value={primeTeamDraft} onChange={(e) => setPrimeTeamDraft(e.target.value)} placeholder="Optional X-Prime-Team-ID" className="cloak-input flex-1" /><button type="button" className="cloak-btn-secondary" onClick={() => void cloakIpc.updateSettings({ primeTeamId: primeTeamDraft.trim() || null }).then(onStateUpdated)}>Save Team ID</button></div>
                    </>}
                    {activeTab === "openrouter" && <>
                      <ToggleRow title="Request ZDR endpoints" description="Sets provider.zdr = true. Verify Safety Retention is disabled in your OpenRouter account for strict ZDR." checked={state.openrouterRequireZdr ?? false} onChange={(v) => void cloakIpc.updateSettings({ openrouterRequireZdr: v }).then(onStateUpdated)} />
                      <div className="flex gap-2 items-center"><input value={orHostsDraft} onChange={(e) => setOrHostsDraft(e.target.value)} placeholder="Hard host allowlist (comma-separated, allow_fallbacks: false)" className="cloak-input flex-1" /><button type="button" className="cloak-btn-secondary" onClick={() => void cloakIpc.updateSettings({ openrouterAllowedHosts: orHostsDraft.split(",").map((s) => s.trim()).filter(Boolean) }).then(onStateUpdated)}>Save Allowlist</button></div>
                      <button type="button" className="cloak-btn-secondary" onClick={() => void cloakIpc.startOpenRouterPkce(45123).then((p) => setCompatNote(`OpenRouter PKCE ready: ${p.authUrl}`)).catch((e) => setCompatNote(errText(e)))}>Connect via OpenRouter PKCE…</button>
                    </>}
                    {activeTab === "engy" && <>
                      <ToggleRow title="Require Certified ZDR (fail-closed 503)" description="Refuses to relax constraints if no eligible ZDR worker is available." checked={state.engyRequireZdr ?? false} onChange={(v) => void cloakIpc.updateSettings({ engyRequireZdr: v }).then(onStateUpdated)} />
                      <ToggleRow bordered title="Request TOPLOC proof (unverified)" description="Requests TOPLOC receipt metadata; verifying TOPLOC requires rerunning the model on suitable hardware." checked={state.engyRequestToploc ?? false} onChange={(v) => void cloakIpc.updateSettings({ engyRequestToploc: v }).then(onStateUpdated)} />
                      <div className="flex gap-2 items-center"><input value={engyRegionsDraft} onChange={(e) => setEngyRegionsDraft(e.target.value)} placeholder="Allowed regions (comma-separated, e.g. eu-west, us-east)" className="cloak-input flex-1" /><button type="button" className="cloak-btn-secondary" onClick={() => void cloakIpc.updateSettings({ engyAllowedRegions: engyRegionsDraft.split(",").map((s) => s.trim()).filter(Boolean) }).then(onStateUpdated)}>Save Regions</button></div>
                    </>}
                    {activeTab !== "prime_inference" && activeTab !== "openrouter" && activeTab !== "engy" && <p className="text-[12px] text-sec">Origin-pinned direct HTTPS transport (`redirect::Policy::none()`). Interrupted streams mark usage CostPending/unresolved.</p>}
                  </div>
                }>
                {def && <PrivacyFactMatrix def={def} disclaimer={disclaimer} />}
                <ApiKeyForm id={`${activeTab}-api-key`} label={`${def?.displayName ?? activeTab} API key`} hasKey={hasKey} draft={compatDraft} busy={compatBusy} onChange={setCompatDraft} onSave={() => saveCompat(compatDraft.trim())} onClear={() => saveCompat(null)} />
                {compatNote && <p className="text-[12px] text-sec break-all">{compatNote}</p>}
              </ProviderCard>
            );
          })()}

          {activeTab === "zkapi" && (
            <ProviderCard title="Anon Inference (zkAPI)" rail="Ethereum Mainnet ETH · unlinkable ZK proofs" summary={`Runs in a sealed virtual machine on this ${deviceNoun(state.platform)} with no network card of its own. All its traffic goes over Tor, and its payment disk is encrypted.`}
              status={phase3Status?.zkapiReady ? <StatusPill tone="green" icon={<ShieldCheck aria-hidden="true" className="h-3 w-3" />}>zkAPI Ready</StatusPill> : <StatusPill tone="amber" icon={<Lock aria-hidden="true" className="h-3 w-3" />}>{phase3Status?.vmState === "running" ? "VM running · zkAPI unavailable" : "VM stopped"}</StatusPill>}
              advancedOpen={Boolean(openAdvanced.zkapi)} onToggleAdvanced={() => toggleAdv("zkapi")}
              advancedContent={
                <div className="space-y-3">
                  {phase3Status?.torBinaryPath && <p className="font-mono-cloak text-[11.5px] truncate text-muted">Tor: {phase3Status.torBinaryPath}</p>}
                  <ToggleRow title="Cover traffic" description={`Fetches random public pages over Tor to blur prompt timing. Always on for zkAPI (${phase3Status?.coverTargetCount ?? 0} pages loaded).`} disabled={profile !== "privateCloud"} checked={fw.cover} onChange={(cover) => void onUpdateRule({ cover })} />
                  {phase3Status && (
                    <div className="space-y-1">
                      <p className="text-[12.5px] font-medium">Technical details</p>
                      <p className="font-mono-cloak text-[11.5px] break-words select-text text-muted">Tor: {phase3Status.torSummary}</p>
                      <p className="font-mono-cloak text-[11.5px] break-words select-text text-muted">Sealed VM: {phase3Status.vmSummary}</p>
                      {memory && <p className="font-mono-cloak text-[11.5px] break-words select-text text-muted">Memory: {memoryDetail(memory)}</p>}
                    </div>
                  )}
                </div>
              }>
              <SubtlePanel className="p-3.5 space-y-2.5">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex flex-wrap items-center gap-2"><span className="text-[13px] font-semibold">Tor</span><StatusPill tone={phase3Status?.torState === "running" ? "green" : phase3Status?.torState === "error" ? "red" : "neutral"}>{phase3Status?.torState === "running" ? "Connected" : phase3Status?.torState === "bootstrapping" ? `Connecting ${phase3Status.torBootstrapPercent}%` : "Stopped"}</StatusPill></div>
                  <DaemonToggleBtn running={phase3Status?.torState === "running"} busy={Boolean(daemonBusy.tor)} disabled={Boolean(daemonBusy.tor) || (torStop !== null && !torStop.startAgain)} stopLabel="Stop Tor" startLabel={torStop?.startAgain ? "Start Again" : "Start Tor"} onClick={() => void handleToggleDaemon("tor")} />
                </div>
                <div className="space-y-1">
                  <ProgressBar percent={phase3Status?.torBootstrapPercent ?? 0} label="Tor connection progress" />
                  <div className="flex items-start justify-between gap-3 text-[11.5px]">
                    <p className="h-12 min-w-0 leading-4 line-clamp-3 text-sec" title={torWords}>{torStop ? <><span className="font-medium text-ink">{torStop.title}</span> {torStop.remedy}</> : torWords}</p>
                    <span className="inline-flex shrink-0 items-center gap-1 leading-4 font-medium text-ok"><Lock aria-hidden="true" className="h-3 w-3" />Cover traffic always on ({phase3Status?.coverTargetCount ?? 0} pages)</span>
                  </div>
                </div>
              </SubtlePanel>
              <SubtlePanel className="p-3.5 space-y-3">
                <div className="flex items-start justify-between gap-3">
                  <div className="min-w-0 flex-1 space-y-1">
                    <p className="text-[13px] font-semibold">Sealed VM</p>
                    <p className="h-12 text-[11.5px] leading-4 line-clamp-3 text-sec" title={vmWords}>{vmStop ? <><span className="font-medium text-ink">{vmStop.title}</span> {vmStop.remedy}</> : vmWords}</p>
                    <p className="flex items-center gap-2 text-[11.5px] leading-4"><span className="text-sec">Memory</span><span className="font-medium">{memory ? (memory.total === null ? "Can't be measured" : memoryText(memory.total)) : "Measuring…"}</span></p>
                    <p className="flex items-center gap-2 text-[11.5px] leading-4"><span className="text-sec">Last check</span><span className="font-medium">{lastCheckText(phase3Status?.vmLastCheck ?? null)}</span></p>
                  </div>
                  <DaemonToggleBtn running={phase3Status?.vmState === "running"} busy={Boolean(daemonBusy.vm)} disabled={Boolean(daemonBusy.vm) || (phase3Status?.vmState !== "running" && !preflight?.ready)} stopLabel="Stop VM" startLabel={vmStop?.startAgain ? "Start Again" : "Start Sealed VM"} onClick={() => void handleToggleDaemon("vm")} />
                </div>
                {(preflight?.checks.length ?? 0) > 0 && (
                  <ul className="grid gap-1.5 sm:grid-cols-2">
                    {preflight!.checks.map((item) => (
                      <li key={item.id} className="flex items-start gap-2 rounded-[6px] border border-hairline bg-card px-2.5 py-2 text-[11.5px]">
                        {item.ok ? <CheckCircle2 aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0 text-ok" /> : <XCircle aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0 text-warn" />}
                        <div className="min-w-0"><p className="font-medium leading-tight">{item.label}</p><p className="truncate text-[11px] text-muted">{item.detail}</p></div>
                      </li>
                    ))}
                  </ul>
                )}
                {preflight && !preflight.ready && state.platform === "linux" ? (
                  <div className="space-y-1.5"><p className="text-[11.5px] font-medium text-warn">Linux KVM sealed microVM requires unprivileged <code className="font-mono-cloak">/dev/kvm</code> access. Grant your user KVM access with:</p><CopySnippet value='sudo usermod -aG kvm "$USER"' label="Linux KVM group command" onCopied={onAnnounce} /></div>
                ) : preflight && !preflight.ready && preflight.remediationPowershell && (
                  <div className="space-y-1.5"><p className="text-[11.5px] font-medium text-warn">{state.platform === "linux" ? "To enable KVM / Firecracker for the Sealed VM on Linux, run:" : "To turn on Hyper-V and Virtual Machine Platform, run this in PowerShell as administrator:"}</p><CopySnippet value={preflight.remediationPowershell} label={state.platform === "linux" ? "KVM setup command" : "Hyper-V PowerShell command"} onCopied={onAnnounce} /></div>
                )}
                {phase3Error && <p role="alert" className="text-[12px] text-err">{phase3Error}</p>}
              </SubtlePanel>
              {termsAccepted ? (
                <ZkApiFundsSection vmRunning={phase3Status?.vmState === "running"} stop={cloudStop?.stop ?? null} starting={Boolean(cloudStop?.part === "tor" ? daemonBusy.tor : daemonBusy.vm)}
                  onStartAgain={() => void handleToggleDaemon(cloudStop?.part === "tor" ? "tor" : "vm")} autoWithdraw={state.autoWithdrawBeforeExpiry} onStateUpdated={onStateUpdated} onBalancesChanged={refreshBalances}
                  onShowQr={(title, address, assetHint) => setQrTarget({ title, address, assetHint })} onAnnounce={onAnnounce} />
              ) : termsPromptBanner}
            </ProviderCard>
          )}
        </>
      )}

      <BridgeModal open={modal === "bridge"} securityProfile={profile} balances={balances} onClose={() => setModal(null)} onBalancesChanged={async () => { await refreshBalances(); }} onAnnounce={onAnnounce} />
      <ArcTransfersModal open={modal === "arc"} veniceAddress={wallets.find((w) => w.kind === "venice")?.address ?? null} onBalancesChanged={refreshBalances} onAnnounce={onAnnounce} onClose={() => setModal(null)} />
      <VeniceTopUpModal open={modal === "veniceTopUp"} credit={veniceCredit} uncertainTopUp={state.veniceUncertainTopUp ?? null} onStateUpdated={onStateUpdated} onRefresh={refreshBalances} onAnnounce={onAnnounce} onClose={() => setModal(null)} />
      <NearTracesModal open={modal === "traces"} chats={chats} onOpenChat={onOpenChat} onAnnounce={onAnnounce} onClose={() => setModal(null)} />
      <WalletTermsModal open={modal === "terms"} acceptedAt={state.walletTermsAcceptedAt} onClose={() => setModal(null)} />
      <WalletQrModal open={qrTarget !== null} title={qrTarget?.title ?? ""} address={qrTarget?.address ?? ""} assetHint={qrTarget?.assetHint ?? ""} onAnnounce={onAnnounce} onClose={() => setQrTarget(null)} />
      <PrivateKeyRevealModal wallet={revealKeyWallet} onAnnounce={onAnnounce} onClose={() => setRevealKeyWallet(null)} />

      <Modal open={modal === "createWallet"} title="New Wallet" subtitle={`Creates a new wallet, encrypted to ${secretAccountLabel(state.platform)} right away.`} onClose={() => setModal(null)}>
        <form className="space-y-4" onSubmit={async (e) => {
          e.preventDefault(); if (!newWallet.label.trim()) return setNewWallet((w) => ({ ...w, error: "Enter a label for this wallet." }));
          setNewWallet((w) => ({ ...w, busy: true, error: null }));
          try { const created = await cloakIpc.createLocalWallet(newWallet.kind, newWallet.label.trim()); await refreshCloudState(); setModal(null); onAnnounce(`Created ${created.label} (${VAULT_WALLET_KIND_META[created.kind].label})`); }
          catch (err) { setNewWallet((w) => ({ ...w, busy: false, error: String(err) })); }
        }}>
          <FormRow label="Network" htmlFor="wallet-kind-select"><select id="wallet-kind-select" value={newWallet.kind} onChange={(e) => setNewWallet((w) => ({ ...w, kind: e.target.value as VaultWalletKind }))} className="cloak-input w-full">{(["venice", "surplus", "tempo", "arc", "zkapi"] as VaultWalletKind[]).map((k) => <option key={k} value={k}>{VAULT_WALLET_KIND_META[k].label} · {VAULT_WALLET_KIND_META[k].asset}</option>)}</select></FormRow>
          <FormRow label="Wallet label" htmlFor="wallet-label-input" error={newWallet.error}><input id="wallet-label-input" type="text" data-autofocus value={newWallet.label} onChange={(e) => setNewWallet((w) => ({ ...w, label: e.target.value }))} placeholder="e.g. Workstation Base Wallet" className="cloak-input w-full" /></FormRow>
          <ConfirmActionBar confirmLabel="Create Wallet" busyLabel="Creating…" busy={newWallet.busy} submitType="submit" onCancel={() => setModal(null)} />
        </form>
      </Modal>
      <Modal open={modal === "exportVault"} title="Export Backup" subtitle="Opens in Regents Cloak on Mac, Windows, or Linux. Cloak cannot recover a forgotten passphrase." onClose={() => setModal(null)}>
        {exp.res ? (
          <div className="space-y-4">
            <AlertBanner tone="ok" title={exp.res.summary}><p className="font-mono-cloak text-[11.5px] break-all">Path: {exp.res.path}</p><p className="font-mono-cloak text-[11.5px] text-sec">Fingerprint: {exp.res.sha256Prefix} · {plural(exp.res.entryCount, "wallet", "wallets")}</p></AlertBanner>
            <div className="flex justify-end"><button type="button" onClick={() => setModal(null)} className="cloak-btn-primary">Done</button></div>
          </div>
        ) : (
          <form className="space-y-4" onSubmit={async (e) => {
            e.preventDefault();
            if (exp.pass.length < 12) return setExp((x) => ({ ...x, error: "Passphrase must be at least 12 characters." }));
            if (exp.pass !== exp.confirm) return setExp((x) => ({ ...x, error: "Passphrases do not match." }));
            if (!exp.path.trim()) return setExp((x) => ({ ...x, error: "Choose where to save the backup." }));
            setExp((x) => ({ ...x, busy: true, error: null }));
            try { const res = await cloakIpc.exportCloakvault(exp.pass, exp.path.trim()); setExp((x) => ({ ...x, busy: false, pass: "", confirm: "", res })); onAnnounce(res.summary); }
            catch (err) { setExp((x) => ({ ...x, busy: false, error: String(err) })); }
          }}>
            <FormRow label="Destination file" htmlFor="export-vault-path"><div className="flex gap-2"><input id="export-vault-path" type="text" value={exp.path} onChange={(e) => setExp((x) => ({ ...x, path: e.target.value }))} className="cloak-input font-mono-cloak flex-1" /><button type="button" onClick={async () => { const c = await saveVaultDialog(); if (c) setExp((x) => ({ ...x, path: c })); }} className="cloak-btn-secondary inline-flex items-center gap-1"><FolderOpen aria-hidden="true" className="h-3.5 w-3.5" />Browse…</button></div></FormRow>
            <FormRow label="Backup passphrase (minimum 12 characters)" htmlFor="export-vault-pass"><input id="export-vault-pass" type="password" autoComplete="new-password" value={exp.pass} onChange={(e) => setExp((x) => ({ ...x, pass: e.target.value }))} className="cloak-input w-full" /></FormRow>
            <FormRow label="Confirm passphrase" htmlFor="export-vault-pass-confirm" error={exp.error}><input id="export-vault-pass-confirm" type="password" autoComplete="new-password" value={exp.confirm} onChange={(e) => setExp((x) => ({ ...x, confirm: e.target.value }))} className="cloak-input w-full" /></FormRow>
            <ConfirmActionBar confirmLabel="Export Backup" busyLabel="Encrypting…" busy={exp.busy} submitType="submit" onCancel={() => setModal(null)} />
          </form>
        )}
      </Modal>
      <Modal open={modal === "importVault"} title="Import Backup" subtitle="Checked on this PC before any wallet is added." onClose={() => setModal(null)}>
        {imp.res ? (
          <div className="space-y-4">
            <AlertBanner tone="ok" title={`Imported ${plural(imp.res.importedCount, "wallet", "wallets")} into Cloak.`}>{imp.res.skippedDuplicates > 0 && <p className="text-sec">Skipped {plural(imp.res.skippedDuplicates, "duplicate wallet", "duplicate wallets")} already present on this PC.</p>}</AlertBanner>
            <div className="flex justify-end"><button type="button" onClick={() => setModal(null)} className="cloak-btn-primary">Done</button></div>
          </div>
        ) : (
          <div className="space-y-4">
            <form className="space-y-3.5" onSubmit={async (e) => {
              e.preventDefault();
              if (!imp.path.trim()) return setImp((x) => ({ ...x, error: "Choose a backup file." }));
              if (!imp.pass) return setImp((x) => ({ ...x, error: "Enter the backup passphrase." }));
              setImp((x) => ({ ...x, busy: true, error: null, res: null }));
              try { const inspect = await cloakIpc.inspectCloakvault(imp.path.trim(), imp.pass); setImp((x) => ({ ...x, busy: false, inspect })); }
              catch (err) { setImp((x) => ({ ...x, busy: false, inspect: null, error: String(err) })); }
            }}>
              <FormRow label="Backup file" htmlFor="import-vault-path"><div className="flex gap-2"><input id="import-vault-path" type="text" value={imp.path} onChange={(e) => setImp((x) => ({ ...x, path: e.target.value, inspect: null }))} placeholder={state.platform === "linux" ? "/home/you/Downloads/regents-cloak-backup.cloakvault" : "C:\\Users\\you\\Downloads\\regents-cloak-backup.cloakvault"} className="cloak-input font-mono-cloak flex-1" /><button type="button" onClick={async () => { const c = await openVaultDialog(); if (c) setImp((x) => ({ ...x, path: c, inspect: null, res: null })); }} className="cloak-btn-secondary inline-flex items-center gap-1"><FolderOpen aria-hidden="true" className="h-3.5 w-3.5" />Browse…</button></div></FormRow>
              <FormRow label="Backup passphrase" htmlFor="import-vault-pass" error={imp.error}><input id="import-vault-pass" type="password" autoComplete="current-password" value={imp.pass} onChange={(e) => setImp((x) => ({ ...x, pass: e.target.value, inspect: null }))} className="cloak-input w-full" /></FormRow>
              {!imp.inspect && <ConfirmActionBar confirmLabel="Inspect Backup" busyLabel="Decrypting…" busy={imp.busy} submitType="submit" onCancel={() => setModal(null)} />}
            </form>
            {imp.inspect && (
              <div className="rounded-[8px] border border-strong bg-subtle p-3.5 space-y-3">
                <div className="flex items-center justify-between text-[12px]"><span className="font-semibold">Backup checked · {plural(imp.inspect.entries.length, "wallet", "wallets")}</span><span className="text-muted">Exported {formatRelativeTime(imp.inspect.exportedAt)}</span></div>
                <ul className="space-y-1.5">{imp.inspect.entries.map((e) => <li key={`${e.kind}-${e.address}`} className="rounded-[6px] border border-hairline bg-card px-2.5 py-2 text-[12px]"><div className="flex items-center justify-between gap-2"><span className="font-semibold">{e.label}</span><StatusPill tone="neutral">{VAULT_WALLET_KIND_META[e.kind].label}</StatusPill></div><p className="font-mono-cloak text-[11px] truncate text-sec">{e.address}</p></li>)}</ul>
                <ConfirmActionBar confirmLabel="Import into Cloak" busyLabel="Importing…" busy={imp.busy} onCancel={() => setModal(null)} onConfirm={async () => {
                  setImp((x) => ({ ...x, busy: true, error: null }));
                  try { const res = await cloakIpc.importCloakvault(imp.path.trim(), imp.pass); setImp((x) => ({ ...x, busy: false, pass: "", res })); setWallets(res.wallets); await refreshBalances(); onAnnounce(`Imported ${plural(res.importedCount, "wallet", "wallets")} (${plural(res.skippedDuplicates, "duplicate", "duplicates")} skipped)`); }
                  catch (err) { setImp((x) => ({ ...x, busy: false, error: String(err) })); }
                }} />
              </div>
            )}
          </div>
        )}
      </Modal>
    </div>
  );
}
