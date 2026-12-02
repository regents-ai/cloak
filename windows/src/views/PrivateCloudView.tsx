import { useCallback, useEffect, useState } from "react";
import {
  Check,
  CheckCircle2,
  Cloud,
  Copy,
  Download,
  FolderOpen,
  KeyRound,
  Lock,
  Plus,
  RefreshCw,
  ShieldCheck,
  Slash,
  Upload,
  Wallet,
} from "lucide-react";
import {
  VAULT_WALLET_KIND_META,
  formatRelativeTime,
  type AppStateSnapshot,
  type FirewallRulePatch,
  type NearAttestationResultDto,
  type ProviderCredentialsStatusDto,
  type VaultExportResultDto,
  type VaultImportResultDto,
  type VaultInspectResultDto,
  type VaultWalletDto,
  type VaultWalletKind,
  type VeniceConnectionCheckDto,
} from "../types/cloak";
import { cloakIpc, openVaultDialog, saveVaultDialog } from "../lib/ipc";
import { Disclosure, Modal, StatusPill, Switch } from "../components/Controls";

interface PrivateCloudViewProps {
  state: AppStateSnapshot;
  onUpdateRule: (patch: FirewallRulePatch) => Promise<void>;
  onOpenGeneral: () => void;
  onAnnounce: (msg: string) => void;
}

const NEAR_ATTEST_MODELS = [
  "Qwen/Qwen3.8-27B",
  "deepseek-ai/DeepSeek-V3.1",
  "z-ai/glm-5.3-flash",
];

export function PrivateCloudView({
  state,
  onUpdateRule,
  onOpenGeneral,
  onAnnounce,
}: PrivateCloudViewProps) {
  const [openAdvanced, setOpenAdvanced] = useState<Record<string, boolean>>({});
  const [creds, setCreds] = useState<ProviderCredentialsStatusDto | null>(null);
  const [wallets, setWallets] = useState<VaultWalletDto[]>([]);

  // NEAR API Key & TEE Verification
  const [nearKeyDraft, setNearKeyDraft] = useState("");
  const [savingNearKey, setSavingNearKey] = useState(false);
  const [nearModel, setNearModel] = useState(NEAR_ATTEST_MODELS[0]);
  const [verifyingNear, setVerifyingNear] = useState(false);
  const [nearProof, setNearProof] = useState<NearAttestationResultDto | null>(null);
  const [nearError, setNearError] = useState<string | null>(null);

  // Venice API Key & Live Check
  const [veniceKeyDraft, setVeniceKeyDraft] = useState("");
  const [savingVeniceKey, setSavingVeniceKey] = useState(false);
  const [testingVenice, setTestingVenice] = useState(false);
  const [veniceCheck, setVeniceCheck] = useState<VeniceConnectionCheckDto | null>(null);
  const [veniceError, setVeniceError] = useState<string | null>(null);

  // Wallet & .cloakvault Modals
  const [copiedWalletId, setCopiedWalletId] = useState<string | null>(null);
  const [showCreateWallet, setShowCreateWallet] = useState(false);
  const [newWalletKind, setNewWalletKind] = useState<VaultWalletKind>("venice");
  const [newWalletLabel, setNewWalletLabel] = useState("");
  const [walletBusy, setWalletBusy] = useState(false);
  const [walletError, setWalletError] = useState<string | null>(null);

  // Export .cloakvault modal
  const [showExportModal, setShowExportModal] = useState(false);
  const [exportPath, setExportPath] = useState("regents-cloak-backup.cloakvault");
  const [exportPass, setExportPass] = useState("");
  const [exportPassConfirm, setExportPassConfirm] = useState("");
  const [exportBusy, setExportBusy] = useState(false);
  const [exportError, setExportError] = useState<string | null>(null);
  const [exportResult, setExportResult] = useState<VaultExportResultDto | null>(null);

  // Import .cloakvault modal
  const [showImportModal, setShowImportModal] = useState(false);
  const [importPath, setImportPath] = useState("");
  const [importPass, setImportPass] = useState("");
  const [importBusy, setImportBusy] = useState(false);
  const [importError, setImportError] = useState<string | null>(null);
  const [inspectResult, setInspectResult] = useState<VaultInspectResultDto | null>(null);
  const [importResult, setImportResult] = useState<VaultImportResultDto | null>(null);

  const fw = state.firewallSnapshot;
  const profile = state.securityProfile;

  const refreshCloudState = useCallback(async () => {
    const [status, list] = await Promise.all([
      cloakIpc.getProviderCredentialsStatus(),
      cloakIpc.listVaultWallets(),
    ]);
    setCreds(status);
    setWallets(list);
  }, []);

  useEffect(() => {
    void refreshCloudState();
  }, [refreshCloudState]);

  const toggleAdv = (id: string) =>
    setOpenAdvanced((prev) => ({ ...prev, [id]: !prev[id] }));

  // NEAR actions
  const handleSaveNearKey = async (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = nearKeyDraft.trim();
    if (!trimmed) return;
    setSavingNearKey(true);
    setNearError(null);
    try {
      const updated = await cloakIpc.setNearApiKey(trimmed);
      setCreds(updated);
      setNearKeyDraft("");
      onAnnounce("Saved NEAR AI key encrypted at rest");
    } catch (err) {
      setNearError(String(err));
    } finally {
      setSavingNearKey(false);
    }
  };

  const handleClearNearKey = async () => {
    setSavingNearKey(true);
    setNearError(null);
    try {
      const updated = await cloakIpc.setNearApiKey(null);
      setCreds(updated);
      setNearProof(null);
      onAnnounce("Cleared NEAR AI key");
    } catch (err) {
      setNearError(String(err));
    } finally {
      setSavingNearKey(false);
    }
  };

  const handleVerifyNearTee = async () => {
    setVerifyingNear(true);
    setNearError(null);
    try {
      const proof = await cloakIpc.verifyNearTee(nearModel);
      setNearProof(proof);
      onAnnounce(proof.summary);
    } catch (err) {
      setNearError(String(err));
    } finally {
      setVerifyingNear(false);
    }
  };

  // Venice actions
  const handleSaveVeniceKey = async (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = veniceKeyDraft.trim();
    if (!trimmed) return;
    setSavingVeniceKey(true);
    setVeniceError(null);
    try {
      const updated = await cloakIpc.setVeniceApiKey(trimmed);
      setCreds(updated);
      setVeniceKeyDraft("");
      onAnnounce("Saved Venice API key encrypted at rest");
    } catch (err) {
      setVeniceError(String(err));
    } finally {
      setSavingVeniceKey(false);
    }
  };

  const handleClearVeniceKey = async () => {
    setSavingVeniceKey(true);
    setVeniceError(null);
    try {
      const updated = await cloakIpc.setVeniceApiKey(null);
      setCreds(updated);
      setVeniceCheck(null);
      onAnnounce("Cleared Venice API key");
    } catch (err) {
      setVeniceError(String(err));
    } finally {
      setSavingVeniceKey(false);
    }
  };

  const handleTestVenice = async () => {
    setTestingVenice(true);
    setVeniceError(null);
    try {
      const res = await cloakIpc.testVeniceConnection();
      setVeniceCheck(res);
      onAnnounce(res.summary);
    } catch (err) {
      setVeniceError(String(err));
    } finally {
      setTestingVenice(false);
    }
  };

  // Wallet actions
  const handleCopyAddress = async (wallet: VaultWalletDto) => {
    try {
      await navigator.clipboard.writeText(wallet.address);
      setCopiedWalletId(wallet.id);
      onAnnounce(`Copied ${wallet.label} address`);
      window.setTimeout(() => setCopiedWalletId(null), 1500);
    } catch {
      onAnnounce("Select address to copy manually");
    }
  };

  const handleCreateWallet = async (e: React.FormEvent) => {
    e.preventDefault();
    setWalletError(null);
    const trimmed = newWalletLabel.trim();
    if (!trimmed) {
      setWalletError("Enter a label for this wallet.");
      return;
    }
    setWalletBusy(true);
    try {
      const created = await cloakIpc.createLocalWallet(newWalletKind, trimmed);
      await refreshCloudState();
      setNewWalletLabel("");
      setShowCreateWallet(false);
      onAnnounce(`Created ${created.label} (${VAULT_WALLET_KIND_META[created.kind].label})`);
    } catch (err) {
      setWalletError(String(err));
    } finally {
      setWalletBusy(false);
    }
  };

  // Export .cloakvault actions
  const handleBrowseExportPath = async () => {
    const chosen = await saveVaultDialog();
    if (chosen) setExportPath(chosen);
  };

  const handleExportVault = async (e: React.FormEvent) => {
    e.preventDefault();
    setExportError(null);
    if (exportPass.length < 12) {
      setExportError("Passphrase must be at least 12 characters.");
      return;
    }
    if (exportPass !== exportPassConfirm) {
      setExportError("Passphrases do not match.");
      return;
    }
    if (!exportPath.trim()) {
      setExportError("Choose a destination path for the .cloakvault file.");
      return;
    }
    setExportBusy(true);
    try {
      const res = await cloakIpc.exportCloakvault(exportPass, exportPath.trim());
      setExportResult(res);
      setExportPass("");
      setExportPassConfirm("");
      onAnnounce(res.summary);
    } catch (err) {
      setExportError(String(err));
    } finally {
      setExportBusy(false);
    }
  };

  // Import .cloakvault actions
  const handleBrowseImportPath = async () => {
    const chosen = await openVaultDialog();
    if (chosen) {
      setImportPath(chosen);
      setInspectResult(null);
      setImportResult(null);
    }
  };

  const handleInspectVault = async (e: React.FormEvent) => {
    e.preventDefault();
    setImportError(null);
    setImportResult(null);
    if (!importPath.trim()) {
      setImportError("Select or enter a .cloakvault file path.");
      return;
    }
    if (!importPass) {
      setImportError("Enter the backup passphrase.");
      return;
    }
    setImportBusy(true);
    try {
      const inspected = await cloakIpc.inspectCloakvault(importPath.trim(), importPass);
      setInspectResult(inspected);
    } catch (err) {
      setInspectResult(null);
      setImportError(String(err));
    } finally {
      setImportBusy(false);
    }
  };

  const handleConfirmImport = async () => {
    setImportBusy(true);
    setImportError(null);
    try {
      const res = await cloakIpc.importCloakvault(importPath.trim(), importPass);
      setImportResult(res);
      setWallets(res.wallets);
      setImportPass("");
      onAnnounce(
        `Imported ${res.importedCount} wallet(s) (${res.skippedDuplicates} duplicate(s) skipped)`
      );
    } catch (err) {
      setImportError(String(err));
    } finally {
      setImportBusy(false);
    }
  };

  return (
    <div className="mx-auto max-w-[860px] space-y-5 pb-8">
      <header className="space-y-1">
        <h1 className="text-[22px] font-semibold tracking-tight">Private Cloud</h1>
        <p className="text-[13px]" style={{ color: "var(--text-secondary)" }}>
          Configure encrypted API credentials, verify NEAR hardware TEE proofs, test Direct Venice, and manage portable <code className="font-mono-cloak">.cloakvault</code> wallets.
        </p>
      </header>

      {profile === "localOnly" && (
        <section
          role="status"
          className="cloak-card p-4 flex flex-wrap items-center justify-between gap-3"
          style={{
            background: "var(--status-amber-bg)",
            border: "1px solid var(--status-amber-border)",
          }}
        >
          <div className="flex items-start gap-2.5 min-w-0">
            <Slash
              aria-hidden="true"
              className="mt-0.5 h-4 w-4 shrink-0"
              style={{ color: "var(--status-amber)" }}
            />
            <div>
              <p className="text-[13px] font-semibold">
                Private Cloud is disabled with the &lsquo;Local PC only&rsquo; security profile
              </p>
              <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                Zero cloud inference requests, attestations, or wallet RPC reads can leave this PC until you change Where AI can run in General.
              </p>
            </div>
          </div>
          <button
            type="button"
            onClick={onOpenGeneral}
            className="cloak-btn-primary shrink-0"
          >
            Open General…
          </button>
        </section>
      )}

      {/* ================================================================
          1. NEAR AI · Confidential TEE
         ================================================================ */}
      <ProviderCard
        title="NEAR AI · Confidential TEE"
        rail="Intel TDX + NVIDIA GPU enclave · E2EE v3 · Ed25519 signatures"
        summary="Per-field AEAD encryption (`X-Encryption-Version: 3`) verified against preflight Intel/GPU attestation keys before prompts leave this PC."
        status={
          <div className="flex flex-wrap items-center gap-1.5">
            {creds?.hasNearKey ? (
              <StatusPill tone="green" icon={<KeyRound aria-hidden="true" className="h-3 w-3" />}>
                Key saved
              </StatusPill>
            ) : (
              <StatusPill tone="neutral">No key saved</StatusPill>
            )}
            <StatusPill
              tone={creds?.nearSidecarAvailable ? "green" : "amber"}
              icon={<ShieldCheck aria-hidden="true" className="h-3 w-3" />}
            >
              {creds?.nearSidecarAvailable ? "cloak-near ready" : "Sidecar missing"}
            </StatusPill>
          </div>
        }
        advancedOpen={Boolean(openAdvanced.near)}
        onToggleAdvanced={() => toggleAdv("near")}
        advancedContent={
          <div className="space-y-3">
            {creds?.nearSidecarPath && (
              <p className="font-mono-cloak text-[11.5px] truncate" style={{ color: "var(--text-muted)" }}>
                Sidecar: {creds.nearSidecarPath}
              </p>
            )}
            <div className="flex items-center justify-between gap-3">
              <div>
                <p className="text-[12.5px] font-medium">Route NEAR AI through Tor</p>
                <p className="text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
                  Hides your IP from NEAR and Intel attestation endpoints ({creds?.torSocksAvailable ? `Tor ${creds.torSocksAddr ?? "127.0.0.1:9050"}` : "requires tor.exe"}).
                </p>
              </div>
              <Switch
                label="Route NEAR AI through Tor"
                disabled={profile !== "privateCloud"}
                checked={fw.nearTor}
                onChange={(nearTor) => void onUpdateRule({ nearTor })}
              />
            </div>
            <div className="flex items-center justify-between gap-3">
              <div>
                <p className="text-[12.5px] font-medium">Require Ed25519 response signature</p>
                <p className="text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
                  Fail closed if NEAR omits a signed response receipt (tampered signatures always fail closed).
                </p>
              </div>
              <Switch
                label="Require NEAR response signature"
                disabled={profile !== "privateCloud"}
                checked={fw.nearRequireSignature}
                onChange={(nearRequireSignature) =>
                  void onUpdateRule({ nearRequireSignature })
                }
              />
            </div>
          </div>
        }
      >
        {/* NEAR API Key Form */}
        <form onSubmit={(e) => void handleSaveNearKey(e)} className="space-y-2">
          <label htmlFor="near-api-key-input" className="text-[12.5px] font-medium block">
            NEAR AI API key (stored encrypted via DPAPI · never shown again)
          </label>
          <div className="flex flex-wrap gap-2">
            <input
              id="near-api-key-input"
              type="password"
              autoComplete="off"
              value={nearKeyDraft}
              onChange={(e) => setNearKeyDraft(e.target.value)}
              placeholder={
                creds?.hasNearKey
                  ? "Encrypted key saved — enter new key to replace"
                  : "Paste NEAR AI Cloud API key…"
              }
              className="cloak-input flex-1 min-w-[220px]"
            />
            <button
              type="submit"
              disabled={savingNearKey || !nearKeyDraft.trim()}
              className="cloak-btn-primary"
            >
              {savingNearKey ? "Saving…" : "Save key"}
            </button>
            {creds?.hasNearKey && (
              <button
                type="button"
                disabled={savingNearKey}
                onClick={() => void handleClearNearKey()}
                className="cloak-btn-secondary"
              >
                Clear key
              </button>
            )}
          </div>
        </form>

        {/* Verify TEE Attestation */}
        <div
          className="flex flex-wrap items-center justify-between gap-2 pt-2"
          style={{ borderTop: "1px solid var(--border-hairline)" }}
        >
          <div className="flex flex-wrap items-center gap-2">
            <label htmlFor="near-attest-model" className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
              Attestation model
            </label>
            <select
              id="near-attest-model"
              value={nearModel}
              onChange={(e) => setNearModel(e.target.value)}
              className="cloak-input py-1 text-[12px]"
            >
              {NEAR_ATTEST_MODELS.map((m) => (
                <option key={m} value={m}>
                  {m}
                </option>
              ))}
            </select>
          </div>
          <button
            type="button"
            disabled={verifyingNear || profile !== "privateCloud"}
            onClick={() => void handleVerifyNearTee()}
            className="cloak-btn-secondary inline-flex items-center gap-1.5"
          >
            <RefreshCw
              aria-hidden="true"
              className={`h-3.5 w-3.5 ${verifyingNear ? "animate-spin" : ""}`}
            />
            {verifyingNear ? "Verifying TEE…" : "Verify TEE Attestation"}
          </button>
        </div>

        {nearError && (
          <p role="alert" className="text-[12px]" style={{ color: "var(--status-red)" }}>
            {nearError}
          </p>
        )}

        {nearProof && (
          <div
            className="rounded-[8px] p-3.5 space-y-2.5 text-[12px]"
            style={{
              background: nearProof.ok ? "var(--status-green-bg)" : "var(--status-amber-bg)",
              border: `1px solid ${nearProof.ok ? "var(--status-green-border)" : "var(--status-amber-border)"}`,
            }}
          >
            <div className="flex flex-wrap items-center justify-between gap-2">
              <span className="font-semibold">{nearProof.summary}</span>
              {nearProof.hybridPqc && (
                <StatusPill
                  tone="green"
                  icon={<ShieldCheck aria-hidden="true" className="h-3 w-3" />}
                >
                  {nearProof.tlsKeyExchange ?? "X25519MLKEM768"} · Hybrid PQC
                </StatusPill>
              )}
            </div>
            <dl className="grid gap-2 sm:grid-cols-4 tabular-nums">
              <ProofStat label="Intel TDX servers" value={String(nearProof.modelServers)} />
              <ProofStat label="Attested GPUs" value={String(nearProof.gpus)} />
              <ProofStat
                label="Model key"
                value={nearProof.modelKeyFingerprint ?? "Unavailable"}
                mono
              />
              <ProofStat
                label="TLS session"
                value={
                  [nearProof.tlsProtocol, nearProof.tlsKeyExchange]
                    .filter(Boolean)
                    .join(" · ") || "Verified"
                }
                mono
              />
            </dl>
          </div>
        )}
      </ProviderCard>

      {/* ================================================================
          2. Direct Venice
         ================================================================ */}
      <ProviderCard
        title="Direct Venice"
        rail="Base USDC (x402 gasless EIP-3009) or API key · Zero-retention"
        summary="Private zero-retention inference backed by `cloak-door::cloud` and deterministic SpendGuard daily/monthly caps."
        status={
          <div className="flex flex-wrap items-center gap-1.5">
            {creds?.hasVeniceKey ? (
              <StatusPill tone="green" icon={<KeyRound aria-hidden="true" className="h-3 w-3" />}>
                Key saved
              </StatusPill>
            ) : (
              <StatusPill tone="neutral">No key saved</StatusPill>
            )}
            {profile === "privateCloud" ? (
              <StatusPill tone="green" icon={<Cloud aria-hidden="true" className="h-3 w-3" />}>
                {fw.tokenTor ? "Tor ON" : "Direct HTTPS"}
              </StatusPill>
            ) : (
              <StatusPill tone="neutral" icon={<Slash aria-hidden="true" className="h-3 w-3" />}>
                Blocked by profile
              </StatusPill>
            )}
          </div>
        }
        advancedOpen={Boolean(openAdvanced.venice)}
        onToggleAdvanced={() => toggleAdv("venice")}
        advancedContent={
          <div className="flex items-center justify-between gap-3">
            <div>
              <p className="text-[12.5px] font-medium">Route Venice &amp; Boundless through Tor</p>
              <p className="text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
                Routes token-funded cloud requests over bundled `tor.exe` (`socks5h://`) to decouple your IP address.
              </p>
            </div>
            <Switch
              label="Route Venice and Boundless through Tor"
              disabled={profile !== "privateCloud"}
              checked={fw.tokenTor}
              onChange={(tokenTor) => void onUpdateRule({ tokenTor })}
            />
          </div>
        }
      >
        <form onSubmit={(e) => void handleSaveVeniceKey(e)} className="space-y-2">
          <label htmlFor="venice-api-key-input" className="text-[12.5px] font-medium block">
            Venice API key (stored encrypted via DPAPI · never shown again)
          </label>
          <div className="flex flex-wrap gap-2">
            <input
              id="venice-api-key-input"
              type="password"
              autoComplete="off"
              value={veniceKeyDraft}
              onChange={(e) => setVeniceKeyDraft(e.target.value)}
              placeholder={
                creds?.hasVeniceKey
                  ? "Encrypted key saved — enter new key to replace"
                  : "Paste Venice API key…"
              }
              className="cloak-input flex-1 min-w-[220px]"
            />
            <button
              type="submit"
              disabled={savingVeniceKey || !veniceKeyDraft.trim()}
              className="cloak-btn-primary"
            >
              {savingVeniceKey ? "Saving…" : "Save key"}
            </button>
            {creds?.hasVeniceKey && (
              <button
                type="button"
                disabled={savingVeniceKey}
                onClick={() => void handleClearVeniceKey()}
                className="cloak-btn-secondary"
              >
                Clear key
              </button>
            )}
            <button
              type="button"
              disabled={testingVenice || profile !== "privateCloud"}
              onClick={() => void handleTestVenice()}
              className="cloak-btn-secondary inline-flex items-center gap-1.5"
            >
              <RefreshCw
                aria-hidden="true"
                className={`h-3.5 w-3.5 ${testingVenice ? "animate-spin" : ""}`}
              />
              {testingVenice ? "Testing…" : "Test Venice Key"}
            </button>
          </div>
        </form>

        {veniceError && (
          <p role="alert" className="text-[12px]" style={{ color: "var(--status-red)" }}>
            {veniceError}
          </p>
        )}

        {veniceCheck && (
          <div
            className="rounded-[8px] p-3 space-y-2 text-[12px]"
            style={{
              background: veniceCheck.ok ? "var(--status-green-bg)" : "var(--status-amber-bg)",
              border: `1px solid ${veniceCheck.ok ? "var(--status-green-border)" : "var(--status-amber-border)"}`,
            }}
          >
            <div className="flex flex-wrap items-center justify-between gap-2">
              <span className="font-semibold">{veniceCheck.summary}</span>
              <div className="flex items-center gap-2 tabular-nums">
                <StatusPill tone={veniceCheck.viaTor ? "green" : "neutral"}>
                  {veniceCheck.viaTor ? "Tor" : "Direct HTTPS"}
                </StatusPill>
                {veniceCheck.ok && (
                  <span style={{ color: "var(--text-secondary)" }}>
                    {veniceCheck.modelCount} models · {veniceCheck.latencyMs}ms
                  </span>
                )}
              </div>
            </div>
            {veniceCheck.sampleModels.length > 0 && (
              <div className="flex flex-wrap gap-1.5">
                {veniceCheck.sampleModels.map((m) => (
                  <code
                    key={m}
                    className="font-mono-cloak rounded px-2 py-0.5 text-[11px]"
                    style={{
                      background: "var(--bg-card)",
                      border: "1px solid var(--border-hairline)",
                    }}
                  >
                    {m}
                  </code>
                ))}
              </div>
            )}
          </div>
        )}
      </ProviderCard>

      {/* ================================================================
          3. Encrypted .cloakvault Wallets & Portable Backup
         ================================================================ */}
      <section aria-labelledby="vault-heading" className="cloak-card p-5 space-y-4">
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div>
            <p
              className="text-[11px] font-semibold uppercase tracking-[0.06em]"
              style={{ color: "var(--text-muted)" }}
            >
              Windows ↔ macOS Portable Format · PBKDF2-HMAC-SHA512 (600k) + ChaCha20-Poly1305
            </p>
            <h2 id="vault-heading" className="mt-0.5 text-[15px] font-semibold tracking-tight">
              Encrypted <code className="font-mono-cloak">.cloakvault</code> Wallets &amp; Backup
            </h2>
          </div>

          <div className="flex flex-wrap items-center gap-1.5">
            <button
              type="button"
              onClick={() => {
                setWalletError(null);
                setShowCreateWallet(true);
              }}
              className="cloak-btn-primary inline-flex items-center gap-1.5"
            >
              <Plus aria-hidden="true" className="h-3.5 w-3.5" />
              Create Wallet…
            </button>
            <button
              type="button"
              disabled={wallets.length === 0}
              onClick={() => {
                setExportError(null);
                setExportResult(null);
                setShowExportModal(true);
              }}
              className="cloak-btn-secondary inline-flex items-center gap-1.5"
            >
              <Download aria-hidden="true" className="h-3.5 w-3.5" />
              Export .cloakvault…
            </button>
            <button
              type="button"
              onClick={() => {
                setImportError(null);
                setInspectResult(null);
                setImportResult(null);
                setShowImportModal(true);
              }}
              className="cloak-btn-secondary inline-flex items-center gap-1.5"
            >
              <Upload aria-hidden="true" className="h-3.5 w-3.5" />
              Import .cloakvault…
            </button>
          </div>
        </div>

        <p className="text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
          Self-custodial secp256k1 wallets stay encrypted on this PC under Windows DPAPI. Private keys are structurally omitted from logs, config files, and UI reads.
        </p>

        {wallets.length === 0 ? (
          <div
            className="rounded-[8px] p-4 text-[12.5px]"
            style={{
              background: "var(--bg-card-subtle)",
              border: "1px solid var(--border-hairline)",
              color: "var(--text-secondary)",
            }}
          >
            No local wallets created yet. Create a wallet or import an existing <code className="font-mono-cloak">.cloakvault</code> exported from macOS or Windows.
          </div>
        ) : (
          <div
            className="divide-y rounded-[8px]"
            style={{
              border: "1px solid var(--border-hairline)",
              background: "var(--bg-card-subtle)",
            }}
          >
            {wallets.map((w, idx) => {
              const meta = VAULT_WALLET_KIND_META[w.kind];
              const copied = copiedWalletId === w.id;
              return (
                <div
                  key={w.id}
                  className="flex flex-wrap items-center justify-between gap-3 px-3.5 py-2.5"
                  style={
                    idx > 0
                      ? { borderTop: "1px solid var(--border-hairline)" }
                      : undefined
                  }
                >
                  <div className="min-w-0 flex-1 space-y-0.5">
                    <div className="flex flex-wrap items-center gap-2">
                      <Wallet
                        aria-hidden="true"
                        className="h-3.5 w-3.5 shrink-0"
                        style={{ color: "var(--text-muted)" }}
                      />
                      <span className="text-[13px] font-semibold">{w.label}</span>
                      <StatusPill tone="neutral">{meta.label}</StatusPill>
                      <span className="text-[11.5px]" style={{ color: "var(--text-muted)" }}>
                        {meta.rail}
                      </span>
                    </div>
                    <p className="font-mono-cloak text-[12px] truncate" style={{ color: "var(--text-secondary)" }}>
                      {w.address}
                    </p>
                  </div>

                  <div className="flex shrink-0 items-center gap-2">
                    <span className="text-[11px]" style={{ color: "var(--text-muted)" }}>
                      {formatRelativeTime(w.createdAt)}
                    </span>
                    <button
                      type="button"
                      onClick={() => void handleCopyAddress(w)}
                      aria-label={`Copy address for ${w.label}`}
                      className="cloak-btn-secondary inline-flex items-center gap-1"
                    >
                      {copied ? (
                        <>
                          <Check aria-hidden="true" className="h-3.5 w-3.5" style={{ color: "var(--status-green)" }} />
                          Copied
                        </>
                      ) : (
                        <>
                          <Copy aria-hidden="true" className="h-3.5 w-3.5" />
                          Copy address
                        </>
                      )}
                    </button>
                  </div>
                </div>
              );
            })}
          </div>
        )}
      </section>

      {/* ================================================================
          4. Boundless Tempo & zkAPI (Phase 3)
         ================================================================ */}
      <ProviderCard
        title="Boundless · Tempo Rail"
        rail="Tempo USDC.e · MPP pay-per-prompt · Bridge to other chains (Relay.link)"
        summary="Locally ABI-encoded TIP-20 payments paying gas in USDC.e with zero arbitrary calldata signing via `cloak-sender`."
        status={
          creds?.senderSidecarAvailable ? (
            <StatusPill tone="green" icon={<CheckCircle2 aria-hidden="true" className="h-3 w-3" />}>
              cloak-sender ready
            </StatusPill>
          ) : (
            <StatusPill tone="neutral">Sidecar optional</StatusPill>
          )
        }
        advancedOpen={Boolean(openAdvanced.boundless)}
        onToggleAdvanced={() => toggleAdv("boundless")}
        advancedContent={
          <div className="flex items-center justify-between gap-3">
            <div>
              <p className="text-[12.5px] font-medium">
                Opt-in Boundless attribution (<code className="font-mono-cloak">User-Agent: Cloak</code>)
              </p>
              <p className="text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
                Strictly off by default and hard-blocked under Local PC only and zkAPI only.
              </p>
            </div>
            <Switch
              label="Send User-Agent Cloak to Boundless"
              disabled={profile !== "privateCloud"}
              checked={fw.boundlessAttribution}
              onChange={(boundlessAttribution) =>
                void onUpdateRule({ boundlessAttribution })
              }
            />
          </div>
        }
      />

      <ProviderCard
        title="zkAPI · Anonymous Inference"
        rail="Ethereum ETH deposit · Fresh 1-time ZK keys over Tor · Cover traffic locked ON"
        summary="Runs inside a sealed NIC-less Linux guest VM booted over Windows HCS / Hyper-V (`AF_HYPERV`) with LUKS2 payment disk isolation (Phase 3)."
        status={
          <StatusPill tone="amber" icon={<Lock aria-hidden="true" className="h-3 w-3" />}>
            Phase 3 · Hyper-V MicroVM
          </StatusPill>
        }
        advancedOpen={Boolean(openAdvanced.zkapi)}
        onToggleAdvanced={() => toggleAdv("zkapi")}
        advancedContent={
          <div className="flex items-center justify-between gap-3">
            <div>
              <p className="text-[12.5px] font-medium">Cover traffic over Tor</p>
              <p className="text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
                Locked ON whenever Where AI can run is set to zkAPI only.
              </p>
            </div>
            <Switch
              label="Cover traffic over Tor"
              disabled={profile !== "privateCloud"}
              checked={fw.cover}
              onChange={(cover) => void onUpdateRule({ cover })}
            />
          </div>
        }
      />

      {/* ================================================================
          Modals: Create Wallet, Export .cloakvault, Import .cloakvault
         ================================================================ */}
      <Modal
        open={showCreateWallet}
        title="Create self-custodial wallet"
        subtitle="Generates a fresh secp256k1 EVM keypair encrypted immediately via Windows DPAPI."
        onClose={() => setShowCreateWallet(false)}
      >
        <form onSubmit={(e) => void handleCreateWallet(e)} className="space-y-4">
          <div className="space-y-1.5">
            <label htmlFor="wallet-kind-select" className="text-[13px] font-medium block">
              Payment rail
            </label>
            <select
              id="wallet-kind-select"
              value={newWalletKind}
              onChange={(e) => setNewWalletKind(e.target.value as VaultWalletKind)}
              className="cloak-input w-full"
            >
              {(["venice", "tempo", "arc", "zkapi"] as VaultWalletKind[]).map((kind) => (
                <option key={kind} value={kind}>
                  {VAULT_WALLET_KIND_META[kind].label} — {VAULT_WALLET_KIND_META[kind].rail}
                </option>
              ))}
            </select>
          </div>
          <div className="space-y-1.5">
            <label htmlFor="wallet-label-input" className="text-[13px] font-medium block">
              Wallet label
            </label>
            <input
              id="wallet-label-input"
              type="text"
              autoFocus
              value={newWalletLabel}
              onChange={(e) => setNewWalletLabel(e.target.value)}
              placeholder="e.g. Workstation Base Wallet"
              className="cloak-input w-full"
            />
          </div>
          {walletError && (
            <p role="alert" className="text-[12px]" style={{ color: "var(--status-red)" }}>
              {walletError}
            </p>
          )}
          <div className="flex justify-end gap-2">
            <button
              type="button"
              onClick={() => setShowCreateWallet(false)}
              className="cloak-btn-secondary"
            >
              Cancel
            </button>
            <button type="submit" disabled={walletBusy} className="cloak-btn-primary">
              {walletBusy ? "Creating…" : "Create Wallet"}
            </button>
          </div>
        </form>
      </Modal>

      <Modal
        open={showExportModal}
        title="Export encrypted .cloakvault backup"
        subtitle="Interoperable byte-for-byte with Regents Cloak on macOS (PBKDF2-HMAC-SHA512 600k + ChaCha20-Poly1305)."
        onClose={() => setShowExportModal(false)}
      >
        {exportResult ? (
          <div className="space-y-4">
            <div
              className="rounded-[8px] p-3.5 space-y-1.5 text-[12.5px]"
              style={{
                background: "var(--status-green-bg)",
                border: "1px solid var(--status-green-border)",
              }}
            >
              <p className="font-semibold">{exportResult.summary}</p>
              <p className="font-mono-cloak text-[11.5px] break-all">
                Path: {exportResult.path}
              </p>
              <p className="font-mono-cloak text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
                SHA-256 prefix: {exportResult.sha256Prefix} · {exportResult.entryCount} wallet(s)
              </p>
            </div>
            <div className="flex justify-end">
              <button
                type="button"
                onClick={() => setShowExportModal(false)}
                className="cloak-btn-primary"
              >
                Done
              </button>
            </div>
          </div>
        ) : (
          <form onSubmit={(e) => void handleExportVault(e)} className="space-y-4">
            <div className="space-y-1.5">
              <label htmlFor="export-vault-path" className="text-[13px] font-medium block">
                Destination file
              </label>
              <div className="flex gap-2">
                <input
                  id="export-vault-path"
                  type="text"
                  value={exportPath}
                  onChange={(e) => setExportPath(e.target.value)}
                  className="cloak-input font-mono-cloak flex-1"
                />
                <button
                  type="button"
                  onClick={() => void handleBrowseExportPath()}
                  className="cloak-btn-secondary inline-flex items-center gap-1"
                >
                  <FolderOpen aria-hidden="true" className="h-3.5 w-3.5" />
                  Browse…
                </button>
              </div>
            </div>

            <div className="space-y-1.5">
              <label htmlFor="export-vault-pass" className="text-[13px] font-medium block">
                Backup passphrase (minimum 12 characters)
              </label>
              <input
                id="export-vault-pass"
                type="password"
                autoComplete="new-password"
                value={exportPass}
                onChange={(e) => setExportPass(e.target.value)}
                className="cloak-input w-full"
              />
            </div>

            <div className="space-y-1.5">
              <label htmlFor="export-vault-pass-confirm" className="text-[13px] font-medium block">
                Confirm passphrase
              </label>
              <input
                id="export-vault-pass-confirm"
                type="password"
                autoComplete="new-password"
                value={exportPassConfirm}
                onChange={(e) => setExportPassConfirm(e.target.value)}
                className="cloak-input w-full"
              />
            </div>

            {exportError && (
              <p role="alert" className="text-[12px]" style={{ color: "var(--status-red)" }}>
                {exportError}
              </p>
            )}

            <div className="flex justify-end gap-2">
              <button
                type="button"
                onClick={() => setShowExportModal(false)}
                className="cloak-btn-secondary"
              >
                Cancel
              </button>
              <button type="submit" disabled={exportBusy} className="cloak-btn-primary">
                {exportBusy ? "Encrypting…" : "Export .cloakvault"}
              </button>
            </div>
          </form>
        )}
      </Modal>

      <Modal
        open={showImportModal}
        title="Import encrypted .cloakvault backup"
        subtitle="Inspects the encrypted archive locally before importing wallets into Windows DPAPI storage."
        onClose={() => setShowImportModal(false)}
      >
        {importResult ? (
          <div className="space-y-4">
            <div
              className="rounded-[8px] p-3.5 space-y-1 text-[12.5px]"
              style={{
                background: "var(--status-green-bg)",
                border: "1px solid var(--status-green-border)",
              }}
            >
              <p className="font-semibold">
                Imported {importResult.importedCount} wallet(s) into Cloak.
              </p>
              {importResult.skippedDuplicates > 0 && (
                <p style={{ color: "var(--text-secondary)" }}>
                  Skipped {importResult.skippedDuplicates} duplicate wallet(s) already present on this PC.
                </p>
              )}
            </div>
            <div className="flex justify-end">
              <button
                type="button"
                onClick={() => setShowImportModal(false)}
                className="cloak-btn-primary"
              >
                Done
              </button>
            </div>
          </div>
        ) : (
          <div className="space-y-4">
            <form onSubmit={(e) => void handleInspectVault(e)} className="space-y-3.5">
              <div className="space-y-1.5">
                <label htmlFor="import-vault-path" className="text-[13px] font-medium block">
                  Backup file (.cloakvault)
                </label>
                <div className="flex gap-2">
                  <input
                    id="import-vault-path"
                    type="text"
                    value={importPath}
                    onChange={(e) => {
                      setImportPath(e.target.value);
                      setInspectResult(null);
                    }}
                    placeholder="C:\Users\you\Downloads\regents-cloak-backup.cloakvault"
                    className="cloak-input font-mono-cloak flex-1"
                  />
                  <button
                    type="button"
                    onClick={() => void handleBrowseImportPath()}
                    className="cloak-btn-secondary inline-flex items-center gap-1"
                  >
                    <FolderOpen aria-hidden="true" className="h-3.5 w-3.5" />
                    Browse…
                  </button>
                </div>
              </div>

              <div className="space-y-1.5">
                <label htmlFor="import-vault-pass" className="text-[13px] font-medium block">
                  Backup passphrase
                </label>
                <input
                  id="import-vault-pass"
                  type="password"
                  autoComplete="current-password"
                  value={importPass}
                  onChange={(e) => {
                    setImportPass(e.target.value);
                    setInspectResult(null);
                  }}
                  className="cloak-input w-full"
                />
              </div>

              {importError && (
                <p role="alert" className="text-[12px]" style={{ color: "var(--status-red)" }}>
                  {importError}
                </p>
              )}

              {!inspectResult && (
                <div className="flex justify-end gap-2">
                  <button
                    type="button"
                    onClick={() => setShowImportModal(false)}
                    className="cloak-btn-secondary"
                  >
                    Cancel
                  </button>
                  <button type="submit" disabled={importBusy} className="cloak-btn-primary">
                    {importBusy ? "Decrypting…" : "Inspect Backup"}
                  </button>
                </div>
              )}
            </form>

            {inspectResult && (
              <div
                className="rounded-[8px] p-3.5 space-y-3"
                style={{
                  background: "var(--bg-card-subtle)",
                  border: "1px solid var(--border-strong)",
                }}
              >
                <div className="flex items-center justify-between text-[12px]">
                  <span className="font-semibold">
                    Verified .cloakvault v{inspectResult.version} · {inspectResult.entries.length} wallet(s)
                  </span>
                  <span style={{ color: "var(--text-muted)" }}>
                    Exported {formatRelativeTime(inspectResult.exportedAt)}
                  </span>
                </div>
                <ul className="space-y-1.5">
                  {inspectResult.entries.map((entry) => (
                    <li
                      key={`${entry.kind}-${entry.address}`}
                      className="rounded-[6px] px-2.5 py-2 text-[12px]"
                      style={{
                        background: "var(--bg-card)",
                        border: "1px solid var(--border-hairline)",
                      }}
                    >
                      <div className="flex items-center justify-between gap-2">
                        <span className="font-semibold">{entry.label}</span>
                        <StatusPill tone="neutral">
                          {VAULT_WALLET_KIND_META[entry.kind].label}
                        </StatusPill>
                      </div>
                      <p className="font-mono-cloak text-[11px] truncate" style={{ color: "var(--text-secondary)" }}>
                        {entry.address}
                      </p>
                    </li>
                  ))}
                </ul>
                <div className="flex justify-end gap-2 pt-1">
                  <button
                    type="button"
                    onClick={() => setShowImportModal(false)}
                    className="cloak-btn-secondary"
                  >
                    Cancel
                  </button>
                  <button
                    type="button"
                    disabled={importBusy}
                    onClick={() => void handleConfirmImport()}
                    className="cloak-btn-primary"
                  >
                    {importBusy ? "Importing…" : "Import into Cloak"}
                  </button>
                </div>
              </div>
            )}
          </div>
        )}
      </Modal>
    </div>
  );
}

function ProofStat({
  label,
  value,
  mono = false,
}: {
  label: string;
  value: string;
  mono?: boolean;
}) {
  return (
    <div
      className="rounded-[6px] px-2.5 py-1.5"
      style={{
        background: "var(--bg-card)",
        border: "1px solid var(--border-hairline)",
      }}
    >
      <dt className="text-[10.5px]" style={{ color: "var(--text-muted)" }}>
        {label}
      </dt>
      <dd className={`mt-0.5 text-[12px] font-semibold truncate ${mono ? "font-mono-cloak" : ""}`}>
        {value}
      </dd>
    </div>
  );
}

function ProviderCard({
  title,
  rail,
  summary,
  status,
  advancedOpen,
  onToggleAdvanced,
  advancedContent,
  children,
}: {
  title: string;
  rail: string;
  summary: string;
  status: React.ReactNode;
  advancedOpen: boolean;
  onToggleAdvanced: () => void;
  advancedContent: React.ReactNode;
  children?: React.ReactNode;
}) {
  return (
    <section className="cloak-card p-5 space-y-3.5">
      <div className="flex flex-wrap items-start justify-between gap-2">
        <div>
          <h2 className="text-[15px] font-semibold tracking-tight">{title}</h2>
          <p className="text-[12px]" style={{ color: "var(--text-muted)" }}>
            {rail}
          </p>
        </div>
        {status}
      </div>
      <p className="text-[12.5px] leading-relaxed" style={{ color: "var(--text-secondary)" }}>
        {summary}
      </p>
      {children}
      <Disclosure
        title="Advanced transport & verification"
        open={advancedOpen}
        onToggle={onToggleAdvanced}
      >
        {advancedContent}
      </Disclosure>
    </section>
  );
}
