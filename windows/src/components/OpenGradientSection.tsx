import { useCallback, useEffect, useMemo, useState } from "react";
import { AlertTriangle, CheckCircle2, KeyRound, Lock, RefreshCw, ShieldCheck, Wallet } from "lucide-react";
import { cloakIpc } from "../lib/ipc";
import { errText, formatCount, formatDecimalString, formatInt, shortMiddle } from "../lib/format";
import { SegmentedControl, StatusPill } from "./Controls";
import { AlertBanner, CopyButton, KvList, SectionCard, ShowMoreFooter, SubtlePanel, TechnicalErrorBanner } from "./primitives";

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

const PAGE_SIZE = 20;

function formatPermit2Allowance(raw: string): { display: string; unlimited: boolean } {
  const cleaned = raw.trim().replaceAll(",", "");
  const token = cleaned.split(/\s+/)[0] ?? cleaned;
  const intPart = token.split(".")[0] ?? token;
  const numeric = Number(token);
  if (intPart.length >= 19 || (Number.isFinite(numeric) && numeric >= 1e18)) {
    return { display: "Unlimited", unlimited: true };
  }
  return { display: `${formatDecimalString(token, 6)} OPG`, unlimited: false };
}

function validateOpgCap(raw: string): string | null {
  const trimmed = raw.trim();
  if (!trimmed) return "Enter a positive $OPG cap.";
  if (!/^\d+(\.\d{1,18})?$/.test(trimmed)) return "Use a positive decimal value (up to 18 decimals).";
  const n = Number(trimmed);
  if (!Number.isFinite(n) || n <= 0 || n > 1_000_000) return "Cap must be greater than 0 and at most 1,000,000 OPG.";
  return null;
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
  const [teeQuery, setTeeQuery] = useState("");
  const [teesShown, setTeesShown] = useState(PAGE_SIZE);
  const [receiptsShown, setReceiptsShown] = useState(PAGE_SIZE);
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

  const capError = useMemo(() => validateOpgCap(capDraft), [capDraft]);
  const filteredTees = useMemo(() => {
    const q = teeQuery.trim().toLowerCase();
    if (!q) return tees;
    return tees.filter((t) =>
      t.endpoint.toLowerCase().includes(q)
      || t.teeId.toLowerCase().includes(q)
      || t.pcrHash.toLowerCase().includes(q)
      || t.paymentAddress.toLowerCase().includes(q));
  }, [tees, teeQuery]);

  const permit2Fmt = opg ? formatPermit2Allowance(opg.permit2AllowanceDisplay) : null;

  return (
    <div className="space-y-4">
      <SectionCard title="OpenGradient (Dual-Track Confidential & Verified AI)" subtitle="Track 1 uses confidential OHTTP (no wallet). Track 2 pays per turn in Base $OPG via x402 Permit2 with pinned enclave TLS. Both tracks verify RSA-PSS signatures locally before releasing answers." className="p-5 space-y-3.5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex flex-wrap items-center gap-1.5">
            {status && status.authKind !== "none"
              ? <StatusPill tone={status.authKind === "refreshUncertain" ? "amber" : "green"} icon={<KeyRound aria-hidden="true" className="h-3 w-3 shrink-0" />}>{status.authKind === "chatSession" ? "CLI-Auth Connected" : status.authKind === "refreshUncertain" ? "Session Needs Re-Auth" : "API Key Saved"}</StatusPill>
              : <StatusPill tone="neutral">Track 1 Not Set</StatusPill>}
            {status?.walletAddress
              ? <StatusPill tone="green" icon={<Wallet aria-hidden="true" className="h-3 w-3 shrink-0" />}>Base $OPG Wallet Ready</StatusPill>
              : <StatusPill tone="neutral">No $OPG Wallet</StatusPill>}
            <StatusPill tone="green" icon={<ShieldCheck aria-hidden="true" className="h-3 w-3 shrink-0" />}>RSA-PSS Local Verify On</StatusPill>
          </div>
          <div className="min-w-0 max-w-full">
            <SegmentedControl<"private" | "verified" | "receipts"> ariaLabel="OpenGradient track" value={tab} onChange={setTab} options={[
              { value: "private", label: "Private (OHTTP)" }, { value: "verified", label: "Verified ($OPG)" }, { value: "receipts", label: `Receipts (${formatInt(receipts.length)})` },
            ]} />
          </div>
        </div>

        <AlertBanner tone="info" title="Honest upstream disclosure">
          <p className="text-[12px] text-sec">OpenGradient terminates OHTTP/TLS inside an attested AWS Nitro proxy enclave and forwards prompts to commercial upstream providers (OpenAI, Anthropic, Google, xAI) who receive plaintext.</p>
        </AlertBanner>
        <TechnicalErrorBanner error={error} />
        {note && <AlertBanner tone="ok"><p className="text-[12px] [overflow-wrap:anywhere]">{note}</p></AlertBanner>}

        {tab === "private" && (
          <div className="space-y-3">
            <SubtlePanel className="p-3.5 space-y-2.5">
              <form className="space-y-2.5" onSubmit={(e) => { e.preventDefault(); if (!busy && apiKeyDraft.trim()) void run(async () => { await cloakIpc.opengradientAction("set_api_key", { apiKey: apiKeyDraft.trim() }); setApiKeyDraft(""); onAnnounce("Saved OpenGradient API key"); }); }}>
                <label htmlFor="og-api-key-input" className="text-[12.5px] font-semibold block cursor-pointer">Developer API Key (Recommended · No Wallet)</label>
                {status?.authKind === "chatSession" && status.accountEmail && (
                  <p className="text-[11.5px] text-sec [overflow-wrap:anywhere]" title={status.accountEmail}>
                    Signed in as <span className="font-mono-cloak text-ink">{status.accountEmail}</span>
                  </p>
                )}
                <div className="flex flex-wrap gap-2">
                  <input id="og-api-key-input" type="password" value={apiKeyDraft} onChange={(e) => setApiKeyDraft(e.target.value)} placeholder="df_sk_..." className="cloak-input font-mono-cloak min-w-[12rem] flex-1" />
                  <button type="submit" disabled={busy || !apiKeyDraft.trim()} className="cloak-btn-primary shrink-0">Save Key</button>
                  {status && status.authKind !== "none" && <button type="button" disabled={busy} className="cloak-btn-secondary shrink-0" onClick={() => void run(async () => { await cloakIpc.opengradientAction("disconnect"); onAnnounce("Disconnected OpenGradient Private"); })}>Disconnect</button>}
                </div>
              </form>
              <div className="flex flex-wrap items-center gap-2 pt-1">
                <button type="button" disabled={busy || !canReachCloud} className="cloak-btn-secondary" onClick={() => void run(async () => { const res = await cloakIpc.opengradientAction<{ authUrl: string; callbackPort: number }>("start_cli_auth"); setNote(`Opened browser sign-in (listening on 127.0.0.1:${res.callbackPort}): ${res.authUrl}`); })}>Sign in via Browser (CLI-Auth)…</button>
                <button type="button" disabled={busy || !canReachCloud} className="cloak-btn-secondary inline-flex items-center gap-1" onClick={() => void run(async () => { const d = await cloakIpc.opengradientAction<{ activeTeeCount: number }>("doctor"); setNote(`Doctor passed: ${formatCount(d.activeTeeCount, "active enclave", "active enclaves")} discovered on TEERegistry.`); })}><RefreshCw aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />Run Doctor</button>
              </div>
            </SubtlePanel>
            <SubtlePanel className="p-3.5 space-y-2">
              <p className="text-[12px] font-medium text-sec">OHTTP Relay URL (allowlisted OpenGradient hosts only)</p>
              <div className="flex flex-wrap gap-2">
                <input type="text" value={relayDraft} onChange={(e) => setRelayDraft(e.target.value)} className="cloak-input font-mono-cloak min-w-[12rem] flex-1" />
                <button type="button" disabled={busy || !relayDraft.trim()} className="cloak-btn-secondary shrink-0" onClick={() => void run(async () => { await cloakIpc.opengradientAction("set_relay_url", { relayUrl: relayDraft.trim() }); setNote("Updated OHTTP relay URL."); })}>Save Relay</button>
              </div>
            </SubtlePanel>
          </div>
        )}

        {tab === "verified" && (
          <div className="space-y-3">
            {!termsAccepted ? (
              <SubtlePanel className="flex flex-wrap items-center justify-between gap-3 p-3.5 text-[12.5px]"><span className="min-w-0 flex-1 text-sec">Accept Beta Wallet Terms in Overview to create or spend from an OpenGradient Base $OPG wallet.</span><button type="button" className="cloak-btn-primary shrink-0" onClick={onOpenOverview}>Review Terms…</button></SubtlePanel>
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
                      : <div className="flex flex-wrap items-center gap-2"><code className="font-mono-cloak text-[11.5px]" title={status.walletAddress}>{shortMiddle(status.walletAddress, 10, 8)}</code><CopyButton label="Copy" ariaLabel="Copy wallet address" value={status.walletAddress} onAnnounce={onAnnounce} /><button type="button" disabled={busy || !canReachCloud} className="cloak-btn-secondary shrink-0" onClick={() => void run(async () => { const s = await cloakIpc.opengradientAction<OgOpgStatus>("opg_status"); setOpg(s); })}>Check Balance</button></div>}
                  </div>
                  {opg && permit2Fmt && (
                    <KvList rows={[
                      { label: "$OPG Balance (Base)", value: `${formatDecimalString(opg.opgBalanceDisplay, 6)} OPG`, mono: true },
                      { label: "Base ETH gas ready", value: opg.hasMinimumGas ? "Ready" : "Low (<0.0002 ETH)", mono: true },
                      {
                        label: "Permit2 Allowance",
                        value: <span title={`Raw allowance: ${opg.permit2AllowanceDisplay} OPG`}>{permit2Fmt.display}</span>,
                        mono: !permit2Fmt.unlimited,
                        actions: permit2Fmt.unlimited ? <CopyButton label="Copy Raw" ariaLabel="Copy raw Permit2 allowance" value={opg.permit2AllowanceDisplay} onAnnounce={onAnnounce} className="cloak-btn-secondary px-2 py-0.5 text-[10.5px]" /> : undefined,
                      },
                    ]} />
                  )}
                  {status?.walletAddress && (
                    <div className="space-y-1 pt-1 border-t border-hairline">
                      <div className="flex flex-wrap items-center gap-2">
                        <span className="text-[12px] text-sec">Bounded Permit2 cap ($OPG):</span>
                        <input type="text" inputMode="decimal" value={capDraft} onChange={(e) => setCapDraft(e.target.value)} aria-invalid={capError !== null} className="cloak-input font-mono-cloak min-w-[6rem] w-28" />
                        <button type="button" disabled={busy || !canReachCloud || capError !== null} className="cloak-btn-secondary shrink-0" onClick={() => void run(async () => { const r = await cloakIpc.opengradientAction<{ txHash: string }>("opg_approve_permit2", { opgCap: capDraft.trim() }); setNote(`Permit2 bounded approval broadcast: ${r.txHash}`); })}>Approve Permit2 Cap</button>
                      </div>
                      {capError && <p role="alert" className="text-[11px] text-err">{capError}</p>}
                    </div>
                  )}
                </SubtlePanel>
                <SubtlePanel className="p-3.5 space-y-2">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="min-w-0 flex-1"><p className="text-[12.5px] font-semibold">On-Chain Settlement Mode (X-SETTLEMENT-TYPE)</p><p className="text-[11.5px] text-sec">Defaults strictly to Private (off-chain proof only). Batch commits hashes only; full plaintext on-chain settlement is permanently omitted.</p></div>
                    <div className="min-w-0 max-w-full">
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
                <button type="button" disabled={busy || !canReachCloud} className="cloak-btn-secondary inline-flex items-center gap-1 shrink-0" onClick={() => void run(async () => { const list = await cloakIpc.opengradientAction<OgTee[]>("list_active_tees"); setTees(list); setTeesShown(PAGE_SIZE); setNote(`Loaded ${formatCount(list.length, "active enclave", "active enclaves")} from TEERegistry.`); })}><RefreshCw aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />Discover Enclaves</button>
              </div>
              <div className="flex flex-wrap gap-2">
                <input type="text" value={pcrDraft} onChange={(e) => setPcrDraft(e.target.value)} placeholder="Optional 0x... 64-hex PCR hash" className="cloak-input font-mono-cloak min-w-[12rem] flex-1" />
                <button type="button" disabled={busy} className="cloak-btn-secondary shrink-0" onClick={() => void run(async () => { await cloakIpc.opengradientAction("set_pcr_pin", { pcrHash: pcrDraft.trim() || null }); setNote(pcrDraft.trim() ? "Saved enclave PCR pin." : "Cleared PCR pin."); })}>Save Pin</button>
              </div>
              {tees.length > 0 && (
                <div className="space-y-2 pt-1">
                  {tees.length > 5 && (
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <input type="search" value={teeQuery} onChange={(e) => { setTeeQuery(e.target.value); setTeesShown(PAGE_SIZE); }} placeholder="Filter enclaves by endpoint, ID, or PCR…" className="cloak-input min-w-[12rem] flex-1" />
                      <span className="text-[11px] text-muted tabular-nums">Showing {formatInt(Math.min(teesShown, filteredTees.length))} of {formatInt(filteredTees.length)}</span>
                    </div>
                  )}
                  {filteredTees.length === 0 ? (
                    <p className="text-[12px] text-muted">No active enclaves match your filter.</p>
                  ) : (
                    <div className="space-y-1.5 max-h-64 overflow-y-auto">
                      {filteredTees.slice(0, teesShown).map((t) => (
                        <div key={t.teeId} className="rounded-[7px] border border-hairline bg-card px-3 py-2 text-[11.5px] space-y-1">
                          <div className="flex items-center justify-between gap-2">
                            <span className="min-w-0 flex-1 font-mono-cloak font-medium truncate" title={t.endpoint}>{t.endpoint}</span>
                            <div className="flex gap-1 shrink-0">{t.hasOhttp && <StatusPill tone="green">OHTTP</StatusPill>}{t.hasTlsPin && <StatusPill tone="green">TLS Pin</StatusPill>}</div>
                          </div>
                          <div className="flex items-center justify-between gap-2">
                            <p className="min-w-0 flex-1 font-mono-cloak text-[10.5px] text-muted truncate" title={`PCR: ${t.pcrHash} · PayTo: ${t.paymentAddress}`}>PCR: {shortMiddle(t.pcrHash, 12, 8)} · PayTo: {shortMiddle(t.paymentAddress, 8, 6)}</p>
                            <CopyButton label="Copy PCR" ariaLabel="Copy PCR hash" value={t.pcrHash} onAnnounce={onAnnounce} className="cloak-btn-secondary px-2 py-0.5 text-[10.5px]" />
                          </div>
                        </div>
                      ))}
                      <ShowMoreFooter shown={Math.min(teesShown, filteredTees.length)} total={filteredTees.length} step={PAGE_SIZE} onMore={() => setTeesShown((n) => n + PAGE_SIZE)} />
                    </div>
                  )}
                </div>
              )}
            </SubtlePanel>
            <SubtlePanel className="p-3.5 space-y-2">
              <p className="text-[12.5px] font-semibold">Recent Locally-Verified RSA-PSS Receipts ({formatInt(receipts.length)})</p>
              {receipts.length === 0 ? <p className="text-[12px] text-muted">No OpenGradient turns completed yet.</p> : (
                <div className="space-y-1.5 max-h-64 overflow-y-auto">
                  {receipts.slice(0, receiptsShown).map((r) => (
                    <div key={r.operationId} className="rounded-[7px] border border-hairline bg-card px-3 py-2 text-[11.5px] space-y-0.5">
                      <div className="flex items-center justify-between gap-2">
                        <span className="min-w-0 flex-1 font-medium truncate" title={`${r.model} (${r.mode})`}>{r.model} ({r.mode})</span>
                        <StatusPill tone={r.verifiedLocally ? "green" : "red"} icon={r.verifiedLocally ? <CheckCircle2 aria-hidden="true" className="h-3 w-3 shrink-0" /> : <Lock aria-hidden="true" className="h-3 w-3 shrink-0" />}>{r.verifiedLocally ? "RSA-PSS Verified" : "Blocked"}</StatusPill>
                      </div>
                      <p className="font-mono-cloak text-[10.5px] text-muted truncate" title={`${r.teeEndpoint}${r.paymentTxHash ? ` · tx ${r.paymentTxHash}` : ""}${r.settlementMode ? ` · ${r.settlementMode}` : ""}`}>{r.teeEndpoint}{r.paymentTxHash ? ` · tx ${shortMiddle(r.paymentTxHash, 8, 6)}` : ""}{r.settlementMode ? ` · ${r.settlementMode}` : ""}</p>
                    </div>
                  ))}
                  <ShowMoreFooter shown={Math.min(receiptsShown, receipts.length)} total={receipts.length} step={PAGE_SIZE} onMore={() => setReceiptsShown((n) => n + PAGE_SIZE)} />
                </div>
              )}
            </SubtlePanel>
          </div>
        )}
      </SectionCard>
    </div>
  );
}
