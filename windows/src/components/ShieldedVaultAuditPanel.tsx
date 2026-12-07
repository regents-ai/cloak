import { useCallback, useEffect, useId, useState } from "react";
import {
  AlertTriangle,
  ArrowDownToLine,
  CheckCircle2,
  Copy,
  Info,
  Loader2,
  RefreshCw,
  ShieldCheck,
  Vault,
} from "lucide-react";
import { StatusPill } from "./Controls";
import type {
  EphemeralVaultStatusDto,
  EphemeralVaultsResponseDto,
  LeanPcsWhirResponseDto,
  PrivacyAuditResponseDto,
  SweepEphemeralResponseDto,
} from "../types/shieldedWallet";
import {
  chainDisplayName,
  evaluatePrivacyAuditChecks,
  formatAiTargetLabel,
  isSweepDestinationAllowed0zk,
  shortShieldedAddress,
} from "../lib/shieldedWallet";
import { shieldedWalletIpc } from "../lib/shieldedWalletIpc";
import type { ShieldedChainId } from "../types/shieldedWallet";

export function ShieldedVaultAuditPanel({
  ownPrivateAddress,
  onlineAllowed,
  canSend,
  onCopyAddress,
  onCompleted,
  onAnnounce,
}: {
  ownPrivateAddress: string | null;
  onlineAllowed: boolean;
  canSend: boolean;
  onCopyAddress: (address: string, label: string) => void;
  onCompleted?: () => void;
  onAnnounce: (msg: string) => void;
}) {
  const [vaultsData, setVaultsData] = useState<EphemeralVaultsResponseDto | null>(null);
  const [auditData, setAuditData] = useState<PrivacyAuditResponseDto | null>(null);
  const [loading, setLoading] = useState(false);
  const [sweepingIndex, setSweepingIndex] = useState<number | null>(null);
  const [lastSweep, setLastSweep] = useState<SweepEphemeralResponseDto | null>(null);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [whirVars, setWhirVars] = useState<number>(15);
  const [whirRunning, setWhirRunning] = useState(false);
  const [whirResp, setWhirResp] = useState<LeanPcsWhirResponseDto | null>(null);

  const idPrefix = useId();

  const refreshAll = useCallback(async () => {
    setLoading(true);
    setErrorMsg(null);
    try {
      const [v, a] = await Promise.all([
        shieldedWalletIpc.ephemeralVaults().catch(() => null),
        shieldedWalletIpc.privacyAudit().catch(() => null),
      ]);
      if (v) setVaultsData(v);
      if (a) setAuditData(a);
    } catch (err) {
      setErrorMsg(String(err));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void refreshAll();
  }, [refreshAll]);

  const handleSweep = async (vault: EphemeralVaultStatusDto) => {
    if (!ownPrivateAddress || sweepingIndex !== null) return;
    setErrorMsg(null);
    const guard = isSweepDestinationAllowed0zk(ownPrivateAddress, ownPrivateAddress);
    if (!guard.allowed) {
      setErrorMsg(guard.reason ?? "Refused sweep destination.");
      return;
    }

    setSweepingIndex(vault.addressIndex);
    try {
      const receipt = await shieldedWalletIpc.sweepEphemeral({
        addressIndex: vault.addressIndex,
        destinationPrivateAddress: ownPrivateAddress,
      });
      setLastSweep(receipt);
      onAnnounce(
        `Swept ${receipt.sweptAmountDecimal} ${receipt.sweptTokenSymbol} from ephemeral vault #${receipt.addressIndex} back into your 0zk pool`
      );
      onCompleted?.();
      await refreshAll();
    } catch (err) {
      setErrorMsg(String(err));
    } finally {
      setSweepingIndex(null);
    }
  };

  const auditReport = auditData?.report ?? null;
  const auditChecks = auditReport ? evaluatePrivacyAuditChecks(auditReport) : [];
  const allAuditPassed =
    auditChecks.length > 0 && auditChecks.every((item) => item.passed);

  return (
    <div className="space-y-4">
      {errorMsg && (
        <div
          role="alert"
          className="flex items-start gap-2 rounded-[8px] px-3.5 py-2.5 text-[12.5px]"
          style={{
            background: "var(--status-red-bg)",
            border: "1px solid var(--status-red-border)",
            color: "var(--status-red)",
          }}
        >
          <AlertTriangle aria-hidden="true" className="mt-0.5 h-4 w-4 shrink-0" />
          <span>{errorMsg}</span>
        </div>
      )}

      {/* Section 1: Ephemeral Vaults & 0zk-Only Sweep */}
      <section
        className="cloak-card p-5 space-y-4"
        aria-labelledby={`${idPrefix}-vaults-heading`}
      >
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div className="space-y-1 min-w-0">
            <div className="flex flex-wrap items-center gap-2">
              <h3
                id={`${idPrefix}-vaults-heading`}
                className="text-[14.5px] font-semibold tracking-tight flex items-center gap-1.5"
              >
                <Vault aria-hidden="true" className="h-4 w-4 shrink-0" />
                <span>Ephemeral AI Funding Vaults</span>
              </h3>
              <StatusPill
                tone="green"
                icon={<ShieldCheck aria-hidden="true" className="h-3 w-3" />}
              >
                0zk-only sweep · Public 0x EOA refused
              </StatusPill>
            </div>
            <p className="text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
              Re-shield leftover balances from one-time AI funding vaults directly back into your
              own <code className="font-mono-cloak">0zk</code> shielded pool. Sweeping to any public{" "}
              <code className="font-mono-cloak">0x</code> EOA is refused fail-closed to prevent
              linking your identity.
            </p>
          </div>

          <button
            type="button"
            className="cloak-btn-secondary inline-flex items-center gap-1.5 shrink-0"
            disabled={loading}
            onClick={() => void refreshAll()}
          >
            <RefreshCw
              aria-hidden="true"
              className={`h-3.5 w-3.5 ${loading ? "animate-spin" : ""}`}
            />
            <span>{loading ? "Refreshing…" : "Refresh"}</span>
          </button>
        </div>

        {lastSweep && (
          <div
            role="status"
            className="flex flex-wrap items-center justify-between gap-2 rounded-[8px] px-3.5 py-2.5 text-[12.5px]"
            style={{
              background: "var(--status-green-bg)",
              border: "1px solid var(--status-green-border)",
            }}
          >
            <span
              className="inline-flex items-center gap-1.5 font-medium"
              style={{ color: "var(--status-green)" }}
            >
              <CheckCircle2 aria-hidden="true" className="h-4 w-4 shrink-0" />
              <span>
                Swept {lastSweep.sweptAmountDecimal} {lastSweep.sweptTokenSymbol} from vault #
                {lastSweep.addressIndex} to {shortShieldedAddress(lastSweep.destinationPrivateAddress)}
              </span>
            </span>
            <code className="font-mono-cloak text-[11.5px]">
              {shortShieldedAddress(lastSweep.txHash)}
            </code>
          </div>
        )}

        {vaultsData?.status === "unavailable" ? (
          <div
            className="flex items-start gap-2 rounded-[8px] p-3.5 text-[12.5px]"
            style={{
              background: "var(--bg-card-subtle)",
              border: "1px solid var(--border-hairline)",
              color: "var(--text-secondary)",
            }}
          >
            <Info aria-hidden="true" className="mt-0.5 h-4 w-4 shrink-0" />
            <span>{vaultsData.reason}</span>
          </div>
        ) : !vaultsData || vaultsData.vaults.length === 0 ? (
          <p className="text-[12.5px] py-2" style={{ color: "var(--text-secondary)" }}>
            No ephemeral funding vaults recorded yet. Vaults created by 1-Click Fund Private AI will
            appear here with their live sweepable balances.
          </p>
        ) : (
          <ul className="space-y-2.5" aria-label="Ephemeral funding vaults">
            {vaultsData.vaults.map((vault) => {
              const isSwept = vault.status === "swept";
              const isSweeping = sweepingIndex === vault.addressIndex;
              const liveBalanceText =
                vault.tokenSymbol === "ETH"
                  ? `${vault.liveEthDecimal} ETH`
                  : `${vault.liveUsdcDecimal} ${vault.tokenSymbol}`;
              const statusTone = isSwept
                ? "green"
                : vault.status === "activated"
                  ? "neutral"
                  : "amber";

              return (
                <li
                  key={`${vault.addressIndex}-${vault.ephemeralAddress}`}
                  className="rounded-[8px] p-3.5 space-y-2.5"
                  style={{
                    background: "var(--bg-card-subtle)",
                    border: "1px solid var(--border-hairline)",
                  }}
                >
                  <div className="flex flex-wrap items-start justify-between gap-2">
                    <div className="space-y-0.5 min-w-0">
                      <div className="flex flex-wrap items-center gap-2">
                        <span className="text-[13px] font-semibold">
                          Vault #{vault.addressIndex} · {formatAiTargetLabel(vault.target)}
                        </span>
                        <StatusPill tone={statusTone}>{vault.status}</StatusPill>
                      </div>
                      <p
                        className="text-[12px] tabular-nums"
                        style={{ color: "var(--text-secondary)" }}
                      >
                        {chainDisplayName(vault.destinationChainId as ShieldedChainId)} · Funded{" "}
                        {vault.fundedAmountDecimal} {vault.tokenSymbol} · Live leftover{" "}
                        <strong style={{ color: "var(--text-primary)" }}>{liveBalanceText}</strong>
                      </p>
                    </div>

                    {!isSwept && canSend && ownPrivateAddress && (
                      <button
                        type="button"
                        className="cloak-btn-primary inline-flex items-center gap-1.5 shrink-0"
                        disabled={!onlineAllowed || sweepingIndex !== null}
                        onClick={() => void handleSweep(vault)}
                      >
                        {isSweeping ? (
                          <>
                            <Loader2 aria-hidden="true" className="h-3.5 w-3.5 animate-spin" />
                            <span>Sweeping to 0zk…</span>
                          </>
                        ) : (
                          <>
                            <ArrowDownToLine aria-hidden="true" className="h-3.5 w-3.5" />
                            <span>Sweep to my 0zk pool</span>
                          </>
                        )}
                      </button>
                    )}
                  </div>

                  <div
                    className="flex flex-wrap items-center justify-between gap-2 text-[11.5px]"
                    style={{ color: "var(--text-secondary)" }}
                  >
                    <div className="flex flex-wrap items-center gap-3 min-w-0">
                      <span>
                        Ephemeral:{" "}
                        <code className="font-mono-cloak">
                          {shortShieldedAddress(vault.ephemeralAddress)}
                        </code>
                      </span>
                      {vault.sweepTxHash && (
                        <span>
                          Sweep tx:{" "}
                          <code className="font-mono-cloak">
                            {shortShieldedAddress(vault.sweepTxHash)}
                          </code>
                        </span>
                      )}
                      {vault.activationTxHash && (
                        <span>
                          Activation:{" "}
                          <code className="font-mono-cloak">
                            {shortShieldedAddress(vault.activationTxHash)}
                          </code>
                        </span>
                      )}
                    </div>
                    <button
                      type="button"
                      aria-label={`Copy ephemeral address for Vault #${vault.addressIndex}`}
                      className="inline-flex items-center gap-1 underline cursor-pointer shrink-0"
                      onClick={() =>
                        onCopyAddress(
                          vault.ephemeralAddress,
                          `Ephemeral vault #${vault.addressIndex}`
                        )
                      }
                    >
                      <Copy aria-hidden="true" className="h-3 w-3" />
                      <span>Copy address</span>
                    </button>
                  </div>
                </li>
              );
            })}
          </ul>
        )}
      </section>

      {/* Section 2: Live Privacy Self-Audit */}
      <section
        className="cloak-card p-5 space-y-4"
        aria-labelledby={`${idPrefix}-audit-heading`}
      >
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div className="space-y-1">
            <div className="flex flex-wrap items-center gap-2">
              <h3
                id={`${idPrefix}-audit-heading`}
                className="text-[14.5px] font-semibold tracking-tight flex items-center gap-1.5"
              >
                <ShieldCheck aria-hidden="true" className="h-4 w-4 shrink-0" />
                <span>Live Privacy Self-Audit</span>
              </h3>
              {auditReport && (
                <StatusPill tone={allAuditPassed ? "green" : "amber"}>
                  {allAuditPassed ? "All checks passing" : "Attention required"}
                </StatusPill>
              )}
            </div>
            <p className="text-[12px] tabular-nums" style={{ color: "var(--text-secondary)" }}>
              {auditReport
                ? `Chain ${auditReport.chainId} · Audited ${new Date(
                    auditReport.auditedAtUnix * 1000
                  ).toLocaleTimeString()}`
                : "Cryptographic verification of local state encryption, pinned ZK artifacts, RPC quorum, Chainlink oracle, and ephemeral isolation."}
            </p>
          </div>
        </div>

        {auditData?.status === "unavailable" || !auditReport ? (
          <div
            className="flex items-start gap-2 rounded-[8px] p-3.5 text-[12.5px]"
            style={{
              background: "var(--bg-card-subtle)",
              border: "1px solid var(--border-hairline)",
              color: "var(--text-secondary)",
            }}
          >
            <Info aria-hidden="true" className="mt-0.5 h-4 w-4 shrink-0" />
            <span>
              {auditData?.reason ??
                "Live privacy self-audit is not available yet for the current session."}
            </span>
          </div>
        ) : (
          <ul
            className="grid gap-2.5 sm:grid-cols-2"
            aria-label="Privacy self-audit checklist"
          >
            {auditChecks.map((check) => (
              <li
                key={check.id}
                className="rounded-[8px] p-3 space-y-1"
                style={{
                  background: check.passed ? "var(--bg-card-subtle)" : "var(--status-red-bg)",
                  border: check.passed
                    ? "1px solid var(--border-hairline)"
                    : "1px solid var(--status-red-border)",
                }}
              >
                <div className="flex items-center justify-between gap-2">
                  <span className="text-[12.5px] font-semibold">{check.label}</span>
                  {check.passed ? (
                    <CheckCircle2
                      aria-label="Passed"
                      className="h-4 w-4 shrink-0"
                      style={{ color: "var(--status-green)" }}
                    />
                  ) : (
                    <AlertTriangle
                      aria-label="Failed"
                      className="h-4 w-4 shrink-0"
                      style={{ color: "var(--status-red)" }}
                    />
                  )}
                </div>
                <p
                  className="text-[11.5px] tabular-nums"
                  style={{ color: "var(--text-secondary)" }}
                >
                  {check.detail}
                </p>
              </li>
            ))}
          </ul>
        )}

        {auditReport?.cryptoPosture && (
          <div
            className="rounded-[8px] p-3.5 space-y-1.5 text-[11.5px]"
            style={{
              background: "var(--bg-card-subtle)",
              border: "1px solid var(--border-hairline)",
              color: "var(--text-secondary)",
            }}
          >
            <div className="text-[12.5px] font-semibold" style={{ color: "var(--text-primary)" }}>
              Cryptographic Posture (5-Layer Boundary · 4 Unified Rails)
            </div>
            <div>Account Auth: {auditReport.cryptoPosture.accountAuthorization}</div>
            <div>Proof / Wrapper: {auditReport.cryptoPosture.applicationProofAndWrapper}</div>
            <div>Privacy Rail Spend: {auditReport.cryptoPosture.privacyRailSpendAuth}</div>
            <div>Note Encryption: {auditReport.cryptoPosture.noteEncryption}</div>
            <div>Recovery Authority: {auditReport.cryptoPosture.recoveryAndUpgradeAuthority}</div>
            <div className="pt-1">
              Unified Rails: (1) RAILGUN v2 Kohaku (Groth16 BN254 classical ZK) · (2) Privacy Pools v2
              @0xbow/sdk@1.1.0 (Groth16 BN254 + bulk ASP) · (3) LeanSPHINCS + EIP-8141/8250 Frames
              (Daisugi devnet-0 software PQ auth only) · (4) leanPCS WHIR PR #15 (synthetic non-ZK only)
            </div>
            {auditReport.networkPrivacyInventory && (
              <div className="pt-1">
                Tor Request Inventory ({auditReport.networkPrivacyInventory.isolatedTorRequestClasses.length} classes):{" "}
                {auditReport.networkPrivacyInventory.isolatedTorRequestClasses.join(", ")}
              </div>
            )}
          </div>
        )}

        <div
          className="rounded-[8px] p-3.5 space-y-2.5 text-[11.5px]"
          style={{
            background: "var(--bg-card-subtle)",
            border: "1px solid var(--border-hairline)",
            color: "var(--text-secondary)",
          }}
        >
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-[12.5px] font-semibold" style={{ color: "var(--text-primary)" }}>
                Experimental leanPCS WHIR Lab
              </span>
              <StatusPill tone="amber">Non-ZK Prototype GF(2^192) · Synthetic Only</StatusPill>
            </div>
            <div className="flex items-center gap-2">
              <select
                aria-label="WHIR variables"
                value={whirVars}
                onChange={(e) => setWhirVars(Number(e.target.value))}
                className="rounded-[6px] px-2 py-1 text-[11.5px]"
                style={{
                  background: "var(--bg-canvas)",
                  border: "1px solid var(--border-hairline)",
                  color: "var(--text-primary)",
                }}
              >
                {[15, 16, 17, 18].map((n) => (
                  <option key={n} value={n}>
                    n={n} (2^{n})
                  </option>
                ))}
              </select>
              <button
                type="button"
                disabled={whirRunning}
                onClick={async () => {
                  setWhirRunning(true);
                  try {
                    const r = await shieldedWalletIpc.leanPcsProveWhir({
                      numVariables: whirVars,
                      syntheticSeedTag: 42,
                      witnessClassification: "synthetic_test_fixture",
                    });
                    setWhirResp(r);
                  } finally {
                    setWhirRunning(false);
                  }
                }}
                className="rounded-[6px] px-2.5 py-1 text-[11.5px] font-medium"
                style={{
                  background: "var(--accent)",
                  color: "var(--accent-fg, #fff)",
                }}
              >
                {whirRunning ? "Proving…" : "Run WHIR Proof"}
              </button>
            </div>
          </div>
          <p>
            Runs real upstream leanEthereum/leanPCS WHIR commit/open/verify inside the native Rust
            engine. Real wallet notes are hard-blocked until ZK-WHIR v1.
          </p>
          {whirResp?.result && (
            <div className="tabular-nums space-y-0.5" style={{ color: "var(--text-primary)" }}>
              <div>
                Verified={String(whirResp.result.verifiedByUpstreamWhir)} · ZK=
                {String(whirResp.result.isZeroKnowledge)} · n={whirResp.result.numVariables} (
                {whirResp.result.committedWords.toLocaleString()} words) · wire=
                {whirResp.result.claimWireBytes} B
              </div>
              <div>
                commit {(whirResp.result.commitTimeUs / 1000).toFixed(2)} ms · open{" "}
                {(whirResp.result.openTimeUs / 1000).toFixed(2)} ms · verify{" "}
                {(whirResp.result.verifyTimeUs / 1000).toFixed(2)} ms · RSS{" "}
                {(whirResp.result.peakRssBytes / 1_048_576).toFixed(1)} MB
              </div>
            </div>
          )}
          {whirResp?.status === "unavailable" && whirResp.reason && (
            <div>{whirResp.reason}</div>
          )}
        </div>
      </section>
    </div>
  );
}
