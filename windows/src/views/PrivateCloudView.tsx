import { useCallback, useEffect, useState, type ReactNode } from "react";
import {
  AlertCircle, ArrowLeftRight, CheckCircle2, Cloud, Download, FolderOpen, KeyRound, Lock,
  Play, Plus, QrCode, RefreshCw, ShieldCheck, Slash, Square, Upload, Wallet, XCircle,
} from "lucide-react";
import {
  VAULT_WALLET_KIND_META, dollarsToCents, firstStop, formatMicroUsd, formatRelativeTime,
  type AppStateSnapshot, type ChainBalanceSummaryDto, type FirewallRulePatch, type MemoryDto,
  type NearAttestationResultDto, type Phase3RuntimeStatusDto, type ProofFreshness,
  type ProviderCredentialsStatusDto, type StartupCheck, type VaultExportResultDto,
  type VaultImportResultDto, type VaultInspectResultDto, type VaultWalletDto,
  type VaultWalletKind, type VeniceConnectionCheckDto, type VeniceCreditBalanceDto, type VenicePays,
} from "../types/cloak";
import type { Chat } from "../lib/chatHistory";
import { cloakIpc, openVaultDialog, plural, saveVaultDialog } from "../lib/ipc";
import { deviceNoun, secretAccountLabel } from "../lib/platform";
import { BOUNDLESS_DEFAULT_MODEL, NEAR_CATALOG, NEAR_DEFAULT_MODEL } from "../lib/models";
import { CopySnippet, Disclosure, Modal, SegmentedControl, StatusPill } from "../components/Controls";
import { AlertBanner, ConfirmActionBar, CopyButton, FormRow, MetricStrip, SectionCard, SubtlePanel, ToggleRow } from "../components/primitives";
import { BridgeModal } from "../components/BridgeModal";
import { CloudSpendActivitySection } from "../components/CloudSpendActivitySection";
import { NearTracesModal } from "../components/NearTracesModal";
import { SurplusProviderSection } from "../components/SurplusProviderSection";
import { VeniceAccountCreditSection } from "../components/VeniceAccountCreditSection";
import { WalletTermsGateCard, WalletTermsModal } from "../components/WalletTermsGate";
import { ArcTransfersModal, PrivateKeyRevealModal, fundsErrorText, VeniceTopUpModal, WalletQrModal, ZkApiFundsSection } from "../components/FundsModals";

const PROOF_FRESHNESS: Array<{ value: ProofFreshness; label: string }> = [
  { value: "everyMessage", label: "Every message" },
  { value: "tenMinutes", label: "10 minutes" },
  { value: "oneHour", label: "1 hour" },
];

const lastCheckText = (check: StartupCheck | null) =>
  !check ? "Not yet" : `${check.passed ? "Passed" : "Failed"} at ${new Date(check.at).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" })}`;

const memoryText = (bytes: number) => {
  const unit = bytes < 1024 ** 2 ? 0 : bytes < 1024 ** 3 ? 1 : 2;
  return `${(bytes / 1024 ** (unit + 1)).toLocaleString(undefined, { maximumFractionDigits: unit })} ${["KB", "MB", "GB"][unit]}`;
};

const memoryDetail = (m: MemoryDto) =>
  `${m.parts.map((p) => `${p.name} ${p.bytes === null ? "cannot be read" : memoryText(p.bytes)}`).join(", ")}; ${m.total === null ? "no total, as a part cannot be read" : `${memoryText(m.total)} in all`}`;

interface PrivateCloudViewProps {
  state: AppStateSnapshot; chats: Chat[]; phase3Status: Phase3RuntimeStatusDto | null;
  onStateUpdated: (next: AppStateSnapshot) => void;
  onPhase3StatusUpdated: (next: Phase3RuntimeStatusDto) => void;
  onCredentialsUpdated: (next: ProviderCredentialsStatusDto) => void;
  onUpdateRule: (patch: FirewallRulePatch) => Promise<void>;
  onSetVeniceAllTiers: (on: boolean) => Promise<void>;
  onSetProofFreshness: (freshness: ProofFreshness) => Promise<void>;
  onOpenGeneral: () => void; onOpenChat: (chatId: string) => void; onAnnounce: (msg: string) => void;
}

function ApiKeyForm({
  id, label, hasKey, draft, busy, onChange, onSave, onClear, extra,
}: {
  id: string; label: string; hasKey: boolean; draft: string; busy: boolean;
  onChange: (v: string) => void; onSave: () => Promise<void>; onClear: () => Promise<void>; extra?: ReactNode;
}) {
  return (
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
}

function ProviderCard({ title, rail, summary, status, advancedOpen, onToggleAdvanced, advancedContent, children }: {
  title: string; rail: string; summary: string; status: ReactNode;
  advancedOpen: boolean; onToggleAdvanced: () => void; advancedContent: ReactNode; children?: ReactNode;
}) {
  return (
    <section className="cloak-card p-5 space-y-3.5">
      <div className="flex flex-wrap items-start justify-between gap-2">
        <div>
          <h2 className="text-[15px] font-semibold tracking-tight">{title}</h2>
          <p className="text-[12px] text-muted">{rail}</p>
        </div>
        {status}
      </div>
      <p className="text-[12.5px] leading-relaxed text-sec">{summary}</p>
      {children}
      <Disclosure title="Advanced" open={advancedOpen} onToggle={onToggleAdvanced}>{advancedContent}</Disclosure>
    </section>
  );
}

export function PrivateCloudView({
  state, chats, phase3Status, onStateUpdated, onPhase3StatusUpdated, onCredentialsUpdated,
  onUpdateRule, onSetVeniceAllTiers, onSetProofFreshness, onOpenGeneral, onOpenChat, onAnnounce,
}: PrivateCloudViewProps) {
  const [openAdvanced, setOpenAdvanced] = useState<Record<string, boolean>>({});
  const [creds, setCreds] = useState<ProviderCredentialsStatusDto | null>(null);
  const [wallets, setWallets] = useState<VaultWalletDto[]>([]);
  const [balances, setBalances] = useState<ChainBalanceSummaryDto | null>(null);
  const [refreshingBalances, setRefreshingBalances] = useState(false);
  const [showBridgeModal, setShowBridgeModal] = useState(false);
  const [showArcModal, setShowArcModal] = useState(false);
  const [showTracesModal, setShowTracesModal] = useState(false);
  const [showTermsModal, setShowTermsModal] = useState(false);
  const [qrTarget, setQrTarget] = useState<{ title: string; address: string; assetHint: string } | null>(null);
  const [revealKeyWallet, setRevealKeyWallet] = useState<VaultWalletDto | null>(null);
  const [veniceCredit, setVeniceCredit] = useState<VeniceCreditBalanceDto | null>(null);
  const [showVeniceTopUp, setShowVeniceTopUp] = useState(false);
  const [boundlessNote, setBoundlessNote] = useState<{ text: string; error: boolean } | null>(null);

  const [torBusy, setTorBusy] = useState(false);
  const [vmBusy, setVmBusy] = useState(false);
  const [phase3Error, setPhase3Error] = useState<string | null>(null);
  const [memory, setMemory] = useState<MemoryDto | null>(null);

  const [nearKeyDraft, setNearKeyDraft] = useState("");
  const [savingNearKey, setSavingNearKey] = useState(false);
  const [nearModel, setNearModel] = useState(NEAR_DEFAULT_MODEL);
  const [verifyingNear, setVerifyingNear] = useState(false);
  const [nearProof, setNearProof] = useState<NearAttestationResultDto | null>(null);
  const [nearError, setNearError] = useState<string | null>(null);

  const [veniceKeyDraft, setVeniceKeyDraft] = useState("");
  const [savingVeniceKey, setSavingVeniceKey] = useState(false);
  const [testingVenice, setTestingVenice] = useState(false);
  const [veniceCheck, setVeniceCheck] = useState<VeniceConnectionCheckDto | null>(null);
  const [veniceError, setVeniceError] = useState<string | null>(null);

  const [showCreateWallet, setShowCreateWallet] = useState(false);
  const [newWalletKind, setNewWalletKind] = useState<VaultWalletKind>("venice");
  const [newWalletLabel, setNewWalletLabel] = useState("");
  const [walletBusy, setWalletBusy] = useState(false);
  const [walletError, setWalletError] = useState<string | null>(null);

  const [showExportModal, setShowExportModal] = useState(false);
  const [exportPath, setExportPath] = useState("regents-cloak-backup.cloakvault");
  const [exportPass, setExportPass] = useState("");
  const [exportPassConfirm, setExportPassConfirm] = useState("");
  const [exportBusy, setExportBusy] = useState(false);
  const [exportError, setExportError] = useState<string | null>(null);
  const [exportResult, setExportResult] = useState<VaultExportResultDto | null>(null);

  const [showImportModal, setShowImportModal] = useState(false);
  const [importPath, setImportPath] = useState("");
  const [importPass, setImportPass] = useState("");
  const [importBusy, setImportBusy] = useState(false);
  const [importError, setImportError] = useState<string | null>(null);
  const [inspectResult, setInspectResult] = useState<VaultInspectResultDto | null>(null);
  const [importResult, setImportResult] = useState<VaultImportResultDto | null>(null);

  const fw = state.firewallSnapshot, profile = state.securityProfile, termsAccepted = state.walletTermsAccepted;

  const refreshBalances = useCallback(async (): Promise<VeniceCreditBalanceDto | null> => {
    const canReadVenice = profile === "privateCloud" && (termsAccepted || Boolean(creds?.hasVeniceKey));
    if (!termsAccepted && !canReadVenice) return null;
    setRefreshingBalances(true);
    try {
      const [next, vCredit] = await Promise.all([
        termsAccepted ? cloakIpc.getWalletBalances().catch(() => null) : Promise.resolve(null),
        canReadVenice ? cloakIpc.getVeniceCreditBalance().catch(() => null) : Promise.resolve(null),
      ]);
      if (next) setBalances(next);
      if (vCredit) setVeniceCredit(vCredit);
      return vCredit;
    } catch { return null; }
    finally { setRefreshingBalances(false); }
  }, [termsAccepted, profile, creds?.hasVeniceKey]);

  const refreshCloudState = useCallback(async () => {
    const [status, list, bal, p3] = await Promise.all([
      cloakIpc.getProviderCredentialsStatus(),
      cloakIpc.listVaultWallets(),
      termsAccepted ? cloakIpc.getWalletBalances().catch(() => null) : Promise.resolve(null),
      cloakIpc.getPhase3RuntimeStatus().catch(() => null),
    ]);
    const vCredit = profile === "privateCloud" && (termsAccepted || status.hasVeniceKey)
      ? await cloakIpc.getVeniceCreditBalance().catch(() => null) : null;
    setCreds(status); onCredentialsUpdated(status); setWallets(list);
    if (bal) setBalances(bal);
    if (vCredit) setVeniceCredit(vCredit);
    if (p3) onPhase3StatusUpdated(p3);
  }, [onCredentialsUpdated, onPhase3StatusUpdated, termsAccepted, profile]);

  useEffect(() => { void refreshCloudState(); }, [refreshCloudState, profile, termsAccepted]);

  useEffect(() => {
    let live = true, timer: number | undefined;
    const read = () => {
      cloakIpc.readMemory()
        .then((n) => { if (live) setMemory(n); }, (err) => { if (live) setPhase3Error(String(err)); })
        .finally(() => { if (live) timer = window.setTimeout(read, 3000); });
    };
    read();
    return () => { live = false; window.clearTimeout(timer); };
  }, []);

  const toggleAdv = (id: string) => setOpenAdvanced((p) => ({ ...p, [id]: !p[id] }));

  const handleToggleDaemon = async (kind: "tor" | "vm") => {
    const setBusy = kind === "tor" ? setTorBusy : setVmBusy;
    const running = kind === "tor" ? phase3Status?.torState === "running" : phase3Status?.vmState === "running";
    setBusy(true); setPhase3Error(null);
    try {
      const next = kind === "tor"
        ? (running ? await cloakIpc.stopTorDaemon() : await cloakIpc.startTorDaemon())
        : (running ? await cloakIpc.stopZkapiVm() : await cloakIpc.startZkapiVm());
      onPhase3StatusUpdated(next);
      onAnnounce(running ? (kind === "tor" ? "Tor stopped" : "Sealed VM stopped") : (kind === "tor" ? next.torSummary : next.vmSummary));
    } catch (err) {
      const refreshed = await cloakIpc.getPhase3RuntimeStatus();
      onPhase3StatusUpdated(refreshed);
      if (!(kind === "tor" ? refreshed.torStop : refreshed.vmStop)) setPhase3Error(String(err));
    } finally { setBusy(false); }
  };

  const handleSaveKey = async (kind: "near" | "venice", value: string | null) => {
    const setBusy = kind === "near" ? setSavingNearKey : setSavingVeniceKey;
    const setErr = kind === "near" ? setNearError : setVeniceError;
    setBusy(true); setErr(null);
    try {
      const updated = kind === "near" ? await cloakIpc.setNearApiKey(value) : await cloakIpc.setVeniceApiKey(value);
      setCreds(updated); onCredentialsUpdated(updated);
      if (kind === "near") { setNearKeyDraft(""); if (value === null) setNearProof(null); }
      else { setVeniceKeyDraft(""); if (value === null) setVeniceCheck(null); }
      onAnnounce(`${value ? "Saved" : "Cleared"} ${kind === "near" ? "NEAR AI" : "Venice API"} key`);
    } catch (err) { setErr(String(err)); }
    finally { setBusy(false); }
  };

  const handleCreateWallet = async (e: React.FormEvent) => {
    e.preventDefault(); setWalletError(null);
    const trimmed = newWalletLabel.trim();
    if (!trimmed) { setWalletError("Enter a label for this wallet."); return; }
    setWalletBusy(true);
    try {
      const created = await cloakIpc.createLocalWallet(newWalletKind, trimmed);
      await refreshCloudState(); setNewWalletLabel(""); setShowCreateWallet(false);
      onAnnounce(`Created ${created.label} (${VAULT_WALLET_KIND_META[created.kind].label})`);
    } catch (err) { setWalletError(String(err)); }
    finally { setWalletBusy(false); }
  };

  const handleExportVault = async (e: React.FormEvent) => {
    e.preventDefault(); setExportError(null);
    if (exportPass.length < 12) { setExportError("Passphrase must be at least 12 characters."); return; }
    if (exportPass !== exportPassConfirm) { setExportError("Passphrases do not match."); return; }
    if (!exportPath.trim()) { setExportError("Choose where to save the backup."); return; }
    setExportBusy(true);
    try {
      const res = await cloakIpc.exportCloakvault(exportPass, exportPath.trim());
      setExportResult(res); setExportPass(""); setExportPassConfirm(""); onAnnounce(res.summary);
    } catch (err) { setExportError(String(err)); }
    finally { setExportBusy(false); }
  };

  const handleInspectVault = async (e: React.FormEvent) => {
    e.preventDefault(); setImportError(null); setImportResult(null);
    if (!importPath.trim()) { setImportError("Choose a backup file."); return; }
    if (!importPass) { setImportError("Enter the backup passphrase."); return; }
    setImportBusy(true);
    try { setInspectResult(await cloakIpc.inspectCloakvault(importPath.trim(), importPass)); }
    catch (err) { setInspectResult(null); setImportError(String(err)); }
    finally { setImportBusy(false); }
  };

  const handleConfirmImport = async () => {
    setImportBusy(true); setImportError(null);
    try {
      const res = await cloakIpc.importCloakvault(importPath.trim(), importPass);
      setImportResult(res); setWallets(res.wallets); setImportPass(""); await refreshBalances();
      onAnnounce(`Imported ${plural(res.importedCount, "wallet", "wallets")} (${plural(res.skippedDuplicates, "duplicate", "duplicates")} skipped)`);
    } catch (err) { setImportError(String(err)); }
    finally { setImportBusy(false); }
  };

  const totalHeadline = balances ? (balances.isEthOnly ? `Total: ${balances.totalEthText ?? "0.0000 ETH"}` : `Total: ${balances.totalFormattedUsd}`) : "Total: $0.00";
  const secondaryEthText = balances && !balances.isEthOnly && balances.totalEthText ? balances.totalEthText : null;
  const cloudStop = phase3Status ? firstStop(phase3Status) : null;
  const torStop = phase3Status?.torStop ?? null, vmStop = phase3Status?.vmStop ?? null;
  const torWords = torStop ? `${torStop.title} ${torStop.remedy}` : (phase3Status?.torSummary ?? "Checking Tor status…");
  const vmWords = vmStop ? `${vmStop.title} ${vmStop.remedy}` : (phase3Status?.vmSummary ?? "Checking this PC…");
  const preflight = phase3Status?.hypervPreflight ?? null;
  const preflightChecklist = preflight?.checks ?? [];

  return (
    <div className="mx-auto max-w-[860px] space-y-5 pb-8">
      <header className="flex flex-wrap items-center justify-between gap-2">
        <h1 className="text-[22px] font-semibold tracking-tight">Cloud &amp; Funds</h1>
        {termsAccepted && <button type="button" onClick={() => setShowTermsModal(true)} className="cloak-btn-secondary text-[12px]">Terms &amp; Privacy</button>}
      </header>

      {profile === "localOnly" && (
        <AlertBanner
          tone="warn" role="status" icon={<Slash aria-hidden="true" className="h-4 w-4" />}
          title="Private Cloud is disabled with the ‘Local PC only’ security profile"
          actions={<button type="button" onClick={onOpenGeneral} className="cloak-btn-primary shrink-0">Open General…</button>}
        >
          <p className="text-sec">All cloud inference providers (Boundless, NEAR AI, Venice, and zkAPI) and cloud wallets are disabled.</p>
        </AlertBanner>
      )}

      {profile !== "localOnly" && !termsAccepted && <WalletTermsGateCard onAccepted={onStateUpdated} onAnnounce={onAnnounce} />}

      {profile !== "localOnly" && termsAccepted && (
        <section aria-label="Wallet balances by chain" className="cloak-card p-5 space-y-3">
          <div className="flex flex-wrap items-baseline justify-between gap-3">
            <div className="flex flex-wrap items-baseline gap-2">
              <span className="text-[22px] font-semibold tracking-tight tabular-nums">{totalHeadline}</span>
              {secondaryEthText && <span className="text-[13.5px] font-medium tabular-nums text-sec">+ {secondaryEthText}</span>}
            </div>
            <div className="flex flex-wrap items-center gap-2">
              {profile === "privateCloud" && (
                <>
                  <button type="button" onClick={() => setShowBridgeModal(true)} className="cloak-btn-primary inline-flex items-center gap-1.5"><ArrowLeftRight aria-hidden="true" className="h-3.5 w-3.5" />Bridge…</button>
                  <button type="button" onClick={() => setShowArcModal(true)} className="cloak-btn-secondary">Arc &amp; Gateway…</button>
                </>
              )}
              <button type="button" disabled={refreshingBalances} onClick={() => void refreshBalances()} aria-label="Refresh wallet balances" title="Refresh balances" className="cloak-btn-secondary inline-flex h-[31px] w-[31px] items-center justify-center p-0">
                <RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${refreshingBalances ? "animate-spin" : ""}`} />
              </button>
            </div>
          </div>

          {balances && balances.chains.length > 0 && (
            <div className="divide-y divide-hairline border-t border-hairline">
              {balances.chains.map((chain) => (
                <div key={chain.id} className="flex items-center justify-between gap-3 py-2.5">
                  <div className="min-w-0">
                    <div className="flex flex-wrap items-baseline gap-2">
                      <span className="text-[13.5px] font-medium">{chain.name}</span>
                      <span className="text-[12px] text-muted">{chain.assetLabel}</span>
                    </div>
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
      )}

      {/* 1. NEAR AI */}
      <ProviderCard
        title="NEAR AI" rail="NEAR AI Cloud API key · hardware TEE"
        summary="Cloak verifies the model key before encrypting the complete request. It accepts only an authenticated reply."
        status={(
          <div className="flex flex-wrap items-center gap-1.5">
            {creds?.hasNearKey ? <StatusPill tone="green" icon={<KeyRound aria-hidden="true" className="h-3 w-3" />}>Key saved</StatusPill> : <StatusPill tone="neutral">No key saved</StatusPill>}
            <StatusPill tone={creds?.nearSidecarAvailable ? "green" : "amber"} icon={<ShieldCheck aria-hidden="true" className="h-3 w-3" />}>{creds?.nearSidecarAvailable ? "Helper ready" : "Helper missing"}</StatusPill>
          </div>
        )}
        advancedOpen={Boolean(openAdvanced.near)} onToggleAdvanced={() => toggleAdv("near")}
        advancedContent={(
          <div className="space-y-3">
            {creds?.nearSidecarPath && <p className="font-mono-cloak text-[11.5px] truncate text-muted">Helper: {creds.nearSidecarPath}</p>}
            <ToggleRow title="Tor for NEAR AI" description={`Hides your IP from NEAR and Intel attestation servers (${creds?.torSocksAvailable ? "Tor ready" : "needs Tor"}).`} disabled={profile !== "privateCloud"} checked={fw.nearTor} onChange={(nearTor) => void onUpdateRule({ nearTor })} />
            <ToggleRow title="Require NEAR response signature" description="Blocks NEAR replies that arrive unsigned. Replies with a bad signature are always blocked." disabled={profile !== "privateCloud"} checked={fw.nearRequireSignature} onChange={(nearRequireSignature) => void onUpdateRule({ nearRequireSignature })} />
            <div className="flex items-center justify-between gap-3">
              <div>
                <label htmlFor="near-proof-freshness" className="text-[12.5px] font-medium block">Hardware check</label>
                <p className="text-[11.5px] text-sec">How long a passed check counts before NEAR is checked again.</p>
              </div>
              <select id="near-proof-freshness" value={state.proofFreshness} disabled={profile !== "privateCloud"} onChange={(e) => void onSetProofFreshness(e.target.value as ProofFreshness)} className="cloak-input min-w-[150px]">
                {PROOF_FRESHNESS.map(({ value, label }) => <option key={value} value={value}>{label}</option>)}
              </select>
            </div>
          </div>
        )}
      >
        <ApiKeyForm id="near-api-key-input" label="NEAR AI API key" hasKey={Boolean(creds?.hasNearKey)} draft={nearKeyDraft} busy={savingNearKey} onChange={setNearKeyDraft} onSave={() => handleSaveKey("near", nearKeyDraft.trim())} onClear={() => handleSaveKey("near", null)} />

        <div className="flex flex-wrap items-center justify-between gap-2 border-t border-hairline pt-2">
          <div className="flex flex-wrap items-center gap-2">
            <label htmlFor="near-attest-model" className="text-[12px] text-sec">Model</label>
            <select id="near-attest-model" value={nearModel} onChange={(e) => setNearModel(e.target.value)} className="cloak-input py-1 text-[12px]">
              {NEAR_CATALOG.map((m) => <option key={m.id} value={m.id}>{m.name}</option>)}
            </select>
          </div>
          <div className="flex items-center gap-2">
            <button type="button" onClick={() => setShowTracesModal(true)} className="cloak-btn-secondary">Traces &amp; Usage…</button>
            <button type="button" disabled={verifyingNear || profile !== "privateCloud"} onClick={async () => { setVerifyingNear(true); setNearError(null); try { const p = await cloakIpc.verifyNearTee(nearModel); setNearProof(p); onAnnounce(p.summary); } catch (e) { setNearError(String(e)); } finally { setVerifyingNear(false); } }} className="cloak-btn-secondary inline-flex items-center gap-1.5">
              <RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${verifyingNear ? "animate-spin" : ""}`} />{verifyingNear ? "Verifying…" : "Verify Now"}
            </button>
          </div>
        </div>

        {nearError && <p role="alert" className="text-[12px] text-err">{nearError}</p>}
        {nearProof && (
          <div className={`rounded-[8px] p-3.5 space-y-2.5 text-[12px] ${nearProof.ok ? "cloak-tone-ok" : "cloak-tone-warn"}`}>
            <div className="flex flex-wrap items-center justify-between gap-2">
              <span className="font-semibold">{nearProof.summary}</span>
              {nearProof.hybridPqc && <StatusPill tone="green" icon={<ShieldCheck aria-hidden="true" className="h-3 w-3" />}>{nearProof.tlsKeyExchange ?? "X25519MLKEM768"} · Quantum-resistant</StatusPill>}
            </div>
            <MetricStrip cols="grid-cols-2 sm:grid-cols-4" items={[
              { label: "Verified servers", value: String(nearProof.modelServers) },
              { label: "Verified GPUs", value: String(nearProof.gpus) },
              { label: "Model key", value: nearProof.modelKeyFingerprint ?? "Unavailable", mono: true },
              { label: "Connection", value: [nearProof.tlsProtocol, nearProof.tlsKeyExchange].filter(Boolean).join(" · ") || "Verified", mono: true },
            ]} />
          </div>
        )}
      </ProviderCard>

      {/* 2. Venice */}
      <ProviderCard
        title="Venice"
        rail={state.venicePays === "key" ? "Venice account (DIEM / USD credits) · zero-retention" : "Base USDC (x402 prepaid) · zero-retention"}
        summary="Venice says it does not keep your prompts."
        status={(
          <div className="flex flex-wrap items-center gap-1.5">
            {creds?.hasVeniceKey ? <StatusPill tone="green" icon={<KeyRound aria-hidden="true" className="h-3 w-3" />}>Key saved</StatusPill> : <StatusPill tone="neutral">No key saved</StatusPill>}
            {profile === "privateCloud"
              ? <StatusPill tone="green" icon={<Cloud aria-hidden="true" className="h-3 w-3" />}>{fw.tokenTor ? "Tor on" : "Tor off"}</StatusPill>
              : <StatusPill tone="neutral" icon={<Slash aria-hidden="true" className="h-3 w-3" />}>Not allowed</StatusPill>}
          </div>
        )}
        advancedOpen={Boolean(openAdvanced.venice)} onToggleAdvanced={() => toggleAdv("venice")}
        advancedContent={(
          <div className="space-y-3">
            <ToggleRow title="Tor for Boundless & Venice" description="Hides your IP from Boundless and Venice (off uses faster direct HTTPS)." disabled={profile !== "privateCloud"} checked={fw.tokenTor} onChange={(tokenTor) => void onUpdateRule({ tokenTor })} />
            <ToggleRow title="All tiers" description="Adds Anonymous models. The company that runs each one can read your messages and may keep them." disabled={profile !== "privateCloud"} checked={state.veniceAllTiers} onChange={(on) => void onSetVeniceAllTiers(on)} />
          </div>
        )}
      >
        <div className="flex flex-wrap items-center justify-between gap-3">
          <p className="text-[12.5px] font-medium">Pay with</p>
          <div className="w-[320px] max-w-full">
            <SegmentedControl<VenicePays>
              ariaLabel="Pay with" value={state.venicePays}
              onChange={(pays) => void cloakIpc.updateSettings({ venicePays: pays }).then((n) => { onStateUpdated(n); onAnnounce(pays === "wallet" ? "New Venice chats pay from the wallet" : "New Venice chats use your key"); }, (e) => onAnnounce(String(e)))}
              options={[{ value: "wallet", label: "Base USDC (x402)" }, { value: "key", label: "Venice Account (DIEM)" }]}
            />
          </div>
        </div>

        <ApiKeyForm
          id="venice-api-key-input" label="Venice API key" hasKey={Boolean(creds?.hasVeniceKey)} draft={veniceKeyDraft} busy={savingVeniceKey}
          onChange={setVeniceKeyDraft} onSave={() => handleSaveKey("venice", veniceKeyDraft.trim())} onClear={() => handleSaveKey("venice", null)}
          extra={(
            <button type="button" disabled={testingVenice || profile !== "privateCloud"} onClick={async () => { setTestingVenice(true); setVeniceError(null); try { const r = await cloakIpc.testVeniceConnection(); setVeniceCheck(r); onAnnounce(r.summary); } catch (e) { setVeniceError(String(e)); } finally { setTestingVenice(false); } }} className="cloak-btn-secondary inline-flex items-center gap-1.5">
              <RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${testingVenice ? "animate-spin" : ""}`} />{testingVenice ? "Testing…" : "Test Key"}
            </button>
          )}
        />

        <VeniceAccountCreditSection hasVeniceKey={Boolean(creds?.hasVeniceKey)} canReachCloud={profile === "privateCloud"} credit={veniceCredit} refreshing={refreshingBalances} onRefresh={() => void refreshBalances()} />

        {termsAccepted && profile === "privateCloud" && (
          <div className="flex flex-wrap items-center justify-between gap-2 border-t border-hairline pt-2 text-[12px]">
            <div className="flex flex-wrap items-center gap-2 tabular-nums">
              <span className="text-sec">Venice x402 wallet credit (Base USDC):</span>
              <span className="font-semibold">{veniceCredit?.walletCreditUsd != null ? dollarsToCents(veniceCredit.walletCreditUsd) : (veniceCredit?.walletCreditStop ?? "Not read")}</span>
              {veniceCredit?.walletBaseUsdcMicro != null && <span className="text-muted">· Base USDC: {formatMicroUsd(veniceCredit.walletBaseUsdcMicro)}</span>}
            </div>
            <button type="button" onClick={() => setShowVeniceTopUp(true)} className="cloak-btn-secondary">Top Up…</button>
          </div>
        )}

        {veniceError && <p role="alert" className="text-[12px] text-err">{veniceError}</p>}
        {veniceCheck && (
          <div className={`rounded-[8px] p-3 space-y-2 text-[12px] ${veniceCheck.ok ? "cloak-tone-ok" : "cloak-tone-warn"}`}>
            <div className="flex flex-wrap items-center justify-between gap-2">
              <span className="font-semibold">{veniceCheck.summary}</span>
              <div className="flex items-center gap-2 tabular-nums">
                <StatusPill tone={veniceCheck.viaTor ? "green" : "neutral"}>{veniceCheck.viaTor ? "Tor on" : "Tor off"}</StatusPill>
                {veniceCheck.ok && <span className="text-sec">{veniceCheck.modelCount} models · {veniceCheck.latencyMs}ms</span>}
              </div>
            </div>
            {veniceCheck.sampleModels.length > 0 && (
              <div className="flex flex-wrap gap-1.5">
                {veniceCheck.sampleModels.map((m) => <code key={m} className="font-mono-cloak rounded border border-hairline bg-card px-2 py-0.5 text-[11px]">{m}</code>)}
              </div>
            )}
          </div>
        )}
      </ProviderCard>

      {/* 2b. Surplus Intelligence */}
      <SurplusProviderSection
        state={state} creds={creds} surplusWallet={wallets.find((w) => w.kind === "surplus") ?? null} canReachCloud={profile === "privateCloud"}
        onStateUpdated={onStateUpdated} onCredentialsUpdated={(u) => { setCreds(u); onCredentialsUpdated(u); }}
        onCreateSurplusWallet={() => { setWalletError(null); setNewWalletKind("surplus"); setNewWalletLabel("Surplus Base Wallet"); setShowCreateWallet(true); }}
        onShowWalletQr={(w) => setQrTarget({ title: w.label, address: w.address, assetHint: VAULT_WALLET_KIND_META[w.kind].asset })}
        onRevealWalletKey={setRevealKeyWallet} onAnnounce={onAnnounce}
      />

      {/* 3. zkAPI */}
      <ProviderCard
        title="zkAPI" rail="Ethereum Mainnet ETH · unlinkable ZK proofs"
        summary="Runs in a sealed virtual machine on this PC with no network card of its own. All its traffic goes over Tor, and its payment disk is encrypted."
        status={phase3Status?.zkapiReady
          ? <StatusPill tone="green" icon={<ShieldCheck aria-hidden="true" className="h-3 w-3" />}>zkAPI Ready</StatusPill>
          : <StatusPill tone="amber" icon={<Lock aria-hidden="true" className="h-3 w-3" />}>{phase3Status?.vmState === "running" ? "VM running · zkAPI unavailable" : "VM stopped"}</StatusPill>}
        advancedOpen={Boolean(openAdvanced.zkapi)} onToggleAdvanced={() => toggleAdv("zkapi")}
        advancedContent={(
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
        )}
      >
        <SubtlePanel className="p-3.5 space-y-2.5">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-[13px] font-semibold">Tor</span>
              <StatusPill tone={phase3Status?.torState === "running" ? "green" : phase3Status?.torState === "error" ? "red" : "neutral"}>
                {phase3Status?.torState === "running" ? "Connected" : phase3Status?.torState === "bootstrapping" ? `Connecting ${phase3Status.torBootstrapPercent}%` : "Stopped"}
              </StatusPill>
            </div>
            <button type="button" disabled={torBusy || profile === "localOnly" || (torStop !== null && !torStop.startAgain)} onClick={() => void handleToggleDaemon("tor")} className={`${phase3Status?.torState === "running" ? "cloak-btn-secondary" : "cloak-btn-primary"} inline-flex items-center gap-1.5`}>
              {phase3Status?.torState === "running" ? <><Square aria-hidden="true" className="h-3 w-3" />{torBusy ? "Stopping…" : "Stop Tor"}</> : <><Play aria-hidden="true" className="h-3 w-3" />{torBusy ? "Starting…" : torStop?.startAgain ? "Start Again" : "Start Tor"}</>}
            </button>
          </div>
          <div className="space-y-1">
            <div className="h-[5px] w-full overflow-hidden rounded-full bg-hover" role="progressbar" aria-label="Tor connection progress" aria-valuemin={0} aria-valuemax={100} aria-valuenow={phase3Status?.torBootstrapPercent ?? 0}>
              <div className="h-full w-full origin-left rounded-full bg-ok transition-transform duration-200 ease-[var(--ease-out)]" style={{ transform: `scaleX(${Math.min(1, Math.max(0, (phase3Status?.torBootstrapPercent ?? 0) / 100))})` }} />
            </div>
            <div className="flex items-start justify-between gap-3 text-[11.5px]">
              <p className="h-12 min-w-0 leading-4 line-clamp-3 text-sec" title={torWords}>
                {torStop ? <><span className="font-medium text-ink">{torStop.title}</span> {torStop.remedy}</> : torWords}
              </p>
              <span className="inline-flex shrink-0 items-center gap-1 leading-4 font-medium text-ok"><Lock aria-hidden="true" className="h-3 w-3" />Cover traffic always on ({phase3Status?.coverTargetCount ?? 0} pages)</span>
            </div>
          </div>
        </SubtlePanel>

        <SubtlePanel className="p-3.5 space-y-3">
          <div className="flex items-start justify-between gap-3">
            <div className="min-w-0 flex-1 space-y-1">
              <p className="text-[13px] font-semibold">Sealed VM</p>
              <p className="h-12 text-[11.5px] leading-4 line-clamp-3 text-sec" title={vmWords}>
                {vmStop ? <><span className="font-medium text-ink">{vmStop.title}</span> {vmStop.remedy}</> : vmWords}
              </p>
              <p className="flex items-center gap-2 text-[11.5px] leading-4"><span className="text-sec">Memory</span><span className="font-medium">{memory ? (memory.total === null ? "Can't be measured" : memoryText(memory.total)) : "Measuring…"}</span></p>
              <p className="flex items-center gap-2 text-[11.5px] leading-4"><span className="text-sec">Last check</span><span className="font-medium">{lastCheckText(phase3Status?.vmLastCheck ?? null)}</span></p>
            </div>
            <button type="button" disabled={vmBusy || profile === "localOnly" || (phase3Status?.vmState !== "running" && !preflight?.ready)} onClick={() => void handleToggleDaemon("vm")} className={`${phase3Status?.vmState === "running" ? "cloak-btn-secondary" : "cloak-btn-primary"} inline-flex shrink-0 items-center gap-1.5`}>
              {phase3Status?.vmState === "running" ? <><Square aria-hidden="true" className="h-3 w-3" />{vmBusy ? "Stopping…" : "Stop VM"}</> : <><Play aria-hidden="true" className="h-3 w-3" />{vmBusy ? "Starting…" : vmStop?.startAgain ? "Start Again" : "Start Sealed VM"}</>}
            </button>
          </div>
          {preflightChecklist.length > 0 && (
            <ul className="grid gap-1.5 sm:grid-cols-2">
              {preflightChecklist.map((item) => (
                <li key={item.id} className="flex items-start gap-2 rounded-[6px] border border-hairline bg-card px-2.5 py-2 text-[11.5px]">
                  {item.ok ? <CheckCircle2 aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0 text-ok" /> : <XCircle aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0 text-warn" />}
                  <div className="min-w-0"><p className="font-medium leading-tight">{item.label}</p><p className="truncate text-[11px] text-muted">{item.detail}</p></div>
                </li>
              ))}
            </ul>
          )}
          {preflight && !preflight.ready && state.platform === "linux" ? (
            <div className="space-y-1.5">
              <p className="text-[11.5px] font-medium text-warn">Linux KVM sealed microVM requires unprivileged <code className="font-mono-cloak">/dev/kvm</code> access. Grant your user KVM access with:</p>
              <CopySnippet value='sudo usermod -aG kvm "$USER"' label="Linux KVM group command" onCopied={onAnnounce} />
            </div>
          ) : preflight && !preflight.ready && preflight.remediationPowershell && (
            <div className="space-y-1.5">
              <p className="text-[11.5px] font-medium text-warn">To turn on Hyper-V and Virtual Machine Platform, run this in PowerShell as administrator:</p>
              <CopySnippet value={preflight.remediationPowershell} label="Hyper-V PowerShell command" onCopied={onAnnounce} />
            </div>
          )}
          {phase3Error && <p role="alert" className="text-[12px] text-err">{phase3Error}</p>}
        </SubtlePanel>

        {termsAccepted && profile !== "localOnly" && (
          <ZkApiFundsSection
            vmRunning={phase3Status?.vmState === "running"} stop={cloudStop?.stop ?? null}
            starting={cloudStop?.part === "tor" ? torBusy : vmBusy}
            onStartAgain={() => void handleToggleDaemon(cloudStop?.part === "tor" ? "tor" : "vm")}
            autoWithdraw={state.autoWithdrawBeforeExpiry} onStateUpdated={onStateUpdated}
            onBalancesChanged={refreshBalances} onShowQr={(title, address, assetHint) => setQrTarget({ title, address, assetHint })} onAnnounce={onAnnounce}
          />
        )}
      </ProviderCard>

      {/* 4. Boundless */}
      <ProviderCard
        title="Boundless" rail="Tempo USDC.e · pay per prompt"
        summary="Pays per prompt in USDC.e on Tempo, with gas paid in USDC.e too. Cloak builds each payment on this PC and signs only those payments."
        status={creds?.senderSidecarAvailable ? <StatusPill tone="green" icon={<CheckCircle2 aria-hidden="true" className="h-3 w-3" />}>Ready</StatusPill> : <StatusPill tone="neutral">Unavailable</StatusPill>}
        advancedOpen={Boolean(openAdvanced.boundless)} onToggleAdvanced={() => toggleAdv("boundless")}
        advancedContent={<ToggleRow title="Boundless attribution" description="Off by default. Tells Boundless your requests come from Cloak. Never sent to other providers, and always off under Local PC only and zkAPI only." disabled={profile !== "privateCloud"} checked={fw.boundlessAttribution} onChange={(boundlessAttribution) => void onUpdateRule({ boundlessAttribution })} />}
      >
        {termsAccepted && profile === "privateCloud" && (
          <div className="space-y-2">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <p className="text-[12px] text-sec">Close refunds what is unspent. Withdraw works without Boundless: it asks the network to close the deposit, then returns it 15 minutes later.</p>
              <div className="flex items-center gap-1.5">
                <button type="button" title="Refunds what's unspent." onClick={async () => { setBoundlessNote({ text: "Closing…", error: false }); try { await cloakIpc.closeBoundlessChannel(state.chatModels.tempo ?? BOUNDLESS_DEFAULT_MODEL); const t = "Deposit closed. What was unspent went back to the wallet."; setBoundlessNote({ text: t, error: false }); onAnnounce(t); await refreshBalances(); } catch (e) { setBoundlessNote({ text: fundsErrorText(e), error: true }); } }} className="cloak-btn-secondary">Close Deposit</button>
                <button type="button" title="Asks the network to close the deposit, then returns it 15 minutes later." onClick={async () => { setBoundlessNote({ text: "Submitting…", error: false }); try { const r = await cloakIpc.withdrawBoundlessChannel(); const t = r.step === "requested" ? "Close requested. Press Withdraw again in 15 minutes to take the deposit back." : "Deposit returned to the wallet."; setBoundlessNote({ text: t, error: false }); onAnnounce(t); await refreshBalances(); } catch (e) { setBoundlessNote({ text: fundsErrorText(e), error: true }); } }} className="cloak-btn-secondary">Withdraw</button>
              </div>
            </div>
            <p role="status" aria-live="polite" className={`min-h-8 text-[12px] leading-4 ${boundlessNote?.error ? "text-err" : "text-sec"}`}>{boundlessNote?.text}</p>
          </div>
        )}
      </ProviderCard>

      {/* 5. Cloud Spend & Activity */}
      <CloudSpendActivitySection recentReceipts={state.spendSnapshot.recentReceipts} onAnnounce={onAnnounce} />

      {/* 6. Wallets and backup */}
      <SectionCard
        headingId="vault-heading" title="Wallets" className="p-5 space-y-4"
        actions={(
          <>
            <button type="button" onClick={() => { setWalletError(null); setShowCreateWallet(true); }} className="cloak-btn-primary inline-flex items-center gap-1.5"><Plus aria-hidden="true" className="h-3.5 w-3.5" />Create Wallet…</button>
            <button type="button" disabled={wallets.length === 0} onClick={() => { setExportError(null); setExportResult(null); setShowExportModal(true); }} className="cloak-btn-secondary inline-flex items-center gap-1.5"><Download aria-hidden="true" className="h-3.5 w-3.5" />Export Backup…</button>
            <button type="button" onClick={() => { setImportError(null); setInspectResult(null); setImportResult(null); setShowImportModal(true); }} className="cloak-btn-secondary inline-flex items-center gap-1.5"><Upload aria-hidden="true" className="h-3.5 w-3.5" />Import Backup…</button>
          </>
        )}
      >
        <p className="text-[12.5px] text-sec">Your wallets stay on this {deviceNoun(state.platform)}, encrypted to {secretAccountLabel(state.platform)}. Private keys never appear in logs, settings files or on screen.</p>
        {wallets.length === 0 ? (
          <SubtlePanel className="p-4 text-[12.5px] text-sec">No wallets yet. Create one, or import a backup from Regents Cloak on Mac, Windows, or Linux.</SubtlePanel>
        ) : (
          <div className="cloak-subtle divide-y divide-hairline">
            {wallets.map((w) => {
              const meta = VAULT_WALLET_KIND_META[w.kind];
              return (
                <div key={w.id} className="flex flex-wrap items-center justify-between gap-3 px-3.5 py-2.5">
                  <div className="min-w-0 flex-1 space-y-0.5">
                    <div className="flex flex-wrap items-center gap-2">
                      <Wallet aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-muted" />
                      <span className="text-[13px] font-semibold">{w.label}</span>
                      <StatusPill tone="neutral">{meta.label}</StatusPill>
                      <span className="text-[11.5px] text-muted">{meta.asset}</span>
                    </div>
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

      <BridgeModal open={showBridgeModal} securityProfile={profile} balances={balances} onClose={() => setShowBridgeModal(false)} onBalancesChanged={async () => { await refreshBalances(); }} onAnnounce={onAnnounce} />
      <ArcTransfersModal open={showArcModal} veniceAddress={wallets.find((w) => w.kind === "venice")?.address ?? null} onBalancesChanged={refreshBalances} onAnnounce={onAnnounce} onClose={() => setShowArcModal(false)} />
      <VeniceTopUpModal open={showVeniceTopUp} credit={veniceCredit} uncertainTopUp={state.veniceUncertainTopUp ?? null} onStateUpdated={onStateUpdated} onRefresh={refreshBalances} onAnnounce={onAnnounce} onClose={() => setShowVeniceTopUp(false)} />
      <NearTracesModal open={showTracesModal} chats={chats} onOpenChat={onOpenChat} onAnnounce={onAnnounce} onClose={() => setShowTracesModal(false)} />
      <WalletTermsModal open={showTermsModal} acceptedAt={state.walletTermsAcceptedAt} onClose={() => setShowTermsModal(false)} />
      <WalletQrModal open={qrTarget !== null} title={qrTarget?.title ?? ""} address={qrTarget?.address ?? ""} assetHint={qrTarget?.assetHint ?? ""} onAnnounce={onAnnounce} onClose={() => setQrTarget(null)} />
      <PrivateKeyRevealModal wallet={revealKeyWallet} onAnnounce={onAnnounce} onClose={() => setRevealKeyWallet(null)} />

      <Modal open={showCreateWallet} title="New Wallet" subtitle={`Creates a new wallet, encrypted to ${secretAccountLabel(state.platform)} right away.`} onClose={() => setShowCreateWallet(false)}>
        <form onSubmit={(e) => void handleCreateWallet(e)} className="space-y-4">
          <FormRow label="Network" htmlFor="wallet-kind-select">
            <select id="wallet-kind-select" value={newWalletKind} onChange={(e) => setNewWalletKind(e.target.value as VaultWalletKind)} className="cloak-input w-full">
              {(["venice", "surplus", "tempo", "arc", "zkapi"] as VaultWalletKind[]).map((k) => <option key={k} value={k}>{VAULT_WALLET_KIND_META[k].label} · {VAULT_WALLET_KIND_META[k].asset}</option>)}
            </select>
          </FormRow>
          <FormRow label="Wallet label" htmlFor="wallet-label-input" error={walletError}>
            <input id="wallet-label-input" type="text" data-autofocus value={newWalletLabel} onChange={(e) => setNewWalletLabel(e.target.value)} placeholder="e.g. Workstation Base Wallet" className="cloak-input w-full" />
          </FormRow>
          <ConfirmActionBar confirmLabel="Create Wallet" busyLabel="Creating…" busy={walletBusy} submitType="submit" onCancel={() => setShowCreateWallet(false)} />
        </form>
      </Modal>

      <Modal open={showExportModal} title="Export Backup" subtitle="Opens in Regents Cloak on Mac, Windows, or Linux. Cloak cannot recover a forgotten passphrase." onClose={() => setShowExportModal(false)}>
        {exportResult ? (
          <div className="space-y-4">
            <AlertBanner tone="ok" title={exportResult.summary}>
              <p className="font-mono-cloak text-[11.5px] break-all">Path: {exportResult.path}</p>
              <p className="font-mono-cloak text-[11.5px] text-sec">Fingerprint: {exportResult.sha256Prefix} · {plural(exportResult.entryCount, "wallet", "wallets")}</p>
            </AlertBanner>
            <div className="flex justify-end"><button type="button" onClick={() => setShowExportModal(false)} className="cloak-btn-primary">Done</button></div>
          </div>
        ) : (
          <form onSubmit={(e) => void handleExportVault(e)} className="space-y-4">
            <FormRow label="Destination file" htmlFor="export-vault-path">
              <div className="flex gap-2">
                <input id="export-vault-path" type="text" value={exportPath} onChange={(e) => setExportPath(e.target.value)} className="cloak-input font-mono-cloak flex-1" />
                <button type="button" onClick={async () => { const c = await saveVaultDialog(); if (c) setExportPath(c); }} className="cloak-btn-secondary inline-flex items-center gap-1"><FolderOpen aria-hidden="true" className="h-3.5 w-3.5" />Browse…</button>
              </div>
            </FormRow>
            <FormRow label="Backup passphrase (minimum 12 characters)" htmlFor="export-vault-pass">
              <input id="export-vault-pass" type="password" autoComplete="new-password" value={exportPass} onChange={(e) => setExportPass(e.target.value)} className="cloak-input w-full" />
            </FormRow>
            <FormRow label="Confirm passphrase" htmlFor="export-vault-pass-confirm" error={exportError}>
              <input id="export-vault-pass-confirm" type="password" autoComplete="new-password" value={exportPassConfirm} onChange={(e) => setExportPassConfirm(e.target.value)} className="cloak-input w-full" />
            </FormRow>
            <ConfirmActionBar confirmLabel="Export Backup" busyLabel="Encrypting…" busy={exportBusy} submitType="submit" onCancel={() => setShowExportModal(false)} />
          </form>
        )}
      </Modal>

      <Modal open={showImportModal} title="Import Backup" subtitle="Checked on this PC before any wallet is added." onClose={() => setShowImportModal(false)}>
        {importResult ? (
          <div className="space-y-4">
            <AlertBanner tone="ok" title={`Imported ${plural(importResult.importedCount, "wallet", "wallets")} into Cloak.`}>
              {importResult.skippedDuplicates > 0 && <p className="text-sec">Skipped {plural(importResult.skippedDuplicates, "duplicate wallet", "duplicate wallets")} already present on this PC.</p>}
            </AlertBanner>
            <div className="flex justify-end"><button type="button" onClick={() => setShowImportModal(false)} className="cloak-btn-primary">Done</button></div>
          </div>
        ) : (
          <div className="space-y-4">
            <form onSubmit={(e) => void handleInspectVault(e)} className="space-y-3.5">
              <FormRow label="Backup file" htmlFor="import-vault-path">
                <div className="flex gap-2">
                  <input id="import-vault-path" type="text" value={importPath} onChange={(e) => { setImportPath(e.target.value); setInspectResult(null); }} placeholder="C:\Users\you\Downloads\regents-cloak-backup.cloakvault" className="cloak-input font-mono-cloak flex-1" />
                  <button type="button" onClick={async () => { const c = await openVaultDialog(); if (c) { setImportPath(c); setInspectResult(null); setImportResult(null); } }} className="cloak-btn-secondary inline-flex items-center gap-1"><FolderOpen aria-hidden="true" className="h-3.5 w-3.5" />Browse…</button>
                </div>
              </FormRow>
              <FormRow label="Backup passphrase" htmlFor="import-vault-pass" error={importError}>
                <input id="import-vault-pass" type="password" autoComplete="current-password" value={importPass} onChange={(e) => { setImportPass(e.target.value); setInspectResult(null); }} className="cloak-input w-full" />
              </FormRow>
              {!inspectResult && <ConfirmActionBar confirmLabel="Inspect Backup" busyLabel="Decrypting…" busy={importBusy} submitType="submit" onCancel={() => setShowImportModal(false)} />}
            </form>
            {inspectResult && (
              <div className="rounded-[8px] border border-strong bg-subtle p-3.5 space-y-3">
                <div className="flex items-center justify-between text-[12px]">
                  <span className="font-semibold">Backup checked · {plural(inspectResult.entries.length, "wallet", "wallets")}</span>
                  <span className="text-muted">Exported {formatRelativeTime(inspectResult.exportedAt)}</span>
                </div>
                <ul className="space-y-1.5">
                  {inspectResult.entries.map((e) => (
                    <li key={`${e.kind}-${e.address}`} className="rounded-[6px] border border-hairline bg-card px-2.5 py-2 text-[12px]">
                      <div className="flex items-center justify-between gap-2"><span className="font-semibold">{e.label}</span><StatusPill tone="neutral">{VAULT_WALLET_KIND_META[e.kind].label}</StatusPill></div>
                      <p className="font-mono-cloak text-[11px] truncate text-sec">{e.address}</p>
                    </li>
                  ))}
                </ul>
                <ConfirmActionBar confirmLabel="Import into Cloak" busyLabel="Importing…" busy={importBusy} onCancel={() => setShowImportModal(false)} onConfirm={() => void handleConfirmImport()} />
              </div>
            )}
          </div>
        )}
      </Modal>
    </div>
  );
}
