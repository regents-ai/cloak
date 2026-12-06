import { useCallback, useEffect, useState } from "react";
import {
  Bell,
  CheckCircle2,
  CircleDashed,
  Cpu,
  FileCheck2,
  FileDown,
  FileSearch,
  FunctionSquare,
  LoaderCircle,
  RefreshCw,
  ShieldCheck,
  Signature,
  TriangleAlert,
  XCircle,
} from "lucide-react";
import { cloakIpc } from "../lib/ipc";
import {
  DOOR_ROUTE_META,
  formatRelativeTime,
  type ExpiryTestAlertResultDto,
  type ExportTrustBundleResultDto,
  type NearSignature,
  type SessionCloudReceiptDto,
  type TrustProofsSnapshotDto,
  type VerifyReceiptBundleResultDto,
} from "../types/cloak";
import { CopySnippet, Disclosure, Modal, StatusPill } from "./Controls";
import { SentDialog } from "./ChatTurnDetails";
import { OutsideLink } from "./Feedback";

function signatureBadge(signature: NearSignature): { label: string; tone: "green" | "amber" | "red" } {
  switch (signature.state) {
    case "modelVerified":
      return { label: "Model TEE signed", tone: "green" };
    case "gatewayVerified":
      return { label: "Gateway signed", tone: "green" };
    case "invalidBlocked":
    case "unavailableBlocked":
      return { label: "Blocked signature", tone: "red" };
    default:
      return { label: "Signature unavailable", tone: "amber" };
  }
}

function codeSignatureTone(status: string): "green" | "amber" | "red" | "neutral" {
  switch (status) {
    case "signed_valid":
      return "green";
    case "unsigned":
    case "dev_unverified":
      return "amber";
    case "invalid":
      return "red";
    default:
      return "neutral";
  }
}

function freshnessCopy(proofAgeSecs: number): string {
  if (proofAgeSecs === 0) {
    return "Cloak checks the hardware before every NEAR AI send.";
  }
  const mins = Math.round(proofAgeSecs / 60);
  if (mins >= 60) {
    return "Cloak checks the hardware on each send unless verified within the last hour.";
  }
  return `Cloak checks the hardware on each send unless verified within the last ${mins} minutes.`;
}

function CardHeader({
  icon,
  title,
  action,
}: {
  icon: React.ReactNode;
  title: string;
  action?: React.ReactNode;
}) {
  return (
    <div className="flex flex-wrap items-center justify-between gap-2">
      <div className="flex items-center gap-1.5 text-[12px] font-semibold" style={{ color: "var(--text-secondary)" }}>
        {icon}
        <span>{title}</span>
      </div>
      {action}
    </div>
  );
}

function KvRow({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <div className="grid grid-cols-1 gap-1 sm:grid-cols-[132px_minmax(0,1fr)] sm:items-center sm:gap-3 text-[12.5px]">
      <span style={{ color: "var(--text-secondary)" }}>{label}</span>
      <div className="min-w-0 flex flex-wrap items-center gap-2">{children}</div>
    </div>
  );
}

/**
 * Verifiable Privacy & Trust/Proofs dialog for Regents Cloak on Windows:
 * 1. Live Hardware TEE & Hybrid PQ TLS Attestation
 * 2. Build & Release Verification (SHA-256, Authenticode, updater key, sidecars, PowerShell commands)
 * 3. Repo-Checked Formal Specs & Live Safeguards on this PC
 * 4. zkAPI 30-Day Expiry Tracking & Honest Windows Toast Alert Test
 * 5. Cross-Platform Redacted Cloud Receipt Exporter & On-Disk SHA-256 Verifier
 */
export default function TrustProofsDialog({
  onClose,
  onAnnounce,
}: {
  onClose: () => void;
  onAnnounce?: (msg: string) => void;
}) {
  const [snapshot, setSnapshot] = useState<TrustProofsSnapshotDto | null>(null);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);

  const [checkingNear, setCheckingNear] = useState(false);
  const [nearError, setNearError] = useState<string | null>(null);
  const [startingTor, setStartingTor] = useState(false);

  const [showSidecars, setShowSidecars] = useState(false);
  const [showCommands, setShowCommands] = useState(false);
  const [showFormalSpecs, setShowFormalSpecs] = useState(false);

  const [testingAlert, setTestingAlert] = useState(false);
  const [alertResult, setAlertResult] = useState<ExpiryTestAlertResultDto | null>(null);

  const [exporting, setExporting] = useState(false);
  const [exportResult, setExportResult] = useState<ExportTrustBundleResultDto | null>(null);
  const [exportError, setExportError] = useState<string | null>(null);

  const [verifyingFile, setVerifyingFile] = useState(false);
  const [verifyResult, setVerifyResult] = useState<VerifyReceiptBundleResultDto | null>(null);
  const [verifyError, setVerifyError] = useState<string | null>(null);

  const [inspectedReceipt, setInspectedReceipt] = useState<SessionCloudReceiptDto | null>(null);

  const refresh = useCallback(async () => {
    setLoading(true);
    setLoadError(null);
    try {
      const next = await cloakIpc.getTrustProofsSnapshot();
      setSnapshot(next);
    } catch (err) {
      setLoadError(err instanceof Error ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const handleCheckNear = async () => {
    if (!snapshot) return;
    setCheckingNear(true);
    setNearError(null);
    try {
      const result = await cloakIpc.verifyNearTee(snapshot.hardware.selectedModel);
      if (!result.ok) {
        setNearError(result.summary);
      }
      await refresh();
    } catch (err) {
      setNearError(err instanceof Error ? err.message : String(err));
    } finally {
      setCheckingNear(false);
    }
  };

  const handleStartTor = async () => {
    setStartingTor(true);
    setNearError(null);
    try {
      await cloakIpc.startTorDaemon();
      await refresh();
    } catch (err) {
      setNearError(err instanceof Error ? err.message : String(err));
    } finally {
      setStartingTor(false);
    }
  };

  const handleTestAlert = async () => {
    setTestingAlert(true);
    setAlertResult(null);
    try {
      const res = await cloakIpc.sendExpiryTestAlert();
      setAlertResult(res);
    } catch (err) {
      setAlertResult({
        ok: false,
        message: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setTestingAlert(false);
    }
  };

  const handleExportBundle = async () => {
    setExporting(true);
    setExportResult(null);
    setExportError(null);
    try {
      const res = await cloakIpc.exportTrustReceiptBundle();
      if (res) {
        setExportResult(res);
        onAnnounce?.(`Saved ${res.fileName}`);
      }
    } catch (err) {
      setExportError(err instanceof Error ? err.message : String(err));
    } finally {
      setExporting(false);
    }
  };

  const handleVerifyFile = async () => {
    setVerifyingFile(true);
    setVerifyResult(null);
    setVerifyError(null);
    try {
      const res = await cloakIpc.verifyTrustReceiptFile();
      if (res) {
        setVerifyResult(res);
      }
    } catch (err) {
      setVerifyError(err instanceof Error ? err.message : String(err));
    } finally {
      setVerifyingFile(false);
    }
  };

  return (
    <>
      <Modal
        open
        title="Trust & Proofs"
        subtitle="Proof of what Cloak runs and what it sends."
        onClose={onClose}
        maxWidth="max-w-2xl"
      >
        {loading && !snapshot ? (
          <div className="flex items-center gap-2 py-8 text-[13px]" style={{ color: "var(--text-secondary)" }}>
            <LoaderCircle aria-hidden="true" className="h-4 w-4 animate-spin" />
            <span>Running local verification checks…</span>
          </div>
        ) : loadError && !snapshot ? (
          <div className="space-y-3 py-4">
            <p className="text-[13px]" style={{ color: "var(--status-red)" }}>
              {loadError}
            </p>
            <button type="button" className="cloak-btn-secondary" onClick={() => void refresh()}>
              Retry
            </button>
          </div>
        ) : snapshot ? (
          <div className="space-y-3.5">
            {/* Profile pill strip */}
            <div className="flex flex-wrap items-center justify-between gap-2">
              <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                Zero telemetry · All checks run locally on this PC
              </p>
              <StatusPill
                tone={snapshot.securityProfile === "LocalOnly" ? "green" : "neutral"}
                icon={<ShieldCheck aria-hidden="true" className="h-3 w-3" />}
              >
                {snapshot.profileTitle}
              </StatusPill>
            </div>

            {/* 1. Secure Hardware */}
            <section className="cloak-card p-4 space-y-2.5">
              <CardHeader
                icon={<Cpu aria-hidden="true" className="h-3.5 w-3.5" />}
                title="Secure Hardware"
                action={
                  snapshot.hardware.allowsNear &&
                  (snapshot.hardware.nearTor && !snapshot.hardware.torRunning ? (
                    <button
                      type="button"
                      className="cloak-btn-secondary inline-flex items-center gap-1.5"
                      disabled={startingTor}
                      onClick={() => void handleStartTor()}
                    >
                      {startingTor ? (
                        <LoaderCircle aria-hidden="true" className="h-3.5 w-3.5 animate-spin" />
                      ) : null}
                      {startingTor ? "Starting Tor…" : "Start Tor"}
                    </button>
                  ) : (
                    <button
                      type="button"
                      className="cloak-btn-secondary inline-flex items-center gap-1.5"
                      disabled={checkingNear || !snapshot.hardware.nearSidecarAvailable}
                      onClick={() => void handleCheckNear()}
                    >
                      {checkingNear ? (
                        <LoaderCircle aria-hidden="true" className="h-3.5 w-3.5 animate-spin" />
                      ) : (
                        <RefreshCw aria-hidden="true" className="h-3.5 w-3.5" />
                      )}
                      {checkingNear ? "Checking…" : "Check Now"}
                    </button>
                  ))
                }
              />

              {!snapshot.hardware.allowsNear ? (
                <p className="text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
                  {snapshot.hardware.profileTitle} turns off NEAR AI, so Cloak makes no hardware checks.
                </p>
              ) : (
                <div className="space-y-2">
                  {snapshot.hardware.lastProof ? (
                    <div className="space-y-1">
                      <StatusPill
                        tone="green"
                        icon={<CheckCircle2 aria-hidden="true" className="h-3 w-3" />}
                      >
                        Verified
                      </StatusPill>
                      <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                        {snapshot.hardware.lastProof.model} ·{" "}
                        {snapshot.hardware.lastProof.modelServers}{" "}
                        {snapshot.hardware.lastProof.modelServers === 1 ? "server" : "servers"},{" "}
                        {snapshot.hardware.lastProof.gpus}{" "}
                        {snapshot.hardware.lastProof.gpus === 1 ? "GPU" : "GPUs"} · checked{" "}
                        {formatRelativeTime(snapshot.hardware.lastProof.checkedAt)}
                      </p>
                    </div>
                  ) : snapshot.hardware.nearTor && !snapshot.hardware.torRunning ? (
                    <div className="space-y-1">
                      <StatusPill tone="neutral">Tor Stopped</StatusPill>
                      <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                        Start Tor to run hardware checks through Tor, or turn off Tor for NEAR AI.
                      </p>
                    </div>
                  ) : !snapshot.hardware.nearSidecarAvailable ? (
                    <div className="space-y-1">
                      <StatusPill tone="amber">Helper missing</StatusPill>
                      <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                        The `cloak-near` hardware verifier binary is not bundled in this dev run.
                      </p>
                    </div>
                  ) : (
                    <div className="space-y-1">
                      <StatusPill tone="neutral">Not checked</StatusPill>
                      <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                        {freshnessCopy(snapshot.hardware.proofAgeSecs)}
                      </p>
                    </div>
                  )}

                  {nearError && (
                    <p className="text-[12px]" style={{ color: "var(--status-amber)" }}>
                      {nearError}
                    </p>
                  )}

                  {snapshot.hardware.lastProof && (
                    <div
                      className="space-y-1.5 pt-2"
                      style={{ borderTop: "1px solid var(--border-hairline)" }}
                    >
                      <KvRow label="Connection">
                        <span>
                          {snapshot.hardware.lastProof.hybridPqc ? "Post-quantum" : "Standard"} encryption ·{" "}
                          {snapshot.hardware.lastProof.routeLabel}
                          {snapshot.hardware.lastProof.tlsProtocol
                            ? ` (${snapshot.hardware.lastProof.tlsProtocol}${
                                snapshot.hardware.lastProof.tlsKeyExchange
                                  ? ` · ${snapshot.hardware.lastProof.tlsKeyExchange}`
                                  : ""
                              })`
                            : ""}
                        </span>
                      </KvRow>
                      <KvRow label="Model / TLS key">
                        <code className="font-mono-cloak text-[11.5px]">
                          {snapshot.hardware.lastProof.modelKeyFingerprint} ·{" "}
                          {snapshot.hardware.lastProof.gatewayTlsSha256}
                        </code>
                      </KvRow>
                    </div>
                  )}

                  <KvRow label="Signatures">
                    <span>
                      {snapshot.hardware.nearRequireSignature
                        ? "Required: replies without a valid Ed25519 signature are blocked."
                        : "Optional: warns if missing in Chat; blocks if invalid."}
                    </span>
                  </KvRow>
                </div>
              )}
            </section>

            {/* 2. Release & Local Integrity */}
            <section className="cloak-card p-4 space-y-2.5">
              <CardHeader
                icon={<Signature aria-hidden="true" className="h-3.5 w-3.5" />}
                title="Release"
                action={
                  <button
                    type="button"
                    className="cloak-btn-secondary inline-flex items-center gap-1.5"
                    disabled={loading}
                    onClick={() => void refresh()}
                  >
                    {loading ? (
                      <LoaderCircle aria-hidden="true" className="h-3.5 w-3.5 animate-spin" />
                    ) : (
                      <RefreshCw aria-hidden="true" className="h-3.5 w-3.5" />
                    )}
                    Verify Now
                  </button>
                }
              />

              <div className="space-y-2">
                <KvRow label="Version">
                  <span className="font-medium">
                    {snapshot.release.version} ({snapshot.release.platform})
                  </span>
                </KvRow>

                <KvRow label="Fingerprint">
                  {snapshot.release.binarySha256 ? (
                    <div className="w-full">
                      <CopySnippet
                        value={snapshot.release.binarySha256}
                        label="binary SHA-256"
                        onCopied={onAnnounce}
                      />
                    </div>
                  ) : (
                    <StatusPill tone="neutral">Unavailable</StatusPill>
                  )}
                </KvRow>

                <KvRow label="Windows Signature">
                  <StatusPill tone={codeSignatureTone(snapshot.release.codeSignature.status)}>
                    {snapshot.release.codeSignature.pillLabel}
                  </StatusPill>
                  <span className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                    {snapshot.release.codeSignature.signer ?? snapshot.release.codeSignature.detail}
                  </span>
                </KvRow>

                {snapshot.release.codeSignature.thumbprint && (
                  <KvRow label="Cert Thumbprint">
                    <div className="w-full">
                      <CopySnippet
                        value={snapshot.release.codeSignature.thumbprint}
                        label="certificate thumbprint"
                        onCopied={onAnnounce}
                      />
                    </div>
                  </KvRow>
                )}

                <KvRow label="Sidecar Binaries">
                  {(() => {
                    const present = snapshot.release.bundledBinaries.filter((b) => b.present).length;
                    const total = snapshot.release.bundledBinaries.length;
                    return (
                      <>
                        <StatusPill tone={present === total ? "green" : "neutral"}>
                          {present}/{total} Hashed
                        </StatusPill>
                        <span className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                          On-disk SHA-256 computed for bundled helpers present on this PC.
                        </span>
                      </>
                    );
                  })()}
                </KvRow>

                <KvRow label="Update Key">
                  {snapshot.release.updaterKeyFingerprint ? (
                    <div className="w-full space-y-1">
                      <div className="flex items-center gap-2">
                        <StatusPill tone="green">Pinned (Ed25519)</StatusPill>
                        <span className="text-[11.5px]" style={{ color: "var(--text-muted)" }}>
                          Tauri updater minisign key SHA-256
                        </span>
                      </div>
                      <CopySnippet
                        value={snapshot.release.updaterKeyFingerprint}
                        label="update key fingerprint"
                        onCopied={onAnnounce}
                      />
                    </div>
                  ) : (
                    <StatusPill tone="neutral">Not embedded</StatusPill>
                  )}
                </KvRow>

                <KvRow label="ML-DSA-65 Key">
                  <StatusPill tone="neutral">Not enrolled</StatusPill>
                  <span className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                    Post-quantum co-signatures are not yet enrolled on Windows releases.
                  </span>
                </KvRow>

                <KvRow label="Compare">
                  <OutsideLink href={snapshot.release.githubReleasesUrl} label="GitHub Releases" />
                  <OutsideLink href={snapshot.release.websiteInstallUrl} label="Website" />
                </KvRow>

                <Disclosure
                  title="Sidecar Hashes"
                  subtitle={`${snapshot.release.bundledBinaries.filter((b) => b.present).length} present`}
                  open={showSidecars}
                  onToggle={() => setShowSidecars((v) => !v)}
                >
                  <ul className="space-y-2">
                    {snapshot.release.bundledBinaries.map((bin) => (
                      <li key={bin.name} className="space-y-1">
                        <div className="flex items-center gap-2 text-[12px]">
                          {bin.present ? (
                            <CheckCircle2
                              aria-hidden="true"
                              className="h-3.5 w-3.5 shrink-0"
                              style={{ color: "var(--status-green)" }}
                            />
                          ) : (
                            <CircleDashed
                              aria-hidden="true"
                              className="h-3.5 w-3.5 shrink-0"
                              style={{ color: "var(--text-muted)" }}
                            />
                          )}
                          <span className="font-mono-cloak font-semibold">{bin.name}</span>
                          <span className="truncate" style={{ color: "var(--text-secondary)" }}>
                            {bin.path ?? bin.detail}
                          </span>
                        </div>
                        {bin.sha256 && (
                          <CopySnippet
                            value={bin.sha256}
                            label={`${bin.name} SHA-256`}
                            onCopied={onAnnounce}
                          />
                        )}
                      </li>
                    ))}
                  </ul>
                </Disclosure>

                <Disclosure
                  title="PowerShell Verification Commands"
                  subtitle={`${snapshot.release.verificationCommands.length} commands`}
                  open={showCommands}
                  onToggle={() => setShowCommands((v) => !v)}
                >
                  <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                    An app can&apos;t vouch for itself. Run these in PowerShell and compare the hashes with GitHub
                    Releases.
                  </p>
                  <div className="space-y-2">
                    {snapshot.release.verificationCommands.map((cmd) => (
                      <div key={cmd.label} className="space-y-1">
                        <p className="text-[11.5px] font-semibold" style={{ color: "var(--text-secondary)" }}>
                          {cmd.label}
                        </p>
                        <CopySnippet value={cmd.command} label={cmd.label} onCopied={onAnnounce} />
                      </div>
                    ))}
                  </div>
                </Disclosure>
              </div>
            </section>

            {/* 3. Formal Proofs & Live Safeguards */}
            <section className="cloak-card p-4 space-y-2.5">
              <CardHeader
                icon={<FunctionSquare aria-hidden="true" className="h-3.5 w-3.5" />}
                title="Formal Proofs"
              />

              <div className="flex flex-wrap items-center gap-2">
                <StatusPill tone="green">
                  {snapshot.formal.tlaModelCount} TLA+ models ({snapshot.formal.tlaConfigCount} checks)
                </StatusPill>
                <StatusPill tone={snapshot.formal.z3UnsupportedCount === 0 ? "green" : "amber"}>
                  {snapshot.formal.z3UnsupportedCount === 0
                    ? `${snapshot.formal.z3EvaluatedCount} Z3 checks`
                    : `${snapshot.formal.z3EvaluatedCount} Z3 checks · ${snapshot.formal.z3UnsupportedCount} unsupported`}
                </StatusPill>
              </div>

              <p className="text-[12px] leading-relaxed" style={{ color: "var(--text-secondary)" }}>
                {snapshot.formal.scopeDisclaimer}
              </p>

              <div
                className="space-y-1.5 pt-2"
                style={{ borderTop: "1px solid var(--border-hairline)" }}
              >
                <KvRow label="Active Safeguards">
                  <span>
                    {snapshot.formal.liveSafeguards.firewallLevel} firewall · Secret Tripwire{" "}
                    {snapshot.formal.liveSafeguards.blockSecrets ? "on" : "off"} · Entity masking{" "}
                    {snapshot.formal.liveSafeguards.maskEntities ? "on" : "off"} · Neural PII{" "}
                    {snapshot.formal.liveSafeguards.neuralPii ? "on" : "off"}
                  </span>
                </KvRow>
                <KvRow label="Tor & Sealed VM">
                  <span>
                    Tor: {snapshot.formal.liveSafeguards.torState}
                    {snapshot.formal.liveSafeguards.torBootstrapPercent > 0
                      ? ` (${snapshot.formal.liveSafeguards.torBootstrapPercent}%)`
                      : ""}{" "}
                    · Hyper-V VM: {snapshot.formal.liveSafeguards.vmState}
                  </span>
                </KvRow>
              </div>

              <Disclosure
                title="Spec Details (Repo-Checked)"
                subtitle={`${snapshot.formal.stateMachines.length + snapshot.formal.containmentPolicies.length} specs`}
                open={showFormalSpecs}
                onToggle={() => setShowFormalSpecs((v) => !v)}
              >
                <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                  {snapshot.formal.z3SummaryNote}
                </p>
                <div className="space-y-2">
                  {[...snapshot.formal.stateMachines, ...snapshot.formal.containmentPolicies].map((spec) => (
                    <div
                      key={spec.id}
                      className="rounded-[7px] p-2.5 space-y-1"
                      style={{
                        background: "var(--bg-card-subtle)",
                        border: "1px solid var(--border-hairline)",
                      }}
                    >
                      <div className="flex flex-wrap items-center gap-1.5 text-[12px]">
                        <span className="font-mono-cloak font-semibold">{spec.name}</span>
                        <span className="text-[11px]" style={{ color: "var(--text-muted)" }}>
                          · {spec.engine}
                        </span>
                      </div>
                      <p className="text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
                        {spec.mappedCode}
                      </p>
                      <p className="font-mono-cloak text-[11px]" style={{ color: "var(--accent-primary)" }}>
                        {spec.invariants.join(" · ")}
                      </p>
                    </div>
                  ))}
                </div>
              </Disclosure>
            </section>

            {/* 4. Expiry Alerts */}
            <section className="cloak-card p-4 space-y-2.5">
              <CardHeader
                icon={<Bell aria-hidden="true" className="h-3.5 w-3.5" />}
                title="Expiry Alerts"
                action={
                  <button
                    type="button"
                    className="cloak-btn-secondary inline-flex items-center gap-1.5"
                    disabled={testingAlert}
                    onClick={() => void handleTestAlert()}
                  >
                    {testingAlert ? (
                      <LoaderCircle aria-hidden="true" className="h-3.5 w-3.5 animate-spin" />
                    ) : null}
                    {testingAlert ? "Testing…" : "Test Alert"}
                  </button>
                }
              />

              <div className="flex flex-wrap items-center gap-2">
                <StatusPill
                  tone={
                    snapshot.expiry.depositExpiresAt
                      ? "amber"
                      : snapshot.expiry.vmRunning
                        ? "green"
                        : "neutral"
                  }
                >
                  {snapshot.expiry.depositExpiresAt
                    ? "Deposit Active"
                    : snapshot.expiry.vmRunning
                      ? "No Deposit"
                      : "VM Stopped"}
                </StatusPill>
                <StatusPill tone="neutral">In-app only (no background scheduler yet)</StatusPill>
              </div>

              <p className="text-[12px] leading-relaxed" style={{ color: "var(--text-secondary)" }}>
                {snapshot.expiry.summary}
              </p>

              {snapshot.expiry.reminders.length > 0 && (
                <ul className="grid grid-cols-1 gap-1.5 sm:grid-cols-2">
                  {snapshot.expiry.reminders.map((rem) => (
                    <li
                      key={rem.id}
                      className="flex items-center justify-between gap-2 rounded-[6px] px-2.5 py-1.5 text-[11.5px]"
                      style={{
                        background: "var(--bg-card-subtle)",
                        border: "1px solid var(--border-hairline)",
                      }}
                    >
                      <span className="font-medium">{rem.label}</span>
                      <span style={{ color: "var(--text-secondary)" }}>
                        {new Date(rem.fireAt).toLocaleDateString()} · {rem.status}
                      </span>
                    </li>
                  ))}
                </ul>
              )}

              {alertResult && (
                <p
                  className="flex items-start gap-1.5 text-[12px]"
                  style={{ color: alertResult.ok ? "var(--status-green)" : "var(--status-amber)" }}
                >
                  {alertResult.ok ? (
                    <CheckCircle2 aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0" />
                  ) : (
                    <TriangleAlert aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0" />
                  )}
                  <span>{alertResult.message}</span>
                </p>
              )}
            </section>

            {/* 5. Receipts */}
            <section className="cloak-card p-4 space-y-2.5">
              <CardHeader
                icon={<FileCheck2 aria-hidden="true" className="h-3.5 w-3.5" />}
                title="Receipts"
                action={
                  <div className="flex items-center gap-2">
                    <button
                      type="button"
                      className="cloak-btn-secondary inline-flex items-center gap-1.5"
                      disabled={verifyingFile}
                      onClick={() => void handleVerifyFile()}
                    >
                      {verifyingFile ? (
                        <LoaderCircle aria-hidden="true" className="h-3.5 w-3.5 animate-spin" />
                      ) : (
                        <FileSearch aria-hidden="true" className="h-3.5 w-3.5" />
                      )}
                      Verify File…
                    </button>
                    <button
                      type="button"
                      className="cloak-btn-primary inline-flex items-center gap-1.5"
                      disabled={exporting}
                      onClick={() => void handleExportBundle()}
                    >
                      {exporting ? (
                        <LoaderCircle aria-hidden="true" className="h-3.5 w-3.5 animate-spin" />
                      ) : (
                        <FileDown aria-hidden="true" className="h-3.5 w-3.5" />
                      )}
                      Export…
                    </button>
                  </div>
                }
              />

              <div>
                <p className="text-[13px] font-medium">
                  {snapshot.receipts.length} cloud{" "}
                  {snapshot.receipts.length === 1 ? "receipt" : "receipts"} this session
                </p>
                <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                  Shows what left this PC, where it went, and its SHA-256 proof. Never your prompts, secrets, or
                  private details. Pre-send stops that never left this PC are excluded.
                </p>
              </div>

              {snapshot.receipts.length > 0 && (
                <ul className="space-y-1.5 pt-1">
                  {snapshot.receipts.slice(0, 5).map((item) => {
                    const badge = item.nearSignature ? signatureBadge(item.nearSignature) : null;
                    return (
                      <li
                        key={item.request.turnId}
                        className="flex flex-wrap items-center justify-between gap-2 rounded-[7px] px-2.5 py-2"
                        style={{
                          background: "var(--bg-card-subtle)",
                          border: "1px solid var(--border-hairline)",
                        }}
                      >
                        <div className="min-w-0">
                          <p className="truncate text-[12px] font-medium">
                            {DOOR_ROUTE_META[item.request.route].shortLabel} · {item.request.model}
                          </p>
                          <p className="truncate text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
                            {item.request.destination} · {item.request.viaTor ? "Tor" : "Direct HTTPS"} ·{" "}
                            {formatRelativeTime(item.request.sentAt)}
                            {item.request.maskedCount > 0 ? ` · ${item.request.maskedCount} shielded` : ""}
                          </p>
                        </div>
                        <div className="flex items-center gap-2">
                          {badge && <StatusPill tone={badge.tone}>{badge.label}</StatusPill>}
                          <button
                            type="button"
                            className="cloak-btn-secondary text-[11.5px] px-2 py-1"
                            onClick={() => setInspectedReceipt(item)}
                          >
                            Inspect
                          </button>
                        </div>
                      </li>
                    );
                  })}
                  {snapshot.receipts.length > 5 && (
                    <li className="text-[11.5px]" style={{ color: "var(--text-muted)" }}>
                      + {snapshot.receipts.length - 5} earlier receipt
                      {snapshot.receipts.length - 5 === 1 ? "" : "s"} included in export
                    </li>
                  )}
                </ul>
              )}

              {exportResult && (
                <p className="flex items-start gap-1.5 text-[12px]" style={{ color: "var(--status-green)" }}>
                  <CheckCircle2 aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0" />
                  <span>
                    Saved {exportResult.fileName} (owner-only, {exportResult.entryCount}{" "}
                    {exportResult.entryCount === 1 ? "receipt" : "receipts"}). Digest{" "}
                    {exportResult.bundleSha256.slice(0, 12)}…
                  </span>
                </p>
              )}

              {exportError && (
                <p className="flex items-start gap-1.5 text-[12px]" style={{ color: "var(--status-amber)" }}>
                  <TriangleAlert aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0" />
                  <span>Couldn&apos;t export receipts: {exportError}</span>
                </p>
              )}

              {verifyResult && (
                <p
                  className="flex items-start gap-1.5 text-[12px]"
                  style={{ color: verifyResult.valid ? "var(--status-green)" : "var(--status-red)" }}
                >
                  {verifyResult.valid ? (
                    <CheckCircle2 aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0" />
                  ) : (
                    <XCircle aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0" />
                  )}
                  <span>
                    {verifyResult.valid
                      ? `Verified ${verifyResult.fileName}: SHA-256 intact (${verifyResult.entryCount} ${
                          verifyResult.entryCount === 1 ? "receipt" : "receipts"
                        }${verifyResult.release ? `, build ${verifyResult.release}` : ""}, digest ${verifyResult.bundleSha256?.slice(
                          0,
                          12
                        )}…).`
                      : verifyResult.error
                        ? `Couldn't verify ${verifyResult.fileName}: ${verifyResult.error}`
                        : verifyResult.unsupportedSchemaVersion
                          ? `Unsupported schema version ${verifyResult.schemaVersion ?? "?"} in ${verifyResult.fileName}.`
                          : `Integrity check failed for ${verifyResult.fileName}: file contents do not match bundleSHA256 (${verifyResult.bundleSha256?.slice(
                              0,
                              12
                            )}…).`}
                  </span>
                </p>
              )}

              {verifyError && (
                <p className="flex items-start gap-1.5 text-[12px]" style={{ color: "var(--status-red)" }}>
                  <XCircle aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0" />
                  <span>Couldn&apos;t verify file: {verifyError}</span>
                </p>
              )}
            </section>
          </div>
        ) : null}

        <div
          className="mt-4 flex items-center justify-end gap-2 pt-3"
          style={{ borderTop: "1px solid var(--border-hairline)" }}
        >
          <button type="button" className="cloak-btn-primary" onClick={onClose}>
            Done
          </button>
        </div>
      </Modal>

      <SentDialog
        key={inspectedReceipt?.request.turnId ?? "none"}
        request={inspectedReceipt?.request}
        signature={inspectedReceipt?.nearSignature ?? undefined}
        waiting={false}
        onClose={() => setInspectedReceipt(null)}
      />
    </>
  );
}
