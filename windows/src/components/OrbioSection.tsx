import { useCallback, useEffect, useMemo, useState } from "react";
import { ArrowUpRight, CheckCircle2, Lock, RefreshCw, ShieldCheck } from "lucide-react";
import type {
  OrbioGatewayModelDto, OrbioInfraToolSpecDto, OrbioPrivateModelDto, OrbioPrivateTextResultDto,
  OrbioSuiteStatusDto, OrbioToolSpecDto, OrbioVerificationReceiptDto, SecurityProfile,
} from "../types/cloak";
import { cloakIpc, plural } from "../lib/ipc";
import { errText, formatInt } from "../lib/format";
import { Modal, SegmentedControl, StatusPill } from "./Controls";
import { AlertBanner, CollapsiblePills, ShowMoreFooter, SubtlePanel, TechnicalErrorBanner, ToggleRow } from "./primitives";
import { InlineTorBanner } from "./NetworkTrafficSigil";

type OrbioSubTab = "incognito" | "gateway" | "tools" | "infra";

const PAGE_STEP = 20;
const MAX_PROMPT_CHARS = 32_000;

const SERVING_PROVIDERS = [
  { id: "phala", label: "Phala · Attested Gateway (E2EE v2)", defaultModel: "deepseek/deepseek-v3.2", note: "Gateway attestation + signed receipt verified locally. keyCustodyAppraised: false." },
  { id: "near", label: "NEAR · Model Enclave (E2EE v3)", defaultModel: "deepseek-ai/DeepSeek-V4.1-Flash-1017", note: "Model-enclave TDX + GPU attestation verified locally. keyCustodyAppraised: false." },
  { id: "orbio-private", label: "Orbio-Private · Pinned Enclave", defaultModel: "orbio/deepseek-v4.1-flash-uncensored", note: "Orbio-operated enclave with pinned compose measurements. keyCustodyAppraised: false." },
] as const;

const USD_FMT = new Intl.NumberFormat(undefined, { style: "currency", currency: "USD" });
function formatBalanceUsd(val: number | null | undefined): string {
  if (val == null) return "Checking…";
  if (!Number.isFinite(val)) return "Unavailable";
  return USD_FMT.format(val);
}

export function OrbioSection({
  profile, orbioTor = false, torRunning = false, torBusy = false, onToggleOrbioTor, onStartTor, onOpenWebsite, onAnnounce,
}: {
  profile: SecurityProfile; orbioTor?: boolean; torRunning?: boolean; torBusy?: boolean;
  onToggleOrbioTor?: (next: boolean) => void; onStartTor?: () => void;
  onOpenWebsite: () => void;
  onAnnounce: (msg: string) => void;
}) {
  const [tab, setTab] = useState<OrbioSubTab>("incognito");
  const [suite, setSuite] = useState<OrbioSuiteStatusDto | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [provider, setProvider] = useState<"phala" | "near" | "orbio-private">("phala");
  const [model, setModel] = useState("deepseek/deepseek-v3.2");
  const [prompt, setPrompt] = useState("");
  const [maxTokens, setMaxTokens] = useState("1024");
  const [privateModels, setPrivateModels] = useState<OrbioPrivateModelDto[]>([]);
  const [gatewayModels, setGatewayModels] = useState<OrbioGatewayModelDto[]>([]);
  const [gatewayQuery, setGatewayQuery] = useState("");
  const [gatewayShown, setGatewayShown] = useState(PAGE_STEP);
  const [tools, setTools] = useState<OrbioToolSpecDto[]>([]);
  const [toolQuery, setToolQuery] = useState("");
  const [toolShown, setToolShown] = useState(PAGE_STEP);
  const [infraTools, setInfraTools] = useState<OrbioInfraToolSpecDto[]>([]);
  const [infraQuery, setInfraQuery] = useState("");
  const [infraShown, setInfraShown] = useState(PAGE_STEP);
  const [receiptsShown, setReceiptsShown] = useState(6);
  const [lastResult, setLastResult] = useState<OrbioPrivateTextResultDto | null>(null);
  const [inspectReceipt, setInspectReceipt] = useState<OrbioVerificationReceiptDto | null>(null);
  const [toolName, setToolName] = useState("web.search");
  const [toolArgs, setToolArgs] = useState('{"query": ""}');
  const [toolPublishConfirmed, setToolPublishConfirmed] = useState(false);
  const [toolOutput, setToolOutput] = useState<string | null>(null);
  const [infraName, setInfraName] = useState("infra.status");
  const [infraArgs, setInfraArgs] = useState("{}");
  const [infraExpiryAccepted, setInfraExpiryAccepted] = useState(false);
  const [infraNonAbortableAccepted, setInfraNonAbortableAccepted] = useState(false);
  const [infraOutput, setInfraOutput] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    try {
      const st = await cloakIpc.orbioAction<OrbioSuiteStatusDto & { lastOauthError?: string }>("status");
      setSuite(st);
      if (st.lastOauthError) setError(st.lastOauthError);
    } catch (e) {
      setError(errText(e));
    }
  }, []);

  useEffect(() => { void refresh(); }, [refresh, profile]);

  const runAction = async <R,>(label: string, action: string, params?: Record<string, unknown>): Promise<R | null> => {
    setBusy(label); setError(null);
    try {
      const res = await cloakIpc.orbioAction<R>(action, params);
      await refresh();
      return res;
    } catch (e) {
      setError(errText(e));
      await refresh();
      return null;
    } finally {
      setBusy(null);
    }
  };

  const conn = suite?.connection;
  const connected = conn?.state === "connected";
  const uncertain = conn?.state === "refreshUncertain";
  const revoked = conn?.state === "revoked";
  const providerMeta = SERVING_PROVIDERS.find((p) => p.id === provider) ?? SERVING_PROVIDERS[0];

  const providerPrivateModels = useMemo(() => privateModels.filter((m) => m.provider === provider), [privateModels, provider]);
  const filteredGateway = useMemo(() => {
    const q = gatewayQuery.trim().toLowerCase();
    return q ? gatewayModels.filter((m) => m.id.toLowerCase().includes(q) || m.name.toLowerCase().includes(q)) : gatewayModels;
  }, [gatewayModels, gatewayQuery]);
  const filteredTools = useMemo(() => {
    const q = toolQuery.trim().toLowerCase();
    return q ? tools.filter((t) => t.name.toLowerCase().includes(q) || t.description.toLowerCase().includes(q)) : tools;
  }, [tools, toolQuery]);
  const filteredInfra = useMemo(() => {
    const q = infraQuery.trim().toLowerCase();
    return q ? infraTools.filter((t) => t.name.toLowerCase().includes(q) || t.description.toLowerCase().includes(q)) : infraTools;
  }, [infraTools, infraQuery]);
  const selectedToolMeta = useMemo(() => tools.find((t) => t.name === toolName), [tools, toolName]);
  const selectedInfraMeta = useMemo(() => infraTools.find((t) => t.name === infraName), [infraTools, infraName]);

  const parsedMaxTokens = maxTokens.trim() === "" ? undefined : Number(maxTokens.trim());
  const maxTokensInvalid = parsedMaxTokens !== undefined && (!Number.isInteger(parsedMaxTokens) || parsedMaxTokens <= 0 || parsedMaxTokens > 262_144);
  const recentReceipts = suite?.recentReceipts ?? [];

  return (
    <section className="cloak-card p-5 space-y-4">
      <div className="flex flex-wrap items-start justify-between gap-2">
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-2">
            <h2 className="text-[15px] font-semibold tracking-tight">Orbio Suite</h2>
            <StatusPill tone={connected ? "green" : (uncertain || revoked) ? "amber" : "neutral"}>
              {connected ? "Connected" : revoked ? "Revoked" : uncertain ? "Reconnect Needed" : "Not Connected"}
            </StatusPill>
          </div>
          <p className="text-[12px] text-sec mt-0.5 [overflow-wrap:anywhere]">
            Optional OAuth 2.1 provider: Attested Private Text, Standard Cloud Gateway, Hosted Tools, and Managed Infra.
          </p>
        </div>
        <button type="button" onClick={onOpenWebsite} title="Open www.orbio.so in browser…" className="inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-[6px] border border-hairline bg-card text-sec hover:text-ink cursor-pointer">
          <ArrowUpRight className="h-3.5 w-3.5" aria-hidden="true" />
        </button>
      </div>

      {(uncertain || revoked) && (
        <AlertBanner tone="warn" title={revoked ? "Orbio session revoked upstream" : "OAuth token refresh outcome uncertain"}>
          <p className="text-[12px] [overflow-wrap:anywhere]">
            {conn?.uncertainReason ?? (revoked ? "Reconnect your Orbio account to issue a fresh OAuth session." : "Reconnect your Orbio account so Cloak does not replay a rotated refresh token.")}
          </p>
        </AlertBanner>
      )}

      <SubtlePanel className="p-3.5 space-y-2.5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="min-w-0 text-[12.5px] space-y-0.5">
            {connected ? (
              <div className="flex flex-wrap items-center gap-x-2 gap-y-0.5 tabular-nums">
                <span className="font-semibold">Balance: {formatBalanceUsd(conn?.keyInfo?.balanceUsd)}</span>
                {conn?.keyInfo?.appFeeBps != null && Number.isFinite(conn.keyInfo.appFeeBps) && conn.keyInfo.appFeeBps > 0 && (
                  <span className="text-muted">· App fee {(conn.keyInfo.appFeeBps / 100).toFixed(2)}%</span>
                )}
              </div>
            ) : (
              <p className="text-sec text-[12px] [overflow-wrap:anywhere]">
                Public PKCE S256 client (<code className="font-mono-cloak break-all">orbio_app_5lT7ZcfV-CrUUIpb8hw2-w</code>). Refresh tokens remain inside Cloak&apos;s sealed store.
              </p>
            )}
          </div>
          <div className="flex flex-wrap items-center gap-1.5">
            {connected ? (
              <>
                <button type="button" disabled={Boolean(busy)} className="cloak-btn-secondary shrink-0 inline-flex items-center gap-1" onClick={() => void runAction("Refreshing balance…", "refresh_key_info")}>
                  <RefreshCw className={`h-3 w-3 shrink-0 ${busy ? "animate-spin" : ""}`} />Refresh
                </button>
                <button type="button" disabled={Boolean(busy)} className="cloak-btn-secondary shrink-0" onClick={() => void runAction("Disconnecting locally…", "disconnect_local").then(() => onAnnounce("Orbio disconnected on this device"))}>Disconnect Locally</button>
                <button type="button" disabled={Boolean(busy)} className="cloak-btn-secondary shrink-0 text-err" onClick={() => void runAction("Revoking upstream…", "revoke_upstream").then(() => onAnnounce("Orbio OAuth access revoked upstream"))}>Revoke Upstream</button>
              </>
            ) : (
              <button type="button" disabled={Boolean(busy) || profile !== "privateCloud"} className="cloak-btn-primary shrink-0" onClick={() => void runAction("Opening Orbio sign-in…", "start_oauth")}>
                {uncertain || revoked ? "Reconnect Orbio…" : "Connect Orbio…"}
              </button>
            )}
          </div>
        </div>

        {connected && (
          <div className="space-y-1.5 text-[11px]">
            <div className="flex flex-wrap items-center gap-1.5">
              <span className="text-muted shrink-0">Scopes:</span>
              {(conn?.grantedScopes ?? []).length === 0
                ? <span className="text-muted">None</span>
                : <CollapsiblePills items={conn?.grantedScopes ?? []} limit={6} pillClassName="max-w-[200px] truncate rounded-full border border-hairline bg-card px-2 py-0.5 font-mono-cloak text-[11px]" />}
            </div>
            <div className="flex flex-wrap items-center gap-1.5">
              {!(conn?.grantedScopes ?? []).includes("tools") && <button type="button" className="cloak-btn-secondary text-[11px] py-0.5 px-2 shrink-0" onClick={() => void runAction("Upgrading scopes…", "start_oauth", { extraScopes: ["tools"] })}>+ Tools</button>}
              {!(conn?.grantedScopes ?? []).includes("social") && <button type="button" className="cloak-btn-secondary text-[11px] py-0.5 px-2 shrink-0" onClick={() => void runAction("Upgrading scopes…", "start_oauth", { extraScopes: ["tools", "social"] })}>+ Social</button>}
              {!(conn?.grantedScopes ?? []).includes("infra") && <button type="button" className="cloak-btn-secondary text-[11px] py-0.5 px-2 shrink-0" onClick={() => void runAction("Upgrading scopes…", "start_oauth", { extraScopes: ["tools", "infra"] })}>+ Infra</button>}
            </div>
          </div>
        )}
        {onToggleOrbioTor && (
          <ToggleRow bordered title="Route Orbio through Tor" description="Off by default (Direct HTTPS). Turn on to route Orbio OAuth, Private Text, Gateway, and tools over Tor." disabled={profile !== "privateCloud"} checked={orbioTor} onChange={onToggleOrbioTor} />
        )}
      </SubtlePanel>

      {onStartTor && profile === "privateCloud" && (orbioTor || (error?.toLowerCase().includes("tor") ?? false)) && (
        <InlineTorBanner message="Orbio Tor routing is enabled, but Tor is currently stopped." running={torRunning} starting={torBusy} onStart={onStartTor} />
      )}
      {busy && <p className="text-[12px] text-sec [overflow-wrap:anywhere]">{busy}</p>}
      <TechnicalErrorBanner error={error} />

      <SegmentedControl<OrbioSubTab>
        ariaLabel="Orbio suite surfaces"
        value={tab}
        onChange={setTab}
        options={[
          { value: "incognito", label: "Private Text" },
          { value: "gateway", label: "Standard Cloud" },
          { value: "tools", label: tools.length > 0 ? `Tools (${formatInt(tools.length)})` : "Tools" },
          { value: "infra", label: infraTools.length > 0 ? `Managed Infra (${formatInt(infraTools.length)})` : "Managed Infra" },
        ]}
      />

      {tab === "incognito" && (
        <div className="space-y-3">
          <div className="flex flex-wrap items-center justify-between gap-2 text-[12px]">
            <span className="text-sec">Zero-network sandboxed worker:</span>
            <StatusPill tone={suite?.incognitoWorkerReady ? "green" : "amber"} icon={suite?.incognitoWorkerReady ? <ShieldCheck className="h-3 w-3" /> : <Lock className="h-3 w-3" />}>
              {suite?.incognitoWorkerReady ? "Ready" : "Runtime missing"}
            </StatusPill>
          </div>
          <div className="grid gap-2 sm:grid-cols-2">
            <select value={provider} onChange={(e) => { const next = e.target.value as "phala" | "near" | "orbio-private"; setProvider(next); setModel(SERVING_PROVIDERS.find((p) => p.id === next)?.defaultModel ?? model); }} className="cloak-input min-w-0 w-full">
              {SERVING_PROVIDERS.map((p) => <option key={p.id} value={p.id}>{p.label}</option>)}
            </select>
            <div className="flex flex-wrap gap-1.5 min-w-0">
              <input value={model} onChange={(e) => setModel(e.target.value)} className="cloak-input min-w-0 flex-1 font-mono-cloak text-[12px]" placeholder="Model ID" />
              <button type="button" disabled={Boolean(busy)} className="cloak-btn-secondary shrink-0" onClick={() => void runAction<OrbioPrivateModelDto[]>("Fetching private models…", "list_private_models").then((m) => { if (m) setPrivateModels(m); })}>Models</button>
              <button type="button" disabled={Boolean(busy) || !connected} className="cloak-btn-secondary shrink-0" onClick={() => void runAction("Verifying attestation…", "doctor", { provider, model }).then((r) => { if (r) onAnnounce(`Orbio doctor verified ${provider}`); })}>Doctor</button>
            </div>
          </div>
          <p className="text-[11.5px] text-sec [overflow-wrap:anywhere]">{providerMeta.note}</p>
          {privateModels.length > 0 && (
            providerPrivateModels.length === 0 ? (
              <p className="text-[11.5px] text-muted">No live private models returned for {provider}. Enter a model ID above or switch providers.</p>
            ) : (
              <select value={model} onChange={(e) => setModel(e.target.value)} className="cloak-input min-w-0 w-full text-[12px]">
                {providerPrivateModels.slice(0, 100).map((m) => <option key={m.id} value={m.id}>{m.id}</option>)}
              </select>
            )
          )}
          <div className="space-y-1">
            <textarea rows={4} maxLength={MAX_PROMPT_CHARS} value={prompt} onChange={(e) => setPrompt(e.target.value)} placeholder="Enter single text prompt for attested encrypted inference…" className="cloak-input w-full text-[12.5px]" />
            <div className="flex justify-end text-[10.5px] text-muted tabular-nums">{formatInt(prompt.length)} / {formatInt(MAX_PROMPT_CHARS)}</div>
          </div>
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span className="text-[11px] text-muted">Single text prompt · no streaming · no tools · zero silent fallback</span>
            <div className="flex flex-wrap items-center gap-2">
              <input value={maxTokens} onChange={(e) => setMaxTokens(e.target.value)} className="cloak-input min-w-[5.5rem] w-24 text-[12px] tabular-nums" aria-label="Max tokens" placeholder="1024" />
              <button type="button" disabled={!connected || !prompt.trim() || maxTokensInvalid || Boolean(busy)} className="cloak-btn-primary shrink-0" onClick={() => void runAction<OrbioPrivateTextResultDto>("Checking evidence → Encrypting → Enclave → Verifying…", "run_private_text", { provider, model, prompt, maxTokens: parsedMaxTokens }).then((r) => { if (r) setLastResult(r); })}>
                Send Private Text
              </button>
            </div>
          </div>
          {maxTokensInvalid && <p role="alert" className="text-[11.5px] text-err">Max tokens must be a positive whole number (up to 262,144).</p>}
          {lastResult && (
            <div className="rounded-[8px] border border-hairline bg-subtle p-3 space-y-2">
              <div className="flex flex-wrap items-center justify-between gap-2 text-[12px]">
                <span className="inline-flex min-w-0 items-center gap-1.5 font-semibold text-ok">
                  <CheckCircle2 className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
                  <span className="[overflow-wrap:anywhere]">Evidence verified · Serving provider: {lastResult.provider}</span>
                </span>
                <button type="button" className="cloak-btn-secondary shrink-0 text-[11px] py-0.5 px-2" onClick={() => setInspectReceipt(lastResult.receipt)}>View verification details</button>
              </div>
              <div className="max-h-64 overflow-y-auto">
                <p className="text-[12.5px] whitespace-pre-wrap [overflow-wrap:anywhere] select-text">{lastResult.text}</p>
              </div>
            </div>
          )}
        </div>
      )}

      {tab === "gateway" && (
        <div className="space-y-3 text-[12px]">
          <p className="text-sec [overflow-wrap:anywhere]">Standard OpenAI (<code className="font-mono-cloak">/api/v1</code>) and Anthropic (<code className="font-mono-cloak">/api/v1/messages</code>) gateway billed to your Orbio balance. Plaintext is visible to Orbio and the serving host (<code className="font-mono-cloak">verificationStatus: none</code>).</p>
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span className="tabular-nums">Loaded: {plural(gatewayModels.length, "model", "models")}</span>
            <button type="button" disabled={Boolean(busy)} className="cloak-btn-secondary shrink-0" onClick={() => void runAction<OrbioGatewayModelDto[]>("Loading gateway models…", "list_gateway_models").then((m) => { if (m) { setGatewayModels(m); setGatewayShown(PAGE_STEP); } })}>Refresh Gateway Catalog</button>
          </div>
          {gatewayModels.length > 0 && (
            <div className="space-y-2">
              <input value={gatewayQuery} onChange={(e) => { setGatewayQuery(e.target.value); setGatewayShown(PAGE_STEP); }} placeholder="Filter models by ID or name…" className="cloak-input w-full text-[12px]" />
              <p className="text-[11px] text-muted tabular-nums">Showing {formatInt(Math.min(gatewayShown, filteredGateway.length))} of {formatInt(filteredGateway.length)}</p>
              {filteredGateway.length === 0 ? (
                <p className="text-[12px] text-muted">No gateway models match &ldquo;{gatewayQuery}&rdquo;.</p>
              ) : (
                <ul className="max-h-56 overflow-y-auto space-y-1">
                  {filteredGateway.slice(0, gatewayShown).map((m) => (
                    <li key={m.id} className="flex items-center justify-between gap-2 rounded border border-hairline bg-card px-2.5 py-1.5 font-mono-cloak text-[11px]">
                      <span title={m.id} className="min-w-0 flex-1 truncate">{m.id}</span>
                      <span className="shrink-0 whitespace-nowrap text-muted">{[m.supportsTools && "tools", m.supportsVision && "vision"].filter(Boolean).join(" · ")}</span>
                    </li>
                  ))}
                </ul>
              )}
              <ShowMoreFooter shown={gatewayShown} total={filteredGateway.length} step={PAGE_STEP} onMore={() => setGatewayShown((n) => n + PAGE_STEP)} />
            </div>
          )}
        </div>
      )}

      {tab === "tools" && (
        <div className="space-y-3 text-[12px]">
          <p className="text-sec [overflow-wrap:anywhere]">External tools run outside the confidential enclave. Publishing tools (<code className="font-mono-cloak">social.post</code>) require the <code className="font-mono-cloak">social</code> scope and explicit confirmation.</p>
          <div className="flex flex-wrap gap-2">
            <input value={toolName} onChange={(e) => setToolName(e.target.value)} className="cloak-input min-w-0 flex-1 font-mono-cloak" placeholder="Tool name" />
            <button type="button" disabled={Boolean(busy)} className="cloak-btn-secondary shrink-0" onClick={() => void runAction<OrbioToolSpecDto[]>("Loading hosted tools…", "list_tools").then((t) => { if (t) { setTools(t); setToolShown(PAGE_STEP); } })}>Load Tools</button>
          </div>
          {tools.length > 0 && (
            <div className="space-y-2">
              <input value={toolQuery} onChange={(e) => { setToolQuery(e.target.value); setToolShown(PAGE_STEP); }} placeholder="Filter hosted tools…" className="cloak-input w-full text-[12px]" />
              <div className="max-h-40 overflow-y-auto space-y-1">
                {filteredTools.slice(0, toolShown).map((t) => (
                  <button key={t.name} type="button" onClick={() => setToolName(t.name)} className={`flex w-full items-center justify-between gap-2 rounded border px-2.5 py-1.5 text-start text-[11.5px] cursor-pointer ${toolName === t.name ? "border-strong bg-hover font-medium" : "border-hairline bg-card"}`}>
                    <span title={t.name} className="min-w-0 flex-1 truncate font-mono-cloak">{t.name}</span>
                    {t.requiresPublishConsent && <StatusPill tone="amber">Publish</StatusPill>}
                  </button>
                ))}
              </div>
              <ShowMoreFooter shown={toolShown} total={filteredTools.length} step={PAGE_STEP} onMore={() => setToolShown((n) => n + PAGE_STEP)} />
              {selectedToolMeta?.description && <p className="text-[11.5px] text-sec [overflow-wrap:anywhere]">{selectedToolMeta.description}</p>}
            </div>
          )}
          <textarea rows={3} value={toolArgs} onChange={(e) => setToolArgs(e.target.value)} className="cloak-input w-full font-mono-cloak text-[11.5px]" />
          <div className="flex flex-wrap items-center justify-between gap-2">
            <label className="inline-flex items-center gap-1.5 text-[11.5px]"><input type="checkbox" checked={toolPublishConfirmed} onChange={(e) => setToolPublishConfirmed(e.target.checked)} />Confirm public social publish</label>
            <button type="button" disabled={!connected || Boolean(busy)} className="cloak-btn-primary shrink-0" onClick={() => { try { const parsed = JSON.parse(toolArgs); void runAction<{ result: unknown }>(`Running ${toolName}…`, "call_tool", { toolName, arguments: parsed, publishConfirmed: toolPublishConfirmed }).then((r) => { if (r) setToolOutput(JSON.stringify(r.result, null, 2)); }); } catch { setError("Tool arguments must be valid JSON."); } }}>Run Tool</button>
          </div>
          {toolOutput && <pre className="max-h-40 overflow-auto rounded border border-hairline bg-card p-2.5 text-[11px] font-mono-cloak whitespace-pre-wrap [overflow-wrap:anywhere]">{toolOutput}</pre>}
        </div>
      )}

      {tab === "infra" && (
        <div className="space-y-3 text-[12px]">
          <p className="text-sec [overflow-wrap:anywhere]">Manage E2B sandboxes, Vercel deploys, Fly.io servers, Supabase DBs, and AgentMail inboxes. Funded mutations persist an idempotency key before dispatch and are never auto-replayed.</p>
          <div className="flex flex-wrap gap-2">
            <input value={infraName} onChange={(e) => setInfraName(e.target.value)} className="cloak-input min-w-0 flex-1 font-mono-cloak" placeholder="Infra tool" />
            <button type="button" disabled={!connected || Boolean(busy)} className="cloak-btn-secondary shrink-0" onClick={() => void runAction<OrbioInfraToolSpecDto[]>("Loading infra tools…", "list_infra_tools").then((t) => { if (t) { setInfraTools(t); setInfraShown(PAGE_STEP); } })}>Load Infra</button>
          </div>
          {infraTools.length > 0 && (
            <div className="space-y-2">
              <input value={infraQuery} onChange={(e) => { setInfraQuery(e.target.value); setInfraShown(PAGE_STEP); }} placeholder="Filter infra operations…" className="cloak-input w-full text-[12px]" />
              <div className="max-h-40 overflow-y-auto space-y-1">
                {filteredInfra.slice(0, infraShown).map((t) => (
                  <button key={t.name} type="button" onClick={() => setInfraName(t.name)} className={`flex w-full items-center justify-between gap-2 rounded border px-2.5 py-1.5 text-start text-[11.5px] cursor-pointer ${infraName === t.name ? "border-strong bg-hover font-medium" : "border-hairline bg-card"}`}>
                    <span title={t.name} className="min-w-0 flex-1 truncate font-mono-cloak">{t.name}</span>
                    <StatusPill tone={t.mutatesRemoteState ? "amber" : "neutral"}>{t.mutatesRemoteState ? "Funded" : "Read-only"}</StatusPill>
                  </button>
                ))}
              </div>
              <ShowMoreFooter shown={infraShown} total={filteredInfra.length} step={PAGE_STEP} onMore={() => setInfraShown((n) => n + PAGE_STEP)} />
              {selectedInfraMeta?.description && <p className="text-[11.5px] text-sec [overflow-wrap:anywhere]">{selectedInfraMeta.description}</p>}
            </div>
          )}
          <textarea rows={3} value={infraArgs} onChange={(e) => setInfraArgs(e.target.value)} className="cloak-input w-full font-mono-cloak text-[11.5px]" />
          <div className="space-y-1 text-[11.5px]">
            <label className="flex items-start gap-1.5"><input type="checkbox" className="mt-0.5 shrink-0" checked={infraExpiryAccepted} onChange={(e) => setInfraExpiryAccepted(e.target.checked)} /><span>I accept funded workspaces may be deleted upon expiry.</span></label>
            <label className="flex items-start gap-1.5"><input type="checkbox" className="mt-0.5 shrink-0" checked={infraNonAbortableAccepted} onChange={(e) => setInfraNonAbortableAccepted(e.target.checked)} /><span>I accept local cancel does not stop remote resources.</span></label>
          </div>
          <div className="flex justify-end">
            <button type="button" disabled={!connected || Boolean(busy)} className="cloak-btn-primary shrink-0" onClick={() => { try { const parsed = JSON.parse(infraArgs); void runAction<{ result: unknown; chargeNotice?: string | null }>(`Running ${infraName}…`, "call_infra", { toolName: infraName, arguments: parsed, expiryDeletionAccepted: infraExpiryAccepted, nonAbortableAccepted: infraNonAbortableAccepted }).then((r) => { if (r) setInfraOutput(JSON.stringify(r.result, null, 2) + (r.chargeNotice ? `\n\n[${r.chargeNotice}]` : "")); }); } catch { setError("Infra arguments must be valid JSON."); } }}>Execute Infra</button>
          </div>
          {infraOutput && <pre className="max-h-40 overflow-auto rounded border border-hairline bg-card p-2.5 text-[11px] font-mono-cloak whitespace-pre-wrap [overflow-wrap:anywhere]">{infraOutput}</pre>}
        </div>
      )}

      {recentReceipts.length > 0 && (
        <SubtlePanel className="p-3.5 space-y-2">
          <p className="text-[12.5px] font-semibold tabular-nums">Recent Verification Receipts ({formatInt(recentReceipts.length)})</p>
          <div className="max-h-56 overflow-y-auto space-y-1.5">
            {recentReceipts.slice(0, receiptsShown).map((r) => (
              <div key={r.operationId} className="flex flex-wrap items-center justify-between gap-2 rounded-[7px] border border-hairline bg-card px-2.5 py-2 text-[11.5px]">
                <div className="min-w-0 flex-1 space-y-0.5">
                  <p title={`${r.servingProvider} · ${r.model}`} className="font-medium truncate">{r.servingProvider} · {r.model}</p>
                  <p className="text-[11px] text-sec [overflow-wrap:anywhere]">
                    {r.outcome === "evidenceVerified"
                      ? `Evidence verified · ${plural(r.attestationChecks.length, "check", "checks")}`
                      : (r.chargeNotice ?? "Unverified / Charge status pending")}
                  </p>
                </div>
                <button type="button" className="cloak-btn-secondary shrink-0 text-[11px] py-0.5 px-2" onClick={() => setInspectReceipt(r)}>Inspect…</button>
              </div>
            ))}
          </div>
          <ShowMoreFooter shown={receiptsShown} total={recentReceipts.length} step={PAGE_STEP} onMore={() => setReceiptsShown((n) => n + PAGE_STEP)} />
        </SubtlePanel>
      )}

      {inspectReceipt && (
        <Modal open title="Orbio Incognito Verification Details" subtitle={`${inspectReceipt.servingProvider} · ${inspectReceipt.model}`} onClose={() => setInspectReceipt(null)}>
          <div className="space-y-2.5 text-[12px] [overflow-wrap:anywhere]">
            <p><strong>Protocol:</strong> {inspectReceipt.protocol}</p>
            <p><strong>Upstream evidence:</strong> <code className="font-mono-cloak break-all">{inspectReceipt.scope.upstreamEvidence}</code></p>
            <p><strong>Key source:</strong> <code className="font-mono-cloak break-all">{inspectReceipt.scope.keySource}</code></p>
            <p><strong>Compose pinned:</strong> {inspectReceipt.scope.composePinned ? "Yes" : "No"}</p>
            <p><strong>Key custody appraised:</strong> {inspectReceipt.scope.keyCustodyAppraised ? "Yes" : "No (false — preserved honestly)"}</p>
            <p><strong>Cost status:</strong> {inspectReceipt.costStatus}{inspectReceipt.chargeNotice ? ` · ${inspectReceipt.chargeNotice}` : ""}</p>
            <p className="text-sec [overflow-wrap:anywhere]">{inspectReceipt.scope.honestyNote}</p>
            {(inspectReceipt.attestationChecks.length > 0 || inspectReceipt.receiptChecks.length > 0) && (
              <pre className="max-h-48 overflow-auto rounded border border-hairline bg-subtle p-2.5 text-[11px] font-mono-cloak whitespace-pre-wrap [overflow-wrap:anywhere]">
                {[...inspectReceipt.attestationChecks, ...inspectReceipt.receiptChecks].join("\n")}
              </pre>
            )}
          </div>
        </Modal>
      )}
    </section>
  );
}
