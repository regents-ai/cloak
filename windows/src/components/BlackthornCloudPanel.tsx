import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { CheckCircle2, RefreshCw, ShieldCheck, Terminal, XCircle } from "lucide-react";
import {
  formatMicroUsd,
  formatRelativeTime,
  type AppStateSnapshot,
  type BlackthornAttestationBundleDto,
  type BlackthornBridgeProbeDto,
  type BlackthornBridgeStatusDto,
  type BlackthornStatusSnapshotDto,
  type EvaluatedProviderModeDto,
  type ProviderCredentialsStatusDto,
} from "../types/cloak";
import { errText, formatInt, shortMiddle } from "../lib/format";
import { cloakIpc } from "../lib/ipc";
import { CopySnippet, Disclosure } from "./Controls";
import { OutsideLink } from "./Feedback";
import { ProviderPrivacyModes } from "./PrivacyFactMatrix";
import { CloudProviderLogo } from "./ProviderLogos";
import {
  CopyButton,
  KvList,
  ProviderApiKeyForm,
  StatusNote,
  SubtlePanel,
  ToggleRow,
} from "./primitives";

interface BlackthornCloudPanelProps {
  state: AppStateSnapshot;
  creds: ProviderCredentialsStatusDto | null;
  torRunning: boolean;
  isVisible: boolean;
  modes: EvaluatedProviderModeDto[];
  onCredentialsUpdated: (next: ProviderCredentialsStatusDto) => void;
  onStateUpdated: (next: AppStateSnapshot) => void;
  onAnnounce: (msg: string) => void;
}

const PORTAL_URL = "https://www.arcium.com/blackthorn/portal";
const DOCS_URL = "https://docs.arcium.com/blackthorn";
const CVM_DOCS_URL = "https://docs.arcium.com/blackthorn/cvm-mode";
const TRANSPARENCY_URL = "https://github.com/arcium-hq/blackthorn-transparency";
const CLI_DOWNLOAD_BASE = "https://bin.arcium.com/download/blackthorn";
const CLI_RELEASE_URL = `${CLI_DOWNLOAD_BASE}/latest`;
const DEFAULT_CVM_MODEL = "deepseek-ai/DeepSeek-V4.1-Flash-1214";
const DEFAULT_SEALED_MODEL = "qwen4-35b-a3b-bllm";

const MAX_DAILY_CAP_MICRO_USD = 1_000_000_000_000; // $1,000,000.00 local cap ceiling

function parseStrictPort(raw: string): number | null {
  const trimmed = raw.trim();
  if (!/^\d+$/.test(trimmed)) return null;
  const n = Number(trimmed);
  return Number.isSafeInteger(n) && n >= 1024 && n <= 65535 ? n : null;
}

function parseStrictUsdToMicro(raw: string): number | null {
  const trimmed = raw.trim();
  if (!/^\d+(?:\.\d{1,6})?$/.test(trimmed)) return null;
  const [wholeStr, fracStr = ""] = trimmed.split(".");
  const micro = BigInt(wholeStr) * 1_000_000n + BigInt(fracStr.padEnd(6, "0"));
  if (micro < 0n || micro > BigInt(MAX_DAILY_CAP_MICRO_USD)) return null;
  return Number(micro);
}

export function BlackthornCloudPanel({
  state,
  creds,
  torRunning,
  isVisible,
  modes,
  onCredentialsUpdated,
  onStateUpdated,
  onAnnounce,
}: BlackthornCloudPanelProps) {
  const [snap, setSnap] = useState<BlackthornStatusSnapshotDto | null>(null);
  const [probe, setProbe] = useState<BlackthornBridgeProbeDto | null>(null);
  const [portDraft, setPortDraft] = useState("8000");
  const [dailyCapDraft, setDailyCapDraft] = useState("10.00");
  const [receiptQuery, setReceiptQuery] = useState("");
  const [confirmClear, setConfirmClear] = useState(false);
  const [advancedOpen, setAdvancedOpen] = useState(false);
  const [checksOpen, setChecksOpen] = useState(false);
  const [busyOp, setBusyOp] = useState<string | null>(null);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [installNotice, setInstallNotice] = useState<string | null>(null);
  const [installError, setInstallError] = useState<string | null>(null);
  const [setupError, setSetupError] = useState<string | null>(null);

  const statusGenRef = useRef(0);
  const verifyGenRef = useRef(0);
  const probeGenRef = useRef(0);
  const saveGenRef = useRef(0);
  const installGenRef = useRef(0);
  const bridgeGenRef = useRef(0);
  const draftsDirtyRef = useRef(false);

  const profile = state.securityProfile;
  const offline = Boolean(state.offlineSessionEnforced);
  const networkAllowed = profile === "privateCloud" && !offline;
  const hasKey = Boolean(creds?.configuredProviders?.includes("blackthorn")) || Boolean(snap?.hasApiKey);
  const cfg = snap?.state.config;
  const att: BlackthornAttestationBundleDto | null = snap?.state.lastAttestation ?? null;
  const cvmAtt = snap?.state.lastCvmAttestation ?? null;
  const connectionMode = cfg?.connectionMode === "localBridge" ? "localBridge" : "directCvm";
  const isDirectCvm = connectionMode === "directCvm";
  const doorPort = snap?.doorPort ?? state.doorPort ?? 8742;
  const bridgePort = cfg?.bridgePort ?? 8000;
  const bridge = snap?.bridge;
  const isWin = state.platform === "windows";
  const defaultModel = isDirectCvm ? DEFAULT_CVM_MODEL : DEFAULT_SEALED_MODEL;
  const selectedModel = cfg?.selectedModelId ?? state.chatModels.blackthorn ?? defaultModel;
  const viaTorAtt = Boolean(cfg?.viaTorAttestation);
  const torBlocked = viaTorAtt && !torRunning;

  const invalidatePending = useCallback((clearTransient: boolean) => {
    statusGenRef.current += 1;
    verifyGenRef.current += 1;
    probeGenRef.current += 1;
    saveGenRef.current += 1;
    installGenRef.current += 1;
    bridgeGenRef.current += 1;
    setBusyOp(null);
    if (clearTransient) {
      setProbe(null);
      setErrorMsg(null);
      setSetupError(null);
      setInstallNotice(null);
      setInstallError(null);
      setConfirmClear(false);
    }
  }, []);

  const loadStatus = useCallback(async (forceDraftSync = false) => {
    const gen = ++statusGenRef.current;
    try {
      const next = (await cloakIpc.blackthornAction("status", {})) as BlackthornStatusSnapshotDto;
      if (gen !== statusGenRef.current) return;
      setSnap(next);
      if (forceDraftSync || !draftsDirtyRef.current) {
        setPortDraft(String(next.state.config.bridgePort));
        setDailyCapDraft((next.state.config.dailySpendCapMicroUsd / 1_000_000).toFixed(2));
        draftsDirtyRef.current = false;
      }
    } catch (err) {
      if (gen === statusGenRef.current) setErrorMsg(errText(err));
    }
  }, []);

  useEffect(() => {
    if (!isVisible) {
      invalidatePending(true);
      return;
    }
    if (!networkAllowed) {
      invalidatePending(true);
    }
    void loadStatus();
  }, [isVisible, loadStatus, invalidatePending, profile, offline, hasKey, torRunning, networkAllowed]);

  useEffect(() => {
    return () => {
      statusGenRef.current += 1;
      verifyGenRef.current += 1;
      probeGenRef.current += 1;
      saveGenRef.current += 1;
      installGenRef.current += 1;
      bridgeGenRef.current += 1;
    };
  }, []);

  const handleSaveKey = async (nextKey: string | null) => {
    const gen = ++saveGenRef.current;
    setBusyOp("key");
    setErrorMsg(null);
    try {
      const updated = await cloakIpc.setProviderApiKey("blackthorn", nextKey);
      if (gen !== saveGenRef.current) return;
      setProbe(null);
      setSetupError(null);
      onCredentialsUpdated(updated);
      onAnnounce(nextKey ? "Saved Arcium Blackthorn API key" : "Cleared Arcium Blackthorn API key");
      await loadStatus();
    } catch (err) {
      if (gen === saveGenRef.current) setErrorMsg(errText(err));
    } finally {
      if (gen === saveGenRef.current) setBusyOp(null);
    }
  };

  const handleProbeDirectCvm = async () => {
    const gen = ++probeGenRef.current;
    setBusyOp("cvm");
    setErrorMsg(null);
    try {
      const res = (await cloakIpc.blackthornAction("probe_cvm_direct", {
        viaTor: viaTorAtt,
      })) as { cvmAttestation: { summary: string } };
      if (gen !== probeGenRef.current) return;
      onAnnounce(res.cvmAttestation.summary);
      await loadStatus();
    } catch (err) {
      if (gen === probeGenRef.current) setErrorMsg(errText(err));
    } finally {
      if (gen === probeGenRef.current) setBusyOp(null);
    }
  };

  const handleVerifyLive = async () => {
    const gen = ++verifyGenRef.current;
    setBusyOp("verify");
    setErrorMsg(null);
    try {
      const res = (await cloakIpc.blackthornAction("verify_live", {
        viaTor: viaTorAtt,
        includeCliVerify: Boolean(snap?.cli.installed) && !viaTorAtt,
      })) as { attestation: BlackthornAttestationBundleDto };
      if (gen !== verifyGenRef.current) return;
      onAnnounce(res.attestation.summary);
      await loadStatus();
    } catch (err) {
      if (gen === verifyGenRef.current) setErrorMsg(errText(err));
    } finally {
      if (gen === verifyGenRef.current) setBusyOp(null);
    }
  };

  const handleInstallCli = async () => {
    const gen = ++installGenRef.current;
    setBusyOp("install");
    setInstallNotice(null);
    setInstallError(null);
    try {
      const res = (await cloakIpc.blackthornAction("install_cli", { viaTor: viaTorAtt })) as {
        cli: BlackthornStatusSnapshotDto["cli"];
      };
      if (gen !== installGenRef.current) return;
      const installed = res.cli.version ? `Installed ${res.cli.version}` : "Installed the Blackthorn CLI";
      const message = bridge?.managed ? `${installed}. Restart the bridge to use this version.` : installed;
      setInstallNotice(message);
      onAnnounce(message);
      await loadStatus();
    } catch (err) {
      if (gen === installGenRef.current) setInstallError(errText(err));
    } finally {
      if (gen === installGenRef.current) setBusyOp(null);
    }
  };

  const handleStartBridge = async () => {
    const gen = ++bridgeGenRef.current;
    setBusyOp("start");
    setProbe(null);
    setSetupError(null);
    try {
      const res = (await cloakIpc.blackthornAction("start_bridge", { bridgePort })) as {
        bridge: BlackthornBridgeStatusDto;
      };
      if (gen !== bridgeGenRef.current) return;
      onAnnounce(`Connected to the Blackthorn bridge on port ${res.bridge.port}`);
      await loadStatus();
    } catch (err) {
      if (gen !== bridgeGenRef.current) return;
      setSetupError(errText(err));
      await loadStatus();
    } finally {
      if (gen === bridgeGenRef.current) setBusyOp(null);
    }
  };

  const handleStopBridge = async () => {
    const gen = ++bridgeGenRef.current;
    setBusyOp("stop");
    setSetupError(null);
    try {
      await cloakIpc.blackthornAction("stop_bridge", {});
      if (gen !== bridgeGenRef.current) return;
      setProbe(null);
      onAnnounce("Stopped the Blackthorn bridge");
      await loadStatus();
    } catch (err) {
      if (gen === bridgeGenRef.current) setSetupError(errText(err));
    } finally {
      if (gen === bridgeGenRef.current) setBusyOp(null);
    }
  };

  const handleProbeBridge = useCallback(async (automatic = false) => {
    const gen = ++probeGenRef.current;
    setBusyOp("probe");
    setProbe(null);
    if (!automatic) setSetupError(null);
    try {
      const res = (await cloakIpc.blackthornAction("probe_bridge", {
        bridgePort,
      })) as { probe: BlackthornBridgeProbeDto };
      if (gen !== probeGenRef.current) return;
      if (res.probe.reachable) setSetupError(null);
      if (!automatic) {
        setProbe(res.probe);
        onAnnounce(res.probe.detail);
      }
      await loadStatus();
    } catch (err) {
      if (gen === probeGenRef.current) setSetupError(errText(err));
    } finally {
      if (gen === probeGenRef.current) setBusyOp(null);
    }
  }, [bridgePort, loadStatus, onAnnounce]);

  useEffect(() => {
    if (!isVisible || !networkAllowed || busyOp !== null || !snap) return;
    const refresh = () => {
      if (isWin && !isDirectCvm) void handleProbeBridge(true);
      else void loadStatus();
    };
    window.addEventListener("focus", refresh);
    return () => window.removeEventListener("focus", refresh);
  }, [isVisible, networkAllowed, busyOp, snap, isWin, isDirectCvm, handleProbeBridge, loadStatus]);

  const handleSavePatch = async (
    patch: Record<string, unknown>,
    message: string,
    syncDrafts = false,
  ) => {
    const gen = ++saveGenRef.current;
    setBusyOp("save");
    setErrorMsg(null);
    try {
      await cloakIpc.blackthornAction("save_config", patch);
      if (gen !== saveGenRef.current) return;
      if (patch.bridgePort !== undefined && patch.bridgePort !== bridgePort) {
        setProbe(null);
        setSetupError(null);
      }
      if (typeof patch.selectedModelId === "string") {
        const nextState = await cloakIpc.setChatModel("blackthorn", patch.selectedModelId);
        if (gen !== saveGenRef.current) return;
        onStateUpdated(nextState);
      }
      onAnnounce(message);
      await loadStatus(syncDrafts);
    } catch (err) {
      if (gen === saveGenRef.current) setErrorMsg(errText(err));
    } finally {
      if (gen === saveGenRef.current) setBusyOp(null);
    }
  };

  const handleSavePortAndCap = async () => {
    const parsedPort = parseStrictPort(portDraft);
    if (parsedPort === null) {
      setErrorMsg("Bridge port must be a whole number between 1024 and 65535.");
      return;
    }
    const microCap = parseStrictUsdToMicro(dailyCapDraft);
    if (microCap === null) {
      setErrorMsg("Daily cap must be 0 (unlimited) or a USD amount up to 1,000,000 (max 6 decimals).");
      return;
    }
    await handleSavePatch(
      {
        bridgePort: parsedPort,
        dailySpendCapMicroUsd: microCap,
      },
      "Saved Blackthorn bridge port and local daily spend cap",
      true,
    );
  };

  const handleClearReceipts = async () => {
    const gen = ++saveGenRef.current;
    setBusyOp("clear");
    setErrorMsg(null);
    try {
      await cloakIpc.blackthornAction("clear_receipts", {});
      if (gen !== saveGenRef.current) return;
      setConfirmClear(false);
      onAnnounce("Cleared Blackthorn receipt list (daily spend total preserved)");
      await loadStatus();
    } catch (err) {
      if (gen === saveGenRef.current) setErrorMsg(errText(err));
    } finally {
      if (gen === saveGenRef.current) setBusyOp(null);
    }
  };

  const modelOptions = useMemo(() => {
    const liveIds = isDirectCvm
      ? (snap?.state.lastCvmModels ?? [])
      : (snap?.bridge?.liveModels ?? snap?.state.lastBridgeModels ?? []);
    const known = (snap?.knownModels ?? []).filter((m) => !isDirectCvm || m.mode !== "blackthorn");
    if (liveIds.length > 0) {
      return [...new Set(liveIds)].map((id) => ({
        id,
        label: `${known.find((model) => model.id === id)?.displayName ?? id} (Live)`,
      }));
    }
    const options = known.map(({ id, displayName }) => ({ id, label: displayName }));
    if (!options.some(({ id }) => id === selectedModel)) {
      options.unshift({ id: selectedModel, label: selectedModel });
    }
    return options;
  }, [snap, selectedModel, isDirectCvm]);
  const modelAvailable = modelOptions.some(({ id }) => id === selectedModel);

  const receipts = snap?.state.receipts ?? [];
  const filteredReceipts = useMemo(() => {
    const q = receiptQuery.trim().toLowerCase();
    if (!q) return receipts;
    return receipts.filter(
      (r) =>
        r.model.toLowerCase().includes(q)
        || (r.policySha256 ?? "").toLowerCase().includes(q)
        || r.gpuHardware.toLowerCase().includes(q),
    );
  }, [receipts, receiptQuery]);

  const wslCommand = `v=$(curl -fsSL ${CLI_RELEASE_URL}) && tmp=$(mktemp) && `
    + `curl -fsSL "${CLI_DOWNLOAD_BASE}/blackthorn_$(uname -m)_linux_$v" -o "$tmp" && `
    + 'install -Dm755 "$tmp" "$HOME/.local/bin/blackthorn" && rm -f "$tmp" && '
    + `"$HOME/.local/bin/blackthorn" login && "$HOME/.local/bin/blackthorn" serve --port ${bridgePort}`;
  const bridgeStatus = !bridge
    ? "Status unavailable"
    : !bridge.running
      ? "Stopped"
      : bridge.managed ? "Running (managed by Cloak)" : "Running (external)";
  const incogCmd = `export OPENAI_BASE_URL=http://127.0.0.1:${doorPort}/v1`;

  return (
    <section className="cloak-card min-w-0 space-y-4 p-3.5 sm:p-5 select-text [overflow-wrap:anywhere]">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="flex min-w-0 grow basis-64 items-start gap-2.5">
          <span className="mt-0.5 grid h-8 w-8 shrink-0 place-items-center rounded-[8px] border border-hairline bg-subtle text-ink">
            <CloudProviderLogo id="blackthorn" />
          </span>
          <div className="min-w-0 flex-1">
            <h2 className="text-[15px] font-semibold tracking-tight break-words">
              Arcium Blackthorn
            </h2>
            <p className="text-[12px] text-muted break-words">
              {isDirectCvm
                ? "Direct CVM API (Intel TDX + NVIDIA Blackwell B300) — no local CLI required."
                : "The local bridge encrypts prompts on this device before sending them to Arcium."}
            </p>
          </div>
        </div>
        <div className="flex flex-wrap items-center gap-2 text-[12px]">
          <span className={hasKey ? "text-ok font-medium" : "text-muted"}>
            {hasKey ? "Key saved" : "No key saved"}
          </span>
          <OutsideLink href={DOCS_URL} label="Docs" name="Open Arcium Blackthorn documentation" />
          <OutsideLink href={PORTAL_URL} label="Portal" name="Open Arcium Blackthorn portal" />
        </div>
      </div>

      {!networkAllowed && (
        <SubtlePanel className="p-3 text-[12px] text-warn">
          {offline
            ? "Offline Session is active — Blackthorn attestation and inference requests are blocked."
            : "Arcium Blackthorn requires Allowed connections set to Cloud allowed in Settings -> General."}
        </SubtlePanel>
      )}

      <div className="space-y-2 border-t border-hairline pt-3.5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <span className="text-[13px] font-medium">Connection Mode</span>
          <div className="flex flex-wrap gap-1.5">
            <button
              type="button"
              disabled={busyOp !== null}
              onClick={() =>
                void handleSavePatch({ connectionMode: "directCvm" }, "Switched Blackthorn to Direct CVM API")
              }
              className={isDirectCvm ? "cloak-btn-primary" : "cloak-btn-secondary"}
            >
              Direct CVM API
            </button>
            <button
              type="button"
              disabled={busyOp !== null}
              onClick={() =>
                void handleSavePatch({ connectionMode: "localBridge" }, "Switched Blackthorn to Local CLI Bridge")
              }
              className={!isDirectCvm ? "cloak-btn-primary" : "cloak-btn-secondary"}
            >
              Local CLI Bridge
            </button>
          </div>
        </div>
        <p className="text-[11.5px] text-muted">
          {isDirectCvm
            ? "Zero setup across all platforms. Calls bt-api.arcium.com/v1 for DeepSeek V4.1 Flash 1214 (1M ctx, vision, tools). "
            : "Runs blackthorn serve locally for Sealed GPU-only MPC (no CPU TEE) and client-attested CVM sessions. "}
          <OutsideLink href={CVM_DOCS_URL} label="CVM Mode Docs" variant="inline" />
        </p>
      </div>

      <fieldset disabled={busyOp !== null} className="min-w-0 space-y-2 border-t border-hairline pt-3.5">
        <ProviderApiKeyForm
          id="blackthorn-api-key-input"
          label="Blackthorn portal API key"
          hasKey={hasKey}
          onSave={(k) => handleSaveKey(k)}
          onClear={() => handleSaveKey(null)}
        />
        <p className="text-[11.5px] text-muted">
          Create a key or add credits in the Arcium portal.
          {bridge?.managed && " Saving or clearing the key stops the bridge. Start it again to use the new settings."}
        </p>
      </fieldset>

      {isDirectCvm ? (
        <div className="space-y-2.5 border-t border-hairline pt-3.5">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="min-w-0">
              <h3 className="text-[13px] font-medium">Direct CVM API (bt-api.arcium.com/v1)</h3>
              <p className="text-[11.5px] text-sec">
                {cvmAtt
                  ? cvmAtt.summary
                  : "Check live CVM models and Arcium's SEV-SNP gateway attestation nonce."}
              </p>
            </div>
            <button
              type="button"
              disabled={!networkAllowed || torBlocked || busyOp !== null}
              onClick={() => void handleProbeDirectCvm()}
              className="cloak-btn-primary"
            >
              {busyOp === "cvm" ? "Checking…" : "Check Direct CVM"}
            </button>
          </div>
          {cvmAtt && (
            <KvList
              rows={[
                { label: "Gateway TEE", value: [cvmAtt.platform, cvmAtt.product].filter(Boolean).join(" · ") },
                { label: "TLS SPKI SHA-256", value: shortMiddle(cvmAtt.tlsSpkiSha256, 12, 8), mono: true },
                { label: "Live CVM models", value: cvmAtt.cvmModels.join(", ") || "None advertised", mono: true },
              ]}
            />
          )}
        </div>
      ) : (
        <div className="space-y-3 border-t border-hairline pt-3.5">
        <h3 className="flex items-center gap-1.5 text-[13px] font-medium">
          <Terminal aria-hidden="true" className="h-4 w-4 shrink-0 text-muted" />
          Local Sealing Bridge &amp; CLI
        </h3>
        {networkAllowed && torBlocked && (
          <p className="text-[12px] text-warn">Start Tor to check the policy or download the CLI through Cloak.</p>
        )}
        {!snap ? (
          errorMsg ? (
            <button
              type="button"
              className="cloak-btn-secondary"
              onClick={() => {
                setErrorMsg(null);
                void loadStatus();
              }}
            >
              Retry Loading Blackthorn
            </button>
          ) : <p role="status" className="text-[12px] text-sec">Checking the local bridge…</p>
        ) : isWin ? (
          <SubtlePanel className="space-y-2 text-[12px] leading-relaxed">
            <p>
              Arcium publishes prebuilt binaries for macOS and Linux. Install and run blackthorn serve
              inside WSL2 on 127.0.0.1:{bridgePort} and Cloak will connect automatically.
            </p>
            <CopyButton
              value={wslCommand}
              label="Copy WSL2 Install & Start"
              className="cloak-btn-secondary max-w-full !whitespace-normal"
              announceMsg="Copied the install and start command. Paste it in your WSL2 terminal."
              onAnnounce={onAnnounce}
            />
            <details>
              <summary className="cursor-pointer text-sec">View command</summary>
              <code className="mt-1 block font-mono-cloak text-[11.5px]">{wslCommand}</code>
            </details>
            {viaTorAtt && <p>Commands you run in WSL2 use its network settings, outside Cloak’s Tor connection.</p>}
          </SubtlePanel>
        ) : (
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="min-w-0 text-[12px]">
              <p>{snap.cli.installed ? `CLI installed · ${snap.cli.version ?? "Version unknown"}` : "CLI not installed"}</p>
              {!snap.cli.installed && (
                <p className="text-sec">
                  {snap.nativeCliSupported
                    ? "Install the CLI to start a bridge on this device."
                    : "Arcium provides a Linux CLI for x86_64 and arm64."}
                </p>
              )}
              {snap.cli.installed && !snap.cli.supportsFullAttestation && (
                <p className="text-sec">Update to version 0.9.1 or later for all 11 GPU checks.</p>
              )}
            </div>
            {snap.nativeCliSupported && (
              <button
                type="button"
                disabled={!networkAllowed || torBlocked || busyOp !== null}
                onClick={() => void handleInstallCli()}
                className={snap.cli.installed ? "cloak-btn-secondary" : "cloak-btn-primary"}
              >
                {busyOp === "install"
                  ? "Installing…"
                  : installError ? "Retry" : snap.cli.installed ? "Update CLI" : "Install CLI"}
              </button>
            )}
          </div>
        )}
        {snap && (isWin || snap.nativeCliSupported) && (
          <div className="space-y-1 text-[11.5px] text-sec">
            <OutsideLink href={CLI_RELEASE_URL} label={CLI_RELEASE_URL} variant="inline" className="max-w-full" />
            {busyOp === "install" && !installNotice && <p role="status">Downloading the CLI and checking its version…</p>}
            <StatusNote error={installError} />
            {installNotice && (
              <div className="flex flex-wrap items-center justify-between gap-2">
                <StatusNote notice={installNotice} />
                <button type="button" className="cloak-btn-secondary" onClick={() => setInstallNotice(null)}>
                  Dismiss
                </button>
              </div>
            )}
          </div>
        )}
        {snap && (
          <div className="flex flex-wrap items-center justify-between gap-2 text-[12px]">
            <div className="min-w-0">
              <p className="font-medium break-words" role="status">{bridgeStatus}</p>
              <p className="font-mono-cloak text-sec">127.0.0.1:{bridge?.port ?? bridgePort}</p>
            </div>
            <div className="flex flex-wrap items-center gap-2">
              {bridge?.managed ? (
                <button
                  type="button"
                  disabled={busyOp !== null}
                  onClick={() => void handleStopBridge()}
                  className="cloak-btn-secondary"
                >
                  {busyOp === "stop" ? "Stopping…" : "Stop Bridge"}
                </button>
              ) : !bridge?.running && !isWin && (snap.nativeCliSupported || snap.cli.installed) && (
                <button
                  type="button"
                  disabled={!networkAllowed || busyOp !== null || !snap.cli.installed}
                  onClick={() => void handleStartBridge()}
                  className="cloak-btn-primary"
                >
                  {busyOp === "start" ? "Connecting…" : "Start Local Bridge"}
                </button>
              )}
              <button
                type="button"
                disabled={!networkAllowed || busyOp !== null}
                onClick={() => void handleProbeBridge()}
                className={`${isWin && !bridge?.running ? "cloak-btn-primary" : "cloak-btn-secondary"} inline-flex items-center gap-1.5`}
              >
                <RefreshCw
                  aria-hidden="true"
                  className={`h-3.5 w-3.5 ${busyOp === "probe" ? "motion-safe:animate-spin" : ""}`}
                />
                {busyOp === "probe" ? "Checking…" : "Test Bridge"}
              </button>
            </div>
          </div>
        )}
        {bridge?.running && !bridge.managed && (
          <p className="text-[11.5px] text-sec">
            To stop the bridge, press Ctrl+C {isWin ? "in WSL2" : "in the terminal where you started it"}.
          </p>
        )}
        <StatusNote error={setupError ?? bridge?.lastError} />
        {probe && (!probe.reachable || bridge?.running !== false) && (
          <p className={`text-[12px] ${probe.reachable ? "text-ok" : "text-warn"}`}>
            {probe.detail}
          </p>
        )}
      </div>
      )}

      <div className="space-y-3 border-t border-hairline pt-3.5">
        <div className="space-y-1.5">
          <label htmlFor="blackthorn-model-select" className="text-[12.5px] font-medium block">
            Model
          </label>
          <select
            id="blackthorn-model-select"
            value={modelAvailable ? selectedModel : ""}
            disabled={!snap || !networkAllowed || busyOp !== null}
            onChange={(e) =>
              void handleSavePatch(
                { selectedModelId: e.target.value },
                `Selected Blackthorn model ${e.target.value}`,
              )
            }
            className="cloak-input w-full min-w-0 max-w-full"
          >
            {!modelAvailable && <option value="" disabled>Choose a live model</option>}
            {modelOptions.map((m) => (
              <option key={m.id} value={m.id}>
                {m.label}
              </option>
            ))}
          </select>
          {!modelAvailable && (
            <p className="text-[12px] text-warn">
              {isDirectCvm
                ? "Direct CVM no longer lists your saved model."
                : "The bridge no longer lists your saved model."}
            </p>
          )}
        </div>
        <details className="text-[12px] text-sec">
          <summary className="cursor-pointer">Connect coding agents through Cloak Incognito</summary>
          <CopySnippet value={incogCmd} label="Cloak Incognito export command" onCopied={onAnnounce} multiline />
        </details>
      </div>

      {!isDirectCvm && (
      <div className="space-y-3 border-t border-hairline pt-3.5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="min-w-0">
            <h3 className="text-[13px] font-medium">GPU-Only MPC &amp; CC Attestation Inspector</h3>
            <p className="mt-1 text-[12px] leading-relaxed text-sec">
              Cloak checks the live policy and the three MPC participants against Arcium’s signed release.
              Sigstore verifies the signer and the entry in the Rekor log.
              {viaTorAtt
                ? " Cloak skips local GPU checks while Tor is enabled."
                : snap?.cli.supportsFullAttestation
                  ? " The local CLI also runs 11 GPU checks."
                  : isWin
                    ? " Run ~/.local/bin/blackthorn verify in WSL2 for the 11 GPU checks."
                    : " The full set of 11 GPU checks requires CLI version 0.9.1 or later."}
            </p>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <OutsideLink
              href={TRANSPARENCY_URL}
              label="Transparency Repo"
              name="Open Arcium Blackthorn transparency repository"
            />
            <button
              type="button"
              disabled={!snap || !networkAllowed || torBlocked || busyOp !== null}
              onClick={() => void handleVerifyLive()}
              className="cloak-btn-primary inline-flex items-center gap-1.5"
            >
              <ShieldCheck aria-hidden="true" className="h-3.5 w-3.5" />
              {busyOp === "verify" ? "Checking…" : "Check Policy"}
            </button>
          </div>
        </div>

        <StatusNote error={errorMsg} />

        {att ? (
          <SubtlePanel className="p-3.5 space-y-2.5 text-[12px]">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <span className={`min-w-0 break-words font-semibold ${att.verified && att.sigstoreVerified ? "text-ok" : "text-warn"}`}>
                {att.sigstoreVerified ? att.summary : "Run Check Policy to verify this release with Sigstore."}
              </span>
              <span className="text-[11px] text-muted tabular-nums">
                Checked {formatRelativeTime(att.verifiedAt)}
              </span>
            </div>
            <KvList
              className="space-y-1.5 text-[11.5px] [&_.truncate]:whitespace-normal"
              rows={[
                {
                  label: "Sigstore Fulcio + Rekor",
                  value: att.sigstoreVerified
                    ? att.rekorLogIndex != null ? `Verified · Rekor #${att.rekorLogIndex}` : "Verified"
                    : "Not verified",
                },
                {
                  label: "Release signer",
                  value: att.sigstoreSigner,
                  show: Boolean(att.sigstoreSigner),
                },
                {
                  label: "GPU hardware",
                  value: `${att.cliGpuDevice} · Driver ${att.cliDriverVersion ?? "unknown"}`
                    + ` · VBIOS ${att.cliVbiosVersion ?? "unknown"}`,
                  show: Boolean(att.cliGpuDevice),
                },
                { label: "CPU TEE in trust chain", value: "None (GPU CC + 3-party MPC only)" },
                { label: "Gateway policy SHA-256", value: shortMiddle(att.policy.policySha256, 12, 8), mono: true },
                { label: "GPU root SHA-384", value: shortMiddle(att.policy.gpuRootSha384, 12, 8), mono: true },
                {
                  label: "Pinned engine writes",
                  value: `${att.policy.pinnedProgramWrites} program · ${att.policy.pinnedLaunchWrites} launch`,
                },
                {
                  label: "Model weights digest",
                  value: att.policy.modelWeightsSha256
                    ? shortMiddle(att.policy.modelWeightsSha256, 12, 8)
                    : "Unavailable",
                  mono: Boolean(att.policy.modelWeightsSha256),
                },
                {
                  label: "MPC party roster",
                  value: `${att.mpcPartyCount}/3 pinned Ed25519 keys (${att.mpcRosterMatchesPinned ? "matched" : "mismatch"})`,
                },
              ]}
            />
            <Disclosure
              title={`Verification checks (${att.checks.length + att.cliChecks.length})`}
              open={checksOpen}
              onToggle={() => setChecksOpen((v) => !v)}
            >
              <ul className="space-y-2.5 text-[12px] leading-relaxed">
                {[...att.checks, ...att.cliChecks].map((c, idx) => (
                  <li key={`${c.name}-${idx}`} className="flex items-start gap-2">
                    {c.ok ? (
                      <CheckCircle2 aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0 text-ok" />
                    ) : (
                      <XCircle aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0 text-err" />
                    )}
                    <div className="min-w-0 flex-1">
                      <p className="font-medium text-ink">
                        <span className="sr-only">{c.ok ? "Passed" : "Failed"} </span>
                        {c.name}
                      </p>
                      {c.detail && <p className="text-sec">{c.detail}</p>}
                    </div>
                  </li>
                ))}
              </ul>
            </Disclosure>
          </SubtlePanel>
        ) : (
          <SubtlePanel className="p-3 text-[12px] text-sec">
            No checks yet. Check Policy verifies the release without using credits.
          </SubtlePanel>
        )}
      </div>
      )}

      <Disclosure
        title="Bridge Port, Spend Caps & Receipts"
        open={advancedOpen}
        onToggle={() => setAdvancedOpen((v) => !v)}
      >
        <div className="space-y-3">
          <ToggleRow
            title={isDirectCvm ? "Route Direct CVM traffic through Tor" : "Use Tor for checks and downloads"}
            description={
              isDirectCvm
                ? "Currently using Tor when enabled: Arcium cannot see your IP address for Direct CVM inference or gateway checks."
                : "Cloak routes policy checks, Sigstore checks and CLI downloads over Tor. "
                  + "It skips local CLI hardware verification while Tor is enabled."
            }
            disabled={!networkAllowed || busyOp !== null}
            checked={viaTorAtt}
            onChange={(next) =>
              void handleSavePatch({ viaTorAttestation: next }, `Tor for Blackthorn checks and downloads ${next ? "on" : "off"}`)
            }
          />
          <ToggleRow
            title="Require a verified policy"
            description="Cloak marks Blackthorn as ready only after the policy check passes."
            disabled={!networkAllowed || busyOp !== null}
            checked={Boolean(cfg?.requireVerifiedAttestation ?? true)}
            onChange={(next) =>
              void handleSavePatch(
                { requireVerifiedAttestation: next },
                `Blackthorn policy check requirement ${next ? "enabled" : "disabled"}`,
              )
            }
          />
          <div className="grid grid-cols-1 sm:grid-cols-2 gap-2.5">
            <div>
              <label htmlFor="blackthorn-port-input" className="text-[11.5px] text-sec block mb-1">
                Local bridge port (127.0.0.1)
              </label>
              <input
                id="blackthorn-port-input"
                type="text"
                value={portDraft}
                onChange={(e) => {
                  draftsDirtyRef.current = true;
                  setPortDraft(e.target.value);
                }}
                className="cloak-input w-full font-mono-cloak"
              />
            </div>
            <div>
              <label htmlFor="blackthorn-cap-input" className="text-[11.5px] text-sec block mb-1">
                Daily local cap (USD, readiness; 0 = off)
              </label>
              <input
                id="blackthorn-cap-input"
                type="text"
                value={dailyCapDraft}
                onChange={(e) => {
                  draftsDirtyRef.current = true;
                  setDailyCapDraft(e.target.value);
                }}
                className="cloak-input w-full font-mono-cloak"
              />
            </div>
          </div>
          <div className="flex flex-wrap items-center justify-between gap-2 text-[11.5px] text-sec">
            <span className="tabular-nums">
              Today: {formatMicroUsd(snap?.spend.settledTodayMicroUsd ?? 0)} · GPU cached tokens:{" "}
              {formatInt(snap?.spend.totalCachedTokens ?? 0)}
            </span>
            <button
              type="button"
              disabled={busyOp !== null}
              onClick={() => void handleSavePortAndCap()}
              className="cloak-btn-secondary"
            >
              Save Limits
            </button>
          </div>

          <div className="space-y-2 border-t border-hairline pt-2.5">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <span className="text-[12px] font-medium">
                Recent GPU-CC Receipts ({receipts.length})
              </span>
              {receipts.length > 0 && !confirmClear && (
                <button
                  type="button"
                  disabled={busyOp !== null}
                  onClick={() => setConfirmClear(true)}
                  className="cloak-btn-secondary text-[11px]"
                >
                  Clear list…
                </button>
              )}
              {confirmClear && (
                <div className="flex items-center gap-1.5">
                  <button
                    type="button"
                    disabled={busyOp !== null}
                    onClick={() => setConfirmClear(false)}
                    className="cloak-btn-secondary text-[11px]"
                  >
                    Cancel
                  </button>
                  <button
                    type="button"
                    disabled={busyOp !== null}
                    onClick={() => void handleClearReceipts()}
                    className="cloak-btn-primary text-[11px]"
                  >
                    Confirm Clear
                  </button>
                </div>
              )}
            </div>
            {receipts.length > 5 && (
              <input
                type="search"
                value={receiptQuery}
                onChange={(e) => setReceiptQuery(e.target.value)}
                placeholder="Filter receipts by model, GPU, or policy hash…"
                className="cloak-input w-full text-[12px]"
              />
            )}
            {filteredReceipts.length === 0 ? (
              <p className="text-[11.5px] text-muted">No Blackthorn receipts recorded yet.</p>
            ) : (
              <div className="max-h-56 overflow-y-auto divide-y divide-hairline rounded-[8px] border border-hairline">
                {filteredReceipts.map((r) => (
                  <div key={r.id} className="px-3 py-2 text-[11.5px] flex items-center justify-between gap-2">
                    <div className="min-w-0 flex-1">
                      <p className="font-medium truncate">{r.model}</p>
                      <p className="text-muted font-mono-cloak text-[11px] truncate">
                        {r.gpuHardware} · {r.mpcPartyCount}-MPC · cached {formatInt(r.cachedPromptTokens)} tok
                      </p>
                    </div>
                    <div className="text-right shrink-0 tabular-nums">
                      <p>{formatMicroUsd(r.estimatedMicroUsd)}</p>
                      <p className="text-[10.5px] text-muted">{formatRelativeTime(r.timestamp)}</p>
                    </div>
                  </div>
                ))}
              </div>
            )}
          </div>
        </div>
      </Disclosure>

      <ProviderPrivacyModes modes={modes} />
    </section>
  );
}
