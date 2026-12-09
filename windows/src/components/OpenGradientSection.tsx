import { useCallback, useEffect, useState } from "react";
import { AlertTriangle, CheckCircle2, KeyRound, Lock, RefreshCw, ShieldCheck, Wallet } from "lucide-react";
import { cloakIpc } from "../lib/ipc";
import { errText, shortMiddle } from "../lib/format";
import { SegmentedControl, StatusPill } from "./Controls";
import { AlertBanner, CopyButton, KvList, SectionCard, SubtlePanel } from "./primitives";

interface OgStatus {
  allowedInCurrentProfile: boolean; profileNotice: string | null;
  authKind: "none" | "developerApiKey" | "chatSession" | "refreshUncertain";
  accountEmail: string | null; relayUrl: string; registryRpcUrl: string; expectedPcrHash: string | null;
  settlementMode: "private" | "batchHashed"; verifyBeforeRelease: boolean;
  walletAddress: string | null; paymentUncertainPending: boolean; unresolvedOperations: number;
  recentReceipts: OgReceipt[];
}
interface OgOpgStatus {
  address: string | null; opgBalanceDisplay: string; ethBalanceWei: string; permit2AllowanceDisplay: string;
  hasMinimumGas: boolean;
}
interface OgTee {
  teeId: string; endpoint: string; paymentAddress: string; pcrHash: string;
  hasOhttp: boolean; hasTlsPin: boolean;
}
interface OgReceipt {
  operationId: string; mode: string; model: string; upstreamProvider: string; recordedAt: string; verifiedLocally: boolean;
  teeEndpoint: string; pcrHash: string; paymentTxHash: string | null; settlementMode: string | null;
  costStatus: string; disclosure: string;
}

export function OpenGradientSection({ canReachCloud, termsAccepted, onOpenOverview, onAnnounce }: {
  canReachCloud: boolean; termsAccepted: boolean; onOpenOverview: () => void; onAnnounce: (msg: string) => void;
}) {
  const [tab, setTab] = useState<"private" | "verified" | "receipts">("private");
  const [status, setStatus] = useState<OgStatus | null>(null);
  const [opg, setOpg] = useState<OgOpgStatus | null>(null);
  const [tees, setTees] = useState<OgTee[]>([]);
  const [receipts, setReceipts] = useState<OgReceipt[]>([]);
  const [apiKeyDraft, setApiKeyDraft] = useState("");
  const [relayDraft, setRelayDraft] = useState("");
  const [pcrDraft, setPcrDraft] = useState("");
  const [capDraft, setCapDraft] = useState("5.0");
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    try {
      const [st, r] = await Promise.all([
        cloakIpc.opengradientAction<OgStatus>("status"),
        cloakIpc.opengradientAction<OgReceipt[]>("recent_receipts"),
      ]);
      setStatus(st); setReceipts(r); setRelayDraft(st.relayUrl); setPcrDraft(st.expectedPcrHash ?? "");
    } catch (e) { setError(errText(e)); }
  }, []);

  useEffect(() => { void refresh(); }, [refresh]);

  const run = async (fn: () => Promise<void>) => {
    setBusy(true); setError(null); setNote(null);
    try { await fn(); await refresh(); } catch (e) { setError(errText(e)); } finally { setBusy(false); }
  };

  return (
    <div className="space-y-4">
      <SectionCard title="OpenGradient (Dual-Track Confidential & Verified AI)" subtitle="Track 1 uses confidential OHTTP (no wallet). Track 2 pays per turn in Base $OPG via x402 Permit2 with pinned enclave TLS. Both tracks verify RSA-PSS signatures locally before releasing answers." className="p-5 space-y-3.5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex flex-wrap items-center gap-1.5">
            {status && status.authKind !== "none"
              ? <StatusPill tone={status.authKind === "refreshUncertain" ? "amber" : "green"} icon={<KeyRound aria-hidden="true" className="h-3 w-3" />}>{status.authKind === "chatSession" ? `CLI-Auth${status.accountEmail ? ` · ${status.accountEmail}` : ""}` : status.authKind === "refreshUncertain" ? "Session Needs Re-Auth" : "API Key Saved"}</StatusPill>
              : <StatusPill tone="neutral">Track 1 Not Set</StatusPill>}
            {status?.walletAddress
              ? <StatusPill tone="green" icon={<Wallet aria-hidden="true" className="h-3 w-3" />}>Base $OPG Wallet Ready</StatusPill>
              : <StatusPill tone="neutral">No $OPG Wallet</StatusPill>}
            <StatusPill tone="green" icon={<ShieldCheck aria-hidden="true" className="h-3 w-3" />}>RSA-PSS Local Verify On</StatusPill>
          </div>
          <div className="w-[360px] max-w-full">
            <SegmentedControl<"private" | "verified" | "receipts"> ariaLabel="OpenGradient track" value={tab} onChange={setTab} options={[
              { value: "private", label: "Private (OHTTP)" }, { value: "verified", label: "Verified ($OPG)" }, { value: "receipts", label: `Enclaves (${receipts.length})` },
            ]} />
          </div>
        </div>

        <AlertBanner tone="info" title="Honest upstream disclosure">
          <p className="text-[12px] text-sec">OpenGradient terminates OHTTP/TLS inside an attested AWS Nitro proxy enclave and forwards prompts to commercial upstream providers (OpenAI, Anthropic, Google, xAI) who receive plaintext.</p>
        </AlertBanner>
        {error && <AlertBanner tone="err" role="alert"><p className="text-[12px]">{error}</p></AlertBanner>}
        {note && <AlertBanner tone="ok"><p className="text-[12px] break-all">{note}</p></AlertBanner>}

        {tab === "private" && (
          <div className="space-y-3">
            <SubtlePanel className="p-3.5 space-y-2.5">
              <p className="text-[12.5px] font-semibold">Developer API Key (Recommended · No Wallet)</p>
              <div className="flex gap-2">
                <input type="password" value={apiKeyDraft} onChange={(e) => setApiKeyDraft(e.target.value)} placeholder="df_sk_..." className="cloak-input font-mono-cloak min-w-0 flex-1" />
                <button type="button" disabled={busy || !apiKeyDraft.trim()} className="cloak-btn-primary shrink-0" onClick={() => void run(async () => { await cloakIpc.opengradientAction("set_api_key", { apiKey: apiKeyDraft.trim() }); setApiKeyDraft(""); onAnnounce("Saved OpenGradient API key"); })}>Save Key</button>
                {status && status.authKind !== "none" && <button type="button" disabled={busy} className="cloak-btn-secondary shrink-0" onClick={() => void run(async () => { await cloakIpc.opengradientAction("disconnect"); onAnnounce("Disconnected OpenGradient Private"); })}>Disconnect</button>}
              </div>
              <div className="flex flex-wrap items-center gap-2 pt-1">
                <button type="button" disabled={busy || !canReachCloud} className="cloak-btn-secondary" onClick={() => void run(async () => { const res = await cloakIpc.opengradientAction<{ authUrl: string; callbackPort: number }>("start_cli_auth"); setNote(`Opened browser sign-in (listening on 127.0.0.1:${res.callbackPort}): ${res.authUrl}`); })}>Sign in via Browser (CLI-Auth)…</button>
                <button type="button" disabled={busy || !canReachCloud} className="cloak-btn-secondary inline-flex items-center gap-1" onClick={() => void run(async () => { const d = await cloakIpc.opengradientAction<{ activeTeeCount: number }>("doctor"); setNote(`Doctor passed: ${d.activeTeeCount} active enclaves discovered on TEERegistry.`); })}><RefreshCw aria-hidden="true" className="h-3.5 w-3.5" />Run Doctor</button>
              </div>
            </SubtlePanel>
            <SubtlePanel className="p-3.5 space-y-2">
              <p className="text-[12px] font-medium text-sec">OHTTP Relay URL (allowlisted OpenGradient hosts only)</p>
              <div className="flex gap-2">
                <input type="text" value={relayDraft} onChange={(e) => setRelayDraft(e.target.value)} className="cloak-input font-mono-cloak min-w-0 flex-1" />
                <button type="button" disabled={busy} className="cloak-btn-secondary shrink-0" onClick={() => void run(async () => { await cloakIpc.opengradientAction("set_relay_url", { relayUrl: relayDraft.trim() }); setNote("Updated OHTTP relay URL."); })}>Save Relay</button>
              </div>
            </SubtlePanel>
          </div>
        )}

        {tab === "verified" && (
          <div className="space-y-3">
            {!termsAccepted ? (
              <SubtlePanel className="flex items-center justify-between gap-3 p-3.5 text-[12.5px]"><span className="text-sec">Accept Beta Wallet Terms in Overview to create or spend from an OpenGradient Base $OPG wallet.</span><button type="button" className="cloak-btn-primary shrink-0" onClick={onOpenOverview}>Review Terms…</button></SubtlePanel>
            ) : (
              <>
                {status?.paymentUncertainPending && (
                  <AlertBanner tone="warn" icon={<AlertTriangle aria-hidden="true" className="h-4 w-4" />} title="Previous Base $OPG x402 payment status is pending" actions={<button type="button" disabled={busy} className="cloak-btn-secondary" onClick={() => void run(async () => { await cloakIpc.opengradientAction("clear_payment_guard"); setNote("Cleared payment guard after verification."); })}>I checked my balance</button>}>
                    <p className="text-[12px] text-sec">Verify your Base $OPG balance before clearing this guard so Cloak never double-signs an ambiguous charge.</p>
                  </AlertBanner>
                )}
                <SubtlePanel className="p-3.5 space-y-2.5">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <p className="text-[12.5px] font-semibold">Dedicated Isolated Base $OPG Wallet</p>
                    {!status?.walletAddress
                      ? <button type="button" disabled={busy} className="cloak-btn-primary" onClick={() => void run(async () => { await cloakIpc.opengradientAction("create_wallet"); onAnnounce("Created isolated OpenGradient Base wallet"); })}>Create $OPG Wallet</button>
                      : <div className="flex items-center gap-2"><code className="font-mono-cloak text-[11.5px]">{shortMiddle(status.walletAddress, 10, 8)}</code><CopyButton label="Copy" ariaLabel="Copy wallet address" value={status.walletAddress} /><button type="button" disabled={busy || !canReachCloud} className="cloak-btn-secondary" onClick={() => void run(async () => { const s = await cloakIpc.opengradientAction<OgOpgStatus>("opg_status"); setOpg(s); })}>Check Balance</button></div>}
                  </div>
                  {opg && <KvList rows={[["$OPG Balance (Base)", `${opg.opgBalanceDisplay} OPG`], ["Base ETH gas ready", opg.hasMinimumGas ? "Ready" : "Low (<0.0002 ETH)"], ["Permit2 Allowance", `${opg.permit2AllowanceDisplay} OPG`]].map(([label, value]) => ({ label, value, mono: true }))} />}
                  {status?.walletAddress && (
                    <div className="flex flex-wrap items-center gap-2 pt-1 border-t border-hairline">
                      <span className="text-[12px] text-sec">Bounded Permit2 cap ($OPG):</span>
                      <input type="text" value={capDraft} onChange={(e) => setCapDraft(e.target.value)} className="cloak-input font-mono-cloak w-24" />
                      <button type="button" disabled={busy || !canReachCloud} className="cloak-btn-secondary" onClick={() => void run(async () => { const r = await cloakIpc.opengradientAction<{ txHash: string }>("opg_approve_permit2", { opgCap: capDraft.trim() }); setNote(`Permit2 bounded approval broadcast: ${r.txHash}`); })}>Approve Permit2 Cap</button>
                    </div>
                  )}
                </SubtlePanel>
                <SubtlePanel className="p-3.5 space-y-2">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div><p className="text-[12.5px] font-semibold">On-Chain Settlement Mode (X-SETTLEMENT-TYPE)</p><p className="text-[11.5px] text-sec">Defaults strictly to Private (off-chain proof only). Batch commits hashes only; full plaintext on-chain settlement is permanently omitted.</p></div>
                    <div className="w-[240px] max-w-full">
                      <SegmentedControl<"private" | "batch"> ariaLabel="Settlement mode" value={status?.settlementMode === "batchHashed" ? "batch" : "private"} onChange={(m) => void run(async () => { await cloakIpc.opengradientAction("set_settlement_mode", { settlementMode: m }); onAnnounce(`OpenGradient settlement set to ${m}`); })} options={[{ value: "private", label: "Private" }, { value: "batch", label: "Batch Hashed" }]} />
                    </div>
                  </div>
                </SubtlePanel>
              </>
            )}
          </div>
        )}

        {tab === "receipts" && (
          <div className="space-y-3">
            <SubtlePanel className="p-3.5 space-y-2">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <p className="text-[12.5px] font-semibold">Optional AWS Nitro Enclave PCR Pin (Fail-Closed)</p>
                <button type="button" disabled={busy || !canReachCloud} className="cloak-btn-secondary inline-flex items-center gap-1" onClick={() => void run(async () => { const list = await cloakIpc.opengradientAction<OgTee[]>("list_active_tees"); setTees(list); setNote(`Loaded ${list.length} active enclaves from TEERegistry.`); })}><RefreshCw aria-hidden="true" className="h-3.5 w-3.5" />Discover Enclaves</button>
              </div>
              <div className="flex gap-2">
                <input type="text" value={pcrDraft} onChange={(e) => setPcrDraft(e.target.value)} placeholder="Optional 0x... 64-hex PCR hash" className="cloak-input font-mono-cloak min-w-0 flex-1" />
                <button type="button" disabled={busy} className="cloak-btn-secondary shrink-0" onClick={() => void run(async () => { await cloakIpc.opengradientAction("set_pcr_pin", { pcrHash: pcrDraft.trim() || null }); setNote(pcrDraft.trim() ? "Saved enclave PCR pin." : "Cleared PCR pin."); })}>Save Pin</button>
              </div>
              {tees.length > 0 && (
                <div className="space-y-1.5 pt-1">{tees.map((t) => (
                  <div key={t.teeId} className="rounded-[7px] border border-hairline bg-card px-3 py-2 text-[11.5px] space-y-1">
                    <div className="flex items-center justify-between gap-2"><span className="font-mono-cloak font-medium truncate">{t.endpoint}</span><div className="flex gap-1 shrink-0">{t.hasOhttp && <StatusPill tone="green">OHTTP</StatusPill>}{t.hasTlsPin && <StatusPill tone="green">TLS Pin</StatusPill>}</div></div>
                    <p className="font-mono-cloak text-[10.5px] text-muted truncate">PCR: {t.pcrHash} · PayTo: {shortMiddle(t.paymentAddress, 8, 6)}</p>
                  </div>
                ))}</div>
              )}
            </SubtlePanel>
            <SubtlePanel className="p-3.5 space-y-2">
              <p className="text-[12.5px] font-semibold">Recent Locally-Verified RSA-PSS Receipts ({receipts.length})</p>
              {receipts.length === 0 ? <p className="text-[12px] text-muted">No OpenGradient turns completed yet.</p> : (
                <div className="space-y-1.5 max-h-64 overflow-y-auto">{receipts.slice(0, 12).map((r) => (
                  <div key={r.operationId} className="rounded-[7px] border border-hairline bg-card px-3 py-2 text-[11.5px] space-y-0.5">
                    <div className="flex items-center justify-between gap-2"><span className="font-medium truncate">{r.model} ({r.mode})</span><StatusPill tone={r.verifiedLocally ? "green" : "red"} icon={r.verifiedLocally ? <CheckCircle2 aria-hidden="true" className="h-3 w-3" /> : <Lock aria-hidden="true" className="h-3 w-3" />}>{r.verifiedLocally ? "RSA-PSS Verified" : "Blocked"}</StatusPill></div>
                    <p className="font-mono-cloak text-[10.5px] text-muted truncate">{r.teeEndpoint}{r.paymentTxHash ? ` · tx ${shortMiddle(r.paymentTxHash, 8, 6)}` : ""}{r.settlementMode ? ` · ${r.settlementMode}` : ""}</p>
                  </div>
                ))}</div>
              )}
            </SubtlePanel>
          </div>
        )}
      </SectionCard>
    </div>
  );
}
