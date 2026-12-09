import { useCallback, useEffect, useState } from "react";
import { ArrowUpRight, CheckCircle2, Lock, RefreshCw, ShieldCheck } from "lucide-react";
import type {
  OrbioGatewayModelDto, OrbioInfraToolSpecDto, OrbioPrivateModelDto, OrbioPrivateTextResultDto,
  OrbioSuiteStatusDto, OrbioToolSpecDto, OrbioVerificationReceiptDto, SecurityProfile,
} from "../types/cloak";
import { cloakIpc } from "../lib/ipc";
import { errText } from "../lib/format";
import { Modal, SegmentedControl, StatusPill } from "./Controls";
import { AlertBanner, SubtlePanel } from "./primitives";

type OrbioSubTab = "incognito" | "gateway" | "tools" | "infra";

const SERVING_PROVIDERS = [
  { id: "phala", label: "Phala · Attested Gateway (E2EE v2)", defaultModel: "deepseek/deepseek-v3.2", note: "Gateway attestation + signed receipt verified locally. keyCustodyAppraised: false." },
  { id: "near", label: "NEAR · Model Enclave (E2EE v3)", defaultModel: "deepseek-ai/DeepSeek-V4.1-Flash-1017", note: "Model-enclave TDX + GPU attestation verified locally. keyCustodyAppraised: false." },
  { id: "orbio-private", label: "Orbio-Private · Pinned Enclave", defaultModel: "orbio/deepseek-v4.1-flash-uncensored", note: "Orbio-operated enclave with pinned compose measurements. keyCustodyAppraised: false." },
] as const;

export function OrbioSection({
  profile, onOpenWebsite, onAnnounce,
}: {
  profile: SecurityProfile;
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
  const [tools, setTools] = useState<OrbioToolSpecDto[]>([]);
  const [infraTools, setInfraTools] = useState<OrbioInfraToolSpecDto[]>([]);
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

  return (
    <section className="cloak-card p-5 space-y-4">
      <div className="flex flex-wrap items-start justify-between gap-2">
        <div className="min-w-0">
          <div className="flex items-center gap-2">
            <h2 className="text-[15px] font-semibold tracking-tight">Orbio Suite</h2>
            <StatusPill tone={connected ? "green" : (uncertain || revoked) ? "amber" : "neutral"}>
              {connected ? "Connected" : revoked ? "Revoked" : uncertain ? "Reconnect Needed" : "Not Connected"}
            </StatusPill>
          </div>
          <p className="text-[12px] text-sec mt-0.5">
            Optional OAuth 2.1 provider: Attested Private Text (38 models), Standard Cloud Gateway (737 models), Hosted Tools (23), and Managed Infra.
          </p>
        </div>
        <button type="button" onClick={onOpenWebsite} title="Open www.orbio.so in browser…" className="inline-flex h-7 w-7 items-center justify-center rounded-[6px] border border-hairline bg-card text-sec hover:text-ink cursor-pointer">
          <ArrowUpRight className="h-3.5 w-3.5" aria-hidden="true" />
        </button>
      </div>

      {(uncertain || revoked) && (
        <AlertBanner tone="warn" title={revoked ? "Orbio session revoked upstream" : "OAuth token refresh outcome uncertain"}>
          {conn?.uncertainReason ?? (revoked ? "Reconnect your Orbio account to issue a fresh OAuth session." : "Reconnect your Orbio account so Cloak does not replay a rotated refresh token.")}
        </AlertBanner>
      )}

      <SubtlePanel className="p-3.5 space-y-2.5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="text-[12.5px] space-y-0.5">
            {connected ? (
              <div className="flex flex-wrap items-center gap-2 tabular-nums">
                <span className="font-semibold">
                  Balance: {conn?.keyInfo?.balanceUsd != null ? `$${conn.keyInfo.balanceUsd.toFixed(2)}` : "Checking…"}
                </span>
                {conn?.keyInfo?.appFeeBps != null && conn.keyInfo.appFeeBps > 0 && (
                  <span className="text-muted">· App fee {(conn.keyInfo.appFeeBps / 100).toFixed(2)}%</span>
                )}
              </div>
            ) : (
              <p className="text-sec text-[12px]">
                Public PKCE S256 client (<code className="font-mono-cloak">orbio_app_5lT7ZcfV-CrUUIpb8hw2-w</code>). Refresh tokens remain inside Cloak&apos;s sealed store.
              </p>
            )}
          </div>
          <div className="flex flex-wrap items-center gap-1.5">
            {connected ? (
              <>
                <button type="button" disabled={Boolean(busy)} className="cloak-btn-secondary inline-flex items-center gap-1" onClick={() => void runAction("Refreshing balance…", "refresh_key_info")}>
                  <RefreshCw className={`h-3 w-3 ${busy ? "animate-spin" : ""}`} />Refresh
                </button>
                <button type="button" disabled={Boolean(busy)} className="cloak-btn-secondary" onClick={() => void runAction("Disconnecting locally…", "disconnect_local").then(() => onAnnounce("Orbio disconnected on this device"))}>Disconnect Locally</button>
                <button type="button" disabled={Boolean(busy)} className="cloak-btn-secondary text-err" onClick={() => void runAction("Revoking upstream…", "revoke_upstream").then(() => onAnnounce("Orbio OAuth access revoked upstream"))}>Revoke Upstream</button>
              </>
            ) : (
              <button type="button" disabled={Boolean(busy) || profile !== "privateCloud"} className="cloak-btn-primary" onClick={() => void runAction("Opening Orbio sign-in…", "start_oauth")}>
                {uncertain ? "Reconnect Orbio…" : "Connect Orbio…"}
              </button>
            )}
          </div>
        </div>

        {connected && (
          <div className="flex flex-wrap items-center gap-1.5 text-[11px]">
            <span className="text-muted">Scopes:</span>
            {(conn?.grantedScopes ?? []).map((s) => <span key={s} className="rounded-full border border-hairline bg-card px-2 py-0.5 font-mono-cloak">{s}</span>)}
            {!(conn?.grantedScopes ?? []).includes("tools") && <button type="button" className="cloak-btn-secondary text-[11px] py-0.5 px-2" onClick={() => void runAction("Upgrading scopes…", "start_oauth", { extraScopes: ["tools"] })}>+ Tools</button>}
            {!(conn?.grantedScopes ?? []).includes("social") && <button type="button" className="cloak-btn-secondary text-[11px] py-0.5 px-2" onClick={() => void runAction("Upgrading scopes…", "start_oauth", { extraScopes: ["tools", "social"] })}>+ Social</button>}
            {!(conn?.grantedScopes ?? []).includes("infra") && <button type="button" className="cloak-btn-secondary text-[11px] py-0.5 px-2" onClick={() => void runAction("Upgrading scopes…", "start_oauth", { extraScopes: ["tools", "infra"] })}>+ Infra</button>}
          </div>
        )}
      </SubtlePanel>

      {busy && <p className="text-[12px] text-sec">{busy}</p>}
      {error && <p role="alert" className="text-[12px] text-err">{error}</p>}

      <SegmentedControl<OrbioSubTab>
        ariaLabel="Orbio suite surfaces"
        value={tab}
        onChange={setTab}
        options={[
          { value: "incognito", label: "Private Text" },
          { value: "gateway", label: "Standard Cloud" },
          { value: "tools", label: "Tools (23)" },
          { value: "infra", label: "Managed Infra" },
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
            <select value={provider} onChange={(e) => { const next = e.target.value as "phala" | "near" | "orbio-private"; setProvider(next); setModel(SERVING_PROVIDERS.find((p) => p.id === next)?.defaultModel ?? model); }} className="cloak-input">
              {SERVING_PROVIDERS.map((p) => <option key={p.id} value={p.id}>{p.label}</option>)}
            </select>
            <div className="flex gap-1.5">
              <input value={model} onChange={(e) => setModel(e.target.value)} className="cloak-input flex-1 font-mono-cloak text-[12px]" placeholder="Model ID" />
              <button type="button" disabled={Boolean(busy)} className="cloak-btn-secondary" onClick={() => void runAction<OrbioPrivateModelDto[]>("Fetching 38 private models…", "list_private_models").then((m) => { if (m) setPrivateModels(m); })}>Models</button>
              <button type="button" disabled={Boolean(busy) || !connected} className="cloak-btn-secondary" onClick={() => void runAction("Verifying attestation…", "doctor", { provider, model }).then((r) => { if (r) onAnnounce(`Orbio doctor verified ${provider}`); })}>Doctor</button>
            </div>
          </div>
          <p className="text-[11.5px] text-sec">{providerMeta.note}</p>
          {privateModels.length > 0 && (
            <select value={model} onChange={(e) => setModel(e.target.value)} className="cloak-input w-full text-[12px]">
              {privateModels.filter((m) => m.provider === provider).map((m) => <option key={m.id} value={m.id}>{m.name} ({m.id})</option>)}
            </select>
          )}
          <textarea rows={4} value={prompt} onChange={(e) => setPrompt(e.target.value)} placeholder="Enter single text prompt for attested encrypted inference…" className="cloak-input w-full text-[12.5px]" />
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span className="text-[11px] text-muted">Single text prompt · no streaming · no tools · zero silent fallback to Standard Cloud</span>
            <div className="flex items-center gap-2">
              <input value={maxTokens} onChange={(e) => setMaxTokens(e.target.value)} className="cloak-input w-20 text-[12px]" aria-label="Max tokens" />
              <button type="button" disabled={!connected || !prompt.trim() || Boolean(busy)} className="cloak-btn-primary" onClick={() => void runAction<OrbioPrivateTextResultDto>("Checking evidence → Encrypting → Enclave → Verifying…", "run_private_text", { provider, model, prompt, maxTokens: Number(maxTokens) || undefined }).then((r) => { if (r) setLastResult(r); })}>
                Send Private Text
              </button>
            </div>
          </div>
          {lastResult && (
            <div className="rounded-[8px] border border-hairline bg-subtle p-3 space-y-2">
              <div className="flex flex-wrap items-center justify-between gap-2 text-[12px]">
                <span className="inline-flex items-center gap-1.5 font-semibold text-ok"><CheckCircle2 className="h-3.5 w-3.5" />Evidence verified · Serving provider: {lastResult.provider}</span>
                <button type="button" className="cloak-btn-secondary text-[11px] py-0.5 px-2" onClick={() => setInspectReceipt(lastResult.receipt)}>View verification details</button>
              </div>
              <p className="text-[12.5px] whitespace-pre-wrap select-text">{lastResult.text}</p>
            </div>
          )}
        </div>
      )}

      {tab === "gateway" && (
        <div className="space-y-3 text-[12px]">
          <p className="text-sec">Standard OpenAI (<code className="font-mono-cloak">/api/v1</code>) and Anthropic (<code className="font-mono-cloak">/api/v1/messages</code>) gateway billed to your Orbio balance. Plaintext is visible to Orbio and the serving host (<code className="font-mono-cloak">verificationStatus: none</code>).</p>
          <div className="flex items-center justify-between">
            <span>Loaded models: {gatewayModels.length}</span>
            <button type="button" disabled={Boolean(busy)} className="cloak-btn-secondary" onClick={() => void runAction<OrbioGatewayModelDto[]>("Loading 737 gateway models…", "list_gateway_models").then((m) => { if (m) setGatewayModels(m); })}>Refresh Gateway Catalog</button>
          </div>
          {gatewayModels.length > 0 && (
            <ul className="max-h-48 overflow-auto space-y-1">
              {gatewayModels.slice(0, 15).map((m) => (
                <li key={m.id} className="flex items-center justify-between rounded border border-hairline bg-card px-2.5 py-1.5 font-mono-cloak text-[11px]">
                  <span className="truncate">{m.id}</span>
                  <span className="text-muted">{[m.supportsTools && "tools", m.supportsVision && "vision"].filter(Boolean).join(" · ")}</span>
                </li>
              ))}
            </ul>
          )}
        </div>
      )}

      {tab === "tools" && (
        <div className="space-y-3 text-[12px]">
          <p className="text-sec">External tools run outside the confidential enclave. Publishing tools (<code className="font-mono-cloak">social.post</code>) require the <code className="font-mono-cloak">social</code> scope and explicit confirmation.</p>
          <div className="flex gap-2">
            <input value={toolName} onChange={(e) => setToolName(e.target.value)} className="cloak-input flex-1 font-mono-cloak" />
            <button type="button" disabled={Boolean(busy)} className="cloak-btn-secondary" onClick={() => void runAction<OrbioToolSpecDto[]>("Loading 23 tools…", "list_tools").then((t) => { if (t) setTools(t); })}>Load Tools</button>
          </div>
          {tools.length > 0 && (
            <select value={toolName} onChange={(e) => setToolName(e.target.value)} className="cloak-input w-full">
              {tools.map((t) => <option key={t.name} value={t.name}>{t.name} — {t.description}</option>)}
            </select>
          )}
          <textarea rows={3} value={toolArgs} onChange={(e) => setToolArgs(e.target.value)} className="cloak-input w-full font-mono-cloak text-[11.5px]" />
          <div className="flex flex-wrap items-center justify-between gap-2">
            <label className="inline-flex items-center gap-1.5 text-[11.5px]"><input type="checkbox" checked={toolPublishConfirmed} onChange={(e) => setToolPublishConfirmed(e.target.checked)} />Confirm public social publish</label>
            <button type="button" disabled={!connected || Boolean(busy)} className="cloak-btn-primary" onClick={() => { try { const parsed = JSON.parse(toolArgs); void runAction<{ result: unknown }>(`Running ${toolName}…`, "call_tool", { toolName, arguments: parsed, publishConfirmed: toolPublishConfirmed }).then((r) => { if (r) setToolOutput(JSON.stringify(r.result, null, 2)); }); } catch { setError("Tool arguments must be valid JSON."); } }}>Run Tool</button>
          </div>
          {toolOutput && <pre className="max-h-40 overflow-auto rounded border border-hairline bg-card p-2.5 text-[11px] font-mono-cloak">{toolOutput}</pre>}
        </div>
      )}

      {tab === "infra" && (
        <div className="space-y-3 text-[12px]">
          <p className="text-sec">Manage E2B sandboxes, Vercel deploys, Fly.io servers, Supabase DBs, and AgentMail inboxes. Funded mutations persist an idempotency key before dispatch and are never auto-replayed.</p>
          <div className="flex gap-2">
            <input value={infraName} onChange={(e) => setInfraName(e.target.value)} className="cloak-input flex-1 font-mono-cloak" />
            <button type="button" disabled={!connected || Boolean(busy)} className="cloak-btn-secondary" onClick={() => void runAction<OrbioInfraToolSpecDto[]>("Loading infra tools…", "list_infra_tools").then((t) => { if (t) setInfraTools(t); })}>Load Infra</button>
          </div>
          {infraTools.length > 0 && (
            <select value={infraName} onChange={(e) => setInfraName(e.target.value)} className="cloak-input w-full">
              {infraTools.map((t) => <option key={t.name} value={t.name}>{t.name} {t.mutatesRemoteState ? "[funded]" : "[read-only]"}</option>)}
            </select>
          )}
          <textarea rows={3} value={infraArgs} onChange={(e) => setInfraArgs(e.target.value)} className="cloak-input w-full font-mono-cloak text-[11.5px]" />
          <div className="space-y-1 text-[11.5px]">
            <label className="flex items-center gap-1.5"><input type="checkbox" checked={infraExpiryAccepted} onChange={(e) => setInfraExpiryAccepted(e.target.checked)} />I accept funded workspaces may be deleted upon expiry.</label>
            <label className="flex items-center gap-1.5"><input type="checkbox" checked={infraNonAbortableAccepted} onChange={(e) => setInfraNonAbortableAccepted(e.target.checked)} />I accept local cancel does not stop remote resources.</label>
          </div>
          <div className="flex justify-end">
            <button type="button" disabled={!connected || Boolean(busy)} className="cloak-btn-primary" onClick={() => { try { const parsed = JSON.parse(infraArgs); void runAction<{ result: unknown; chargeNotice?: string | null }>(`Running ${infraName}…`, "call_infra", { toolName: infraName, arguments: parsed, expiryDeletionAccepted: infraExpiryAccepted, nonAbortableAccepted: infraNonAbortableAccepted }).then((r) => { if (r) setInfraOutput(JSON.stringify(r.result, null, 2) + (r.chargeNotice ? `\n\n[${r.chargeNotice}]` : "")); }); } catch { setError("Infra arguments must be valid JSON."); } }}>Execute Infra</button>
          </div>
          {infraOutput && <pre className="max-h-40 overflow-auto rounded border border-hairline bg-card p-2.5 text-[11px] font-mono-cloak">{infraOutput}</pre>}
        </div>
      )}

      {inspectReceipt && (
        <Modal open title="Orbio Incognito Verification Details" subtitle={`${inspectReceipt.servingProvider} · ${inspectReceipt.model}`} onClose={() => setInspectReceipt(null)}>
          <div className="space-y-2.5 text-[12px]">
            <p><strong>Protocol:</strong> {inspectReceipt.protocol}</p>
            <p><strong>Upstream evidence:</strong> <code className="font-mono-cloak">{inspectReceipt.scope.upstreamEvidence}</code></p>
            <p><strong>Key source:</strong> <code className="font-mono-cloak">{inspectReceipt.scope.keySource}</code></p>
            <p><strong>Compose pinned:</strong> {inspectReceipt.scope.composePinned ? "Yes" : "No"}</p>
            <p><strong>Key custody appraised:</strong> {inspectReceipt.scope.keyCustodyAppraised ? "Yes" : "No (false — preserved honestly)"}</p>
            <p><strong>Cost status:</strong> {inspectReceipt.costStatus}{inspectReceipt.chargeNotice ? ` · ${inspectReceipt.chargeNotice}` : ""}</p>
            <p className="text-sec">{inspectReceipt.scope.honestyNote}</p>
            {inspectReceipt.attestationChecks.length > 0 && (
              <pre className="max-h-48 overflow-auto rounded border border-hairline bg-subtle p-2.5 text-[11px] font-mono-cloak">
                {[...inspectReceipt.attestationChecks, ...inspectReceipt.receiptChecks].join("\n")}
              </pre>
            )}
          </div>
        </Modal>
      )}
    </section>
  );
}
