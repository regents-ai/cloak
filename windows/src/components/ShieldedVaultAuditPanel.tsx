import { useEffect, useId, useState } from "react";
import { AlertTriangle, ArrowDownToLine, CheckCircle2, Clock, Copy, Info, Loader2, RefreshCw, ShieldCheck, Vault } from "lucide-react";
import { StatusPill } from "./Controls";
import { AlertBanner, KvList, SectionCard, ShowMoreFooter, SubtlePanel } from "./primitives";
import type { EphemeralVaultStatusDto, EphemeralVaultsResponseDto, LeanPcsWhirResponseDto, PrivacyAuditResponseDto, ShieldedChainId, SweepEphemeralResponseDto } from "../types/shieldedWallet";
import { chainDisplayName, evaluatePrivacyAuditChecks, formatAiTargetLabel, isSweepDestinationAllowed0zk, shortShieldedAddress } from "../lib/shieldedWallet";
import { shieldedWalletIpc } from "../lib/shieldedWalletIpc";
import { errText, formatBytes, formatDateTime, formatInt } from "../lib/format";
import { plural } from "../lib/ipc";
import { useAsyncAction, useKeyedAsync } from "../lib/hooks";

export function ShieldedVaultAuditPanel({ ownPrivateAddress, activeChainId, onlineAllowed, canSend, onCopyAddress, onCompleted, onAnnounce }: {
  ownPrivateAddress: string | null; activeChainId?: number; onlineAllowed: boolean; canSend: boolean;
  onCopyAddress: (address: string, label: string) => void; onCompleted?: () => void; onAnnounce: (msg: string) => void;
}) {
  const [vaultsData, setVaultsData] = useState<EphemeralVaultsResponseDto | null>(null), [auditData, setAuditData] = useState<PrivacyAuditResponseDto | null>(null);
  const [lastSweep, setLastSweep] = useState<SweepEphemeralResponseDto | null>(null), [whirVars, setWhirVars] = useState(15), [whirResp, setWhirResp] = useState<LeanPcsWhirResponseDto | null>(null);
  const [vaultsLimit, setVaultsLimit] = useState(50);
  const id = useId(), sweepAct = useKeyedAsync();

  const loadAct = useAsyncAction(async () => {
    const [vRes, aRes] = await Promise.allSettled([shieldedWalletIpc.ephemeralVaults(), shieldedWalletIpc.privacyAudit()]);
    const errs: string[] = [];
    if (vRes.status === "fulfilled") setVaultsData(vRes.value); else errs.push(`Ephemeral vaults: ${errText(vRes.reason)}`);
    if (aRes.status === "fulfilled") setAuditData(aRes.value); else errs.push(`Privacy audit: ${errText(aRes.reason)}`);
    if (errs.length) throw new Error(errs.join(" · "));
  });
  useEffect(() => { void loadAct.run(); }, [loadAct.run]);
  const whirAct = useAsyncAction(async () => { setWhirResp(await shieldedWalletIpc.leanPcsProveWhir({ numVariables: whirVars, syntheticSeedTag: 42, witnessClassification: "synthetic_test_fixture" })); });

  const handleSweep = (v: EphemeralVaultStatusDto) => {
    if (!ownPrivateAddress || sweepAct.busy) return;
    const guard = isSweepDestinationAllowed0zk(ownPrivateAddress, ownPrivateAddress);
    if (!guard.allowed) return sweepAct.setError(guard.reason ?? "Refused sweep destination.");
    void sweepAct.run(String(v.addressIndex), async () => {
      const r = await shieldedWalletIpc.sweepEphemeral({ addressIndex: v.addressIndex, destinationPrivateAddress: ownPrivateAddress });
      const dst = r.destinationProtocol === "privacy_pools_v2" ? "Privacy Pools v2" : "your 0zk pool";
      setLastSweep(r); onAnnounce(`Shielded ${r.sweptAmountDecimal} ${r.sweptTokenSymbol} from ephemeral vault #${r.addressIndex} directly into ${dst}`);
      onCompleted?.(); await loadAct.run();
    });
  };

  const err = sweepAct.error ?? whirAct.error ?? loadAct.error, report = auditData?.report ?? null, checks = report ? evaluatePrivacyAuditChecks(report) : [], posture = report?.cryptoPosture;
  return (
    <div className="space-y-4">
      {err && <AlertBanner tone="err" role="alert"><span>{err}</span></AlertBanner>}
      <SectionCard headingId={`${id}-vaults`} title="Ephemeral AI Funding Vaults" icon={<Vault aria-hidden="true" className="h-4 w-4 shrink-0" />} className="p-5 space-y-4"
        subtitle={<>Re-shield leftover balances or Darkbloom payouts from one-time ephemeral vaults directly into your Private Funds pool (Privacy Pools v2 on Base, <code className="font-mono-cloak">0zk</code> elsewhere). Sweeping to any public <code className="font-mono-cloak">0x</code> EOA is refused fail-closed.</>}
        actions={<button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={loadAct.busy} onClick={() => void loadAct.run()}><RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${loadAct.busy ? "animate-spin" : ""}`} /><span>{loadAct.busy ? "Refreshing…" : "Refresh"}</span></button>}>
        {lastSweep && <AlertBanner tone="ok" role="status" actions={<code className="font-mono-cloak text-[11.5px]">{shortShieldedAddress(lastSweep.txHash)}</code>}><span className="font-medium text-ok">Shielded {lastSweep.sweptAmountDecimal} {lastSweep.sweptTokenSymbol} from vault #{lastSweep.addressIndex} into {lastSweep.destinationProtocol === "privacy_pools_v2" ? "Privacy Pools v2" : shortShieldedAddress(lastSweep.destinationPrivateAddress)}</span></AlertBanner>}
        {vaultsData?.status === "unavailable" ? <SubtlePanel className="flex items-start gap-2 p-3.5 text-[12.5px] text-sec"><Info aria-hidden="true" className="mt-0.5 h-4 w-4 shrink-0" /><span>{vaultsData.reason}</span></SubtlePanel>
          : !vaultsData?.vaults.length ? <p className="text-[12.5px] py-2 text-sec">No ephemeral funding vaults recorded yet. Vaults created by 1-Click Fund Private AI will appear here with their live sweepable balances.</p> : (
            <>
              <ul className="space-y-2.5" aria-label="Ephemeral funding vaults">
                {vaultsData.vaults.slice(0, vaultsLimit).map((v) => {
                  const isSwept = v.status === "swept", isSweeping = sweepAct.isBusy(String(v.addressIndex));
                  return (
                    <li key={`${v.addressIndex}-${v.ephemeralAddress}`} className="cloak-subtle p-3.5 space-y-2.5">
                      <div className="flex flex-wrap items-start justify-between gap-2">
                        <div className="space-y-0.5 min-w-0">
                          <div className="flex flex-wrap items-center gap-2"><span className="text-[13px] font-semibold">Vault #{v.addressIndex} · {formatAiTargetLabel(v.target)}</span><StatusPill tone={isSwept ? "green" : v.status === "activated" ? "neutral" : "amber"}>{v.status}</StatusPill></div>
                          <p className="text-[12px] tabular-nums text-sec">{chainDisplayName(v.destinationChainId as ShieldedChainId)} · Funded {v.fundedAmountDecimal} {v.tokenSymbol} · Live leftover <strong className="text-ink">{v.tokenSymbol === "ETH" ? `${v.liveEthDecimal} ETH` : `${v.liveUsdcDecimal} ${v.tokenSymbol}`}</strong></p>
                        </div>
                        {!isSwept && canSend && ownPrivateAddress && (
                          <button type="button" className="cloak-btn-primary inline-flex items-center gap-1.5 shrink-0" disabled={!onlineAllowed || sweepAct.busy} onClick={() => handleSweep(v)}>
                            {isSweeping ? <><Loader2 aria-hidden="true" className="h-3.5 w-3.5 animate-spin" /><span>{activeChainId === 8453 ? "Shielding into PPv2…" : "Sweeping to 0zk…"}</span></> : <><ArrowDownToLine aria-hidden="true" className="h-3.5 w-3.5" /><span>{activeChainId === 8453 ? "Shield into Privacy Pools v2" : "Sweep to my 0zk pool"}</span></>}
                          </button>
                        )}
                      </div>
                      <div className="flex flex-wrap items-center justify-between gap-2 text-[11.5px] text-sec">
                        <div className="flex flex-wrap items-center gap-3 min-w-0">
                          <span>Ephemeral: <code className="font-mono-cloak">{shortShieldedAddress(v.ephemeralAddress)}</code></span>
                          {v.sweepTxHash && <span>Sweep tx: <code className="font-mono-cloak">{shortShieldedAddress(v.sweepTxHash)}</code></span>}
                          {v.activationTxHash && <span>Activation: <code className="font-mono-cloak">{shortShieldedAddress(v.activationTxHash)}</code></span>}
                        </div>
                        <button type="button" aria-label={`Copy ephemeral address for Vault #${v.addressIndex}`} className="inline-flex items-center gap-1 underline cursor-pointer shrink-0" onClick={() => onCopyAddress(v.ephemeralAddress, `Ephemeral vault #${v.addressIndex}`)}><Copy aria-hidden="true" className="h-3 w-3" /><span>Copy address</span></button>
                      </div>
                    </li>
                  );
                })}
              </ul>
              <ShowMoreFooter shown={vaultsLimit} total={vaultsData.vaults.length} onMore={() => setVaultsLimit((n) => n + 50)} />
            </>
          )}
      </SectionCard>

      <SectionCard headingId={`${id}-audit`} title="Live Privacy Self-Audit" icon={<ShieldCheck aria-hidden="true" className="h-4 w-4 shrink-0" />} className="p-5 space-y-4"
        badge={report && (checks.length > 0 && checks.every((i) => i.status === "passed") ? <span className="text-[12px] text-sec">All checks passed</span> : checks.some((i) => i.status === "attention") ? <StatusPill tone="amber">Attention required</StatusPill> : <StatusPill tone="neutral">Artifacts not pre-warmed</StatusPill>)}
        subtitle={report ? `Chain ${report.chainId} · Audited ${formatDateTime(report.auditedAtUnix)}` : "Cryptographic verification of local state encryption, pinned ZK artifacts, RPC quorum, Chainlink oracle, and ephemeral isolation."}>
        {auditData?.status === "unavailable" || !report ? <SubtlePanel className="flex items-start gap-2 p-3.5 text-[12.5px] text-sec"><Info aria-hidden="true" className="mt-0.5 h-4 w-4 shrink-0" /><span>{auditData?.reason ?? "Live privacy self-audit is not available yet for the current session."}</span></SubtlePanel> : (
          <ul className="grid gap-2.5 sm:grid-cols-2" aria-label="Privacy self-audit checklist">
            {checks.map((c) => (
              <li key={c.id} className={`rounded-[8px] p-3 space-y-1 ${c.status === "attention" ? "cloak-tone-err" : "bg-subtle border border-hairline"}`}>
                <div className="flex items-center justify-between gap-2"><span className="text-[12.5px] font-semibold">{c.label}</span>{c.status === "passed" ? <CheckCircle2 aria-label="Passed" className="h-4 w-4 shrink-0 text-ok" /> : c.status === "pending" ? <Clock aria-label="Pending" className="h-4 w-4 shrink-0 text-sec" /> : <AlertTriangle aria-label="Failed" className="h-4 w-4 shrink-0 text-err" />}</div>
                <p className="text-[11.5px] tabular-nums text-sec">{c.detail}</p>
              </li>
            ))}
          </ul>
        )}
        {posture && (
          <SubtlePanel className="p-3.5 space-y-1.5 text-[11.5px] text-sec">
            <div className="text-[12.5px] font-semibold text-ink">Cryptographic Posture (5-Layer Boundary · 4 Unified Rails)</div>
            <KvList className="space-y-1" rows={[{ label: "Account Auth", value: posture.accountAuthorization }, { label: "Proof / Wrapper", value: posture.applicationProofAndWrapper }, { label: "Privacy Rail Spend", value: posture.privacyRailSpendAuth }, { label: "Note Encryption", value: posture.noteEncryption }, { label: "Recovery Authority", value: posture.recoveryAndUpgradeAuthority }]} />
            <div className="pt-1">Unified Rails: (1) RAILGUN v2 Kohaku (Groth16 BN254 classical ZK) · (2) Privacy Pools v2 @0xbow/sdk@1.1.0 (Groth16 BN254 + bulk ASP) · (3) LeanSPHINCS + EIP-8141/8250 Frames (Daisugi devnet-0 software PQ auth only) · (4) leanPCS WHIR PR #15 (synthetic non-ZK only)</div>
            {report.networkPrivacyInventory && <div className="pt-1 [overflow-wrap:anywhere]">Tor Request Inventory ({plural(report.networkPrivacyInventory.isolatedTorRequestClasses.length, "class", "classes")}): {report.networkPrivacyInventory.isolatedTorRequestClasses.join(", ")}</div>}
          </SubtlePanel>
        )}
        <SubtlePanel className="p-3.5 space-y-2.5 text-[11.5px] text-sec">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex flex-wrap items-center gap-2"><span className="text-[12.5px] font-semibold text-ink">Experimental leanPCS WHIR Lab</span><StatusPill tone="amber">Non-ZK Prototype GF(2^192) · Test Data Only</StatusPill></div>
            <div className="flex items-center gap-2">
              <select aria-label="WHIR variables" value={whirVars} onChange={(e) => setWhirVars(Number(e.target.value))} className="rounded-[6px] bg-canvas border border-hairline px-2 py-1 text-[11.5px] text-ink">{[15, 16, 17, 18].map((n) => <option key={n} value={n}>n={n} (2^{n})</option>)}</select>
              <button type="button" disabled={whirAct.busy} onClick={() => void whirAct.run()} className="rounded-[6px] px-2.5 py-1 text-[11.5px] font-medium bg-cta text-cta-text cursor-pointer">{whirAct.busy ? "Proving…" : "Run WHIR Proof"}</button>
            </div>
          </div>
          <p>Runs real upstream leanEthereum/leanPCS WHIR commit/open/verify inside the native Rust engine. Real wallet notes are hard-blocked until ZK-WHIR v1.</p>
          {whirResp?.result && <div className="tabular-nums space-y-0.5 text-ink"><div>Verified={String(whirResp.result.verifiedByUpstreamWhir)} · ZK={String(whirResp.result.isZeroKnowledge)} · n={whirResp.result.numVariables} ({formatInt(whirResp.result.committedWords)} words) · wire={formatBytes(whirResp.result.claimWireBytes)}</div><div>commit {(whirResp.result.commitTimeUs / 1000).toFixed(2)} ms · open {(whirResp.result.openTimeUs / 1000).toFixed(2)} ms · verify {(whirResp.result.verifyTimeUs / 1000).toFixed(2)} ms · RSS {(whirResp.result.peakRssBytes / 1_048_576).toFixed(1)} MB</div></div>}
          {whirResp?.status === "unavailable" && whirResp.reason && <div>{whirResp.reason}</div>}
        </SubtlePanel>
      </SectionCard>
    </div>
  );
}
