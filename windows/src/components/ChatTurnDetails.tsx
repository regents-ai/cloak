import { useCallback, useEffect, useState, type CSSProperties, type ReactNode } from "react";
import { AlertTriangle, CheckCircle2, Circle, Eye, KeyRound, LoaderCircle, RefreshCw, Send, ShieldAlert, ShieldCheck, Sparkles } from "lucide-react";
import { DOOR_ROUTE_META, type CloudCostEstimate, type NearSignature, type PhalaProof, type PhalaReceipt, type ReviewMessage, type SentRequest, type SurplusTurnReceipt } from "../types/cloak";
import { cloakIpc, isTauriRuntime, plural } from "../lib/ipc";
import { formatDateTime, formatDecimalString, formatInt } from "../lib/format";
import type { PendingTurn } from "../lib/chatHistory";
import type { CloudRoute } from "../lib/models";
import { Modal } from "./Controls";
import { AlertBanner, CopyButton, KvList } from "./primitives";

const signatureVerified = (s: NearSignature) => s.state === "modelVerified" || s.state === "gatewayVerified";
const SIG_COPY: Record<NearSignature["state"], [string, string]> = {
  modelVerified: ["Model signature verified", "Cloak verified that the model’s protected server signed this encrypted request and response."],
  gatewayVerified: ["Gateway signature verified", "Cloak verified that the NEAR gateway signed this encrypted request and response."],
  unavailable: ["Signature unavailable", "Cloak could open the encrypted reply but could not verify a separate response signature."],
  invalidBlocked: ["Invalid signature · reply blocked", "The signature did not match this response. Cloak blocked the reply."],
  unavailableBlocked: ["Signature unavailable · reply blocked", "This firewall policy requires a verified NEAR signature. Cloak blocked the reply."],
};
const PRE_SEND_RATES: Record<string, [number, number, string]> = {
  venice: [0.75, 2.5, "Venice account DIEM/USD credits or Base USDC x402"], surplus: [0.15, 0.6, "Surplus isolated Base USDC or Surplus API key"],
  near: [0.6, 2.0, "NEAR AI account credits"], tempo: [0.5, 1.8, "Boundless Tempo USDC.e deposit"], zkapi: [1.0, 3.0, "zkAPI ETH deposit (private one-time key)"],
  orbio_incognito: [0.8, 2.4, "Orbio account credits (Incognito attested private text)"],
  orbio_gateway: [0.8, 2.4, "Orbio account credits (Standard Gateway)"],
  opengradient_private: [0.5, 1.8, "OpenGradient account (Confidential OHTTP · no wallet)"],
  opengradient_verified: [0.5, 1.8, "Isolated Base $OPG wallet (x402 Permit2 · pinned TEE TLS)"],
};
const CONTINUE_DETAILS: Record<CloudRoute, string> = {
  near: "Encrypted to sealed, verified hardware. Uses your NEAR key.", phala: "Checked hardware. Phala promises not to keep your messages. Uses your Phala key.", venice: "Venice promises not to keep your messages. Uses your Venice key.",
  surplus: "Discounted zero-retention routing across 500+ models via isolated Base USDC or Surplus API key.", tempo: "Paid from your Tempo wallet.",
  zkapi: "Each message uses a fresh pass that can't be linked to your deposit or to each other. Sent through Tor.",
  prime_inference: "Prime Inference API key (Prime Hosted vs Gateway labeled separately; local spend cap).",
  openrouter: "OpenRouter API key / PKCE with hard host allowlist and honest ZDR/Safety Retention disclosure.",
  engy: "Engy (SN53) with independent ZDR, region, and unverified TOPLOC proof controls.",
  deepinfra: "Direct DeepInfra serving host with no gateway intermediary.",
  akashml: "Direct AkashML host (transient with up to 30-day error-log exception).",
  chutes: "Chutes (SN64) — standard HTTPS is NOT client-encrypted; Attested E2EE fails closed.",
  orbio_incognito: "Encrypted single-prompt private text verified in a zero-network worker via your Orbio account (keyCustodyAppraised: false).",
  orbio_gateway: "Standard Orbio Cloud Gateway (737 models, streaming/tools/vision — NOT Incognito attested).",
  opengradient_private: "OpenGradient Private — Confidential OHTTP + local RSA-PSS verify (no wallet); commercial upstream providers receive plaintext from the proxy enclave.",
  opengradient_verified: "OpenGradient Verified — Direct Base $OPG x402 with pinned enclave TLS + local RSA-PSS verify (defaults to PRIVATE settlement).",
};

export const signatureBorder = (signature: NearSignature): CSSProperties["border"] => (signatureVerified(signature) ? "2px solid var(--status-blue)" : "2px dashed var(--status-red)");
const kv = (pairs: Array<[string, ReactNode, boolean?]>, mono = false) => <KvList rows={pairs.map(([label, value, show]) => ({ label, value, mono, show }))} />;
const sigPairs = (s: NearSignature): Array<[string, ReactNode]> =>
  s.state === "modelVerified" || s.state === "gatewayVerified" ? [["Completion", s.completion], ["Algorithm", s.algorithm.toUpperCase()], ["Signer key", s.signerKey], ["Request hash", s.requestHash], ["Response hash", s.responseHash]]
  : s.state === "unavailable" && s.completion ? [["Completion", s.completion]] : [];
const Section = ({ title, children }: { title: string; children: ReactNode }) => <section className="space-y-1.5"><h3 className="text-[12px] font-semibold text-sec">{title}</h3><div className="space-y-2 rounded-[9px] bg-subtle border border-hairline px-3 py-2.5">{children}</div></section>;
const SigIcon = ({ s, className }: { s: NearSignature; className: string }) => signatureVerified(s) ? <ShieldCheck aria-hidden="true" className={className} /> : <ShieldAlert aria-hidden="true" className={className} />;

export function SignatureLine({ signature, answer }: { signature: NearSignature; answer?: string }) {
  const [open, setOpen] = useState(false), [full, setFull] = useState(false);
  const close = useCallback(() => { setOpen(false); setFull(false); }, []);
  const color = signatureVerified(signature) ? "text-info" : "text-err", rows = sigPairs(signature), [title, detail] = SIG_COPY[signature.state];
  return (
    <>
      <button type="button" onClick={() => setOpen(true)} className={`inline-flex max-w-full items-center gap-1.5 rounded-[6px] px-1.5 py-0.5 -mx-1.5 text-left text-[11.5px] font-medium [overflow-wrap:anywhere] cursor-pointer transition-colors duration-150 hover:bg-hover ${color}`}><SigIcon s={signature} className="h-3.5 w-3.5 shrink-0" />{title}</button>
      <Modal open={open} title="NEAR response" onClose={close}><div className="space-y-3">
        <div className="flex items-start gap-2"><span className={color}><SigIcon s={signature} className="mt-0.5 h-4 w-4 shrink-0" /></span><div className="min-w-0 space-y-1 [overflow-wrap:anywhere]"><p className="text-[13px] font-semibold">{title}</p><p className="text-[12.5px] text-sec">{detail}</p></div></div>
        {answer !== undefined && (!full ? <button type="button" className="cloak-btn-secondary" onClick={() => setFull(true)}>See full response</button> : <div className="space-y-3"><p className="max-h-56 overflow-y-auto overscroll-contain whitespace-pre-wrap [overflow-wrap:anywhere] rounded-[9px] bg-subtle border border-hairline px-3 py-2.5 text-[12.5px] leading-relaxed select-text">{answer}</p>{rows.length > 0 && kv(rows, true)}</div>)}
      </div></Modal>
    </>
  );
}

export const SentButton = ({ onClick }: { onClick: () => void }) => <button type="button" aria-label="What Cloak sent" title="What Cloak sent" onClick={onClick} className="inline-flex h-6 w-6 shrink-0 items-center justify-center rounded-[6px] cursor-pointer transition-colors duration-150 text-muted hover:bg-active hover:text-ink"><Eye aria-hidden="true" className="h-3.5 w-3.5" /></button>;
export function Elapsed({ since }: { since: number }) {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => { const t = window.setInterval(() => setNow(Date.now()), 1000); return () => window.clearInterval(t); }, []);
  const s = Math.max(0, Math.floor((now - since) / 1000));
  return <span className="tabular-nums text-muted">{Math.floor(s / 60)}:{String(s % 60).padStart(2, "0")}</span>;
}

const PREPARING_DETAIL = "Cloak is preparing the request. Details appear when it starts sending.";
export function PendingTurnRow({ pending, cloakStarted, onShowSent }: { pending: PendingTurn; cloakStarted: number | null; onShowSent: () => void }) {
  const [explaining, setExplaining] = useState(false), local = pending.route === "local", sending = pending.sentRequest !== undefined;
  return (
    <div className="flex min-h-8 items-center gap-2 px-1 text-[12.5px] text-sec">
      <LoaderCircle aria-hidden="true" className="h-3.5 w-3.5 shrink-0 animate-spin" />
      <span role="status" className="relative">{cloakStarted !== null ? "Starting Cloak" : local ? "Answering" : sending ? "Sending" : <><button type="button" title={PREPARING_DETAIL} aria-expanded={explaining} onClick={() => setExplaining((v) => !v)} onBlur={() => setExplaining(false)} className="cursor-pointer rounded-[6px] px-1 -mx-1 transition-colors duration-150 hover:bg-hover">Preparing</button>{explaining && <span className="absolute bottom-full left-0 z-10 mb-1.5 w-[min(16rem,calc(100vw-2rem))] rounded-[9px] bg-card border border-strong shadow-[var(--shadow-float)] px-3 py-2 text-[12px] text-ink">{PREPARING_DETAIL}</span>}</>}</span>
      {cloakStarted !== null ? <Elapsed since={cloakStarted} /> : (local || sending) && <Elapsed since={pending.started} />}{sending && <SentButton onClick={onShowSent} />}
    </div>
  );
}

function RequestSections({ request, sent, earlier = [], costEstimate }: { request: SentRequest; sent: boolean; earlier?: ReviewMessage[]; costEstimate?: CloudCostEstimate | null }) {
  const pre = !sent ? (() => {
    const promptTokens = Math.max(1, Math.ceil((request.message.length + earlier.reduce((s, m) => s + m.content.length, 0)) / 4)), [inM, outM, rail] = PRE_SEND_RATES[request.route] ?? [0, 0, "Local on this PC ($0)"];
    const lo = (promptTokens * inM + 200 * outM) / 1e6, hi = (promptTokens * inM + 1000 * outM) / 1e6, f = (v: number) => (v === 0 ? "$0.00" : v < 1e-4 ? "<$0.0001" : `$${v.toFixed(v < 0.01 ? 4 : 3)}`);
    return { promptTokens, rangeText: lo === 0 && hi === 0 ? "$0.00" : `${f(lo)} – ${f(hi)}`, rail };
  })() : null;
  return (
    <>
      <Section title="Destination">{kv([["Route", `${DOOR_ROUTE_META[request.route].label} · ${request.model}`], ["Transport", request.viaTor ? "Tor" : "Direct HTTPS"], ["Rewriting", request.rewrittenLocally ? "Rewritten locally" : "Original wording"], ["Sent", formatDateTime(request.sentAt, { dateStyle: "medium", timeStyle: "short" }), sent]])}</Section>
      <Section title="Outgoing message"><p dir="auto" className="max-h-48 overflow-y-auto overscroll-contain whitespace-pre-wrap [overflow-wrap:anywhere] text-[12.5px] leading-relaxed select-text">{request.message}</p></Section>
      <Section title="Replacements">
        <p className="text-[12.5px] font-medium">{request.maskedCount === 0 ? "No personal details replaced" : plural(request.maskedCount, "detail replaced", "details replaced")}</p>
        {request.secretsScrubbed > 0 && <p className="text-[12.5px] font-medium">{plural(request.secretsScrubbed, "secret removed", "secrets removed")}</p>}
      </Section>
      <Section title="Included context">
        {kv([["Earlier messages", formatInt(request.earlierMessages)], ["Local notes", request.noteFiles.length ? request.noteFiles.join(", ") : "None"]])}
        {earlier.length > 0 && <details><summary className="cursor-pointer text-[12px] font-medium text-sec">Show messages</summary><ol className="mt-2 max-h-56 space-y-2 overflow-y-auto overscroll-contain">{earlier.map((m, i) => <li key={i} className="space-y-0.5"><p className="text-[11px] font-semibold text-muted">{m.role === "user" ? "Earlier message" : "Earlier reply"}</p><p dir="auto" className="whitespace-pre-wrap [overflow-wrap:anywhere] rounded-[6px] bg-card border border-hairline px-2 py-1.5 text-[12px] leading-relaxed select-text">{m.content}</p></li>)}</ol></details>}
      </Section>
      <Section title="Spending">
        {kv([["Payment", request.spendingMethod], ["Details", request.spendingDetail], ["Est. tokens", costEstimate ? `~${costEstimate.approxInputTokens.toLocaleString()} in · ${costEstimate.typicalReplyMinTokens.toLocaleString()}–${costEstimate.typicalReplyMaxTokens.toLocaleString()} out` : `~${pre?.promptTokens.toLocaleString()} prompt tokens`, Boolean(costEstimate || pre)], [costEstimate ? "Est. cost" : "Est. compute", costEstimate ? `${costEstimate.displayRange} (${costEstimate.fundingSourceLabel})` : `${pre?.rangeText} (${pre?.rail})`, Boolean(costEstimate || pre)]])}
        {costEstimate?.isCapacityWarning && costEstimate.availableCapacityNote && <AlertBanner tone="warn" role="alert" className="px-2.5 py-2 text-[11.5px]"><span>{costEstimate.availableCapacityNote}</span></AlertBanner>}
        {(costEstimate || pre) && <p className="text-[11px] text-muted">Pre-send estimate computed on this PC with zero network calls; actual billing depends on provider token counts and reply length.</p>}
      </Section>
    </>
  );
}

export const ReviewDialog = ({ review, stale, busy, onRefresh, onSend, onClose }: { review: { request: SentRequest; earlier: ReviewMessage[]; costEstimate?: CloudCostEstimate | null } | null; stale: boolean; busy: boolean; onRefresh: () => void; onSend: () => void; onClose: () => void }) => (
  <Modal open={review !== null} title="Review" subtitle={review?.request.destination} onClose={onClose} maxWidth="max-w-xl">
    {review && <div className="space-y-3">
      {stale && <AlertBanner tone="warn" role="status" icon={<RefreshCw aria-hidden="true" className="h-3.5 w-3.5" />} title="Request updated"><p className="text-sec">The text, route, or context changed after preview. Review the updated request before sending.</p></AlertBanner>}
      <RequestSections request={review.request} sent={false} earlier={review.earlier} costEstimate={review.costEstimate} />
      <div className="sticky bottom-0 -mx-5 -mb-5 flex items-center gap-2 bg-card border-t border-hairline px-5 py-3"><button type="button" className="cloak-btn-secondary" onClick={onClose}>Cancel</button><button type="button" className="cloak-btn-secondary" disabled={busy} onClick={onRefresh}>Refresh</button><button type="button" className="cloak-btn-primary ml-auto inline-flex items-center gap-1.5" disabled={busy} onClick={onSend}><Send aria-hidden="true" className="h-3.5 w-3.5" />Send</button></div>
    </div>}
  </Modal>
);

export function SurplusReceiptLine({ receipt, onAnnounce }: { receipt: SurplusTurnReceipt; onAnnounce?: (msg: string) => void }) {
  const report = `=== Regents Cloak · Surplus Model Mismatch Report (Secret-Free) ===\nRequested model: ${receipt.requestedModel ?? "unknown"}\nActual model:    ${receipt.actualModel ?? "unknown"}\nProvider:        ${receipt.provider ?? "unknown"}\nProvider family: ${receipt.providerFamily ?? "n/a"}\nPayment scheme:  ${receipt.paymentScheme ?? "api_key"}\nRequest ID:      ${receipt.requestId ?? "n/a"}\nCost USD:        ${receipt.costUsd ?? "n/a"}\nNote: Contains zero prompts, replies, API keys, or private keys.`;
  return (
    <div className={`flex flex-wrap items-center justify-between gap-2 rounded-[7px] px-2.5 py-1.5 text-[11.5px] [overflow-wrap:anywhere] ${receipt.modelMismatch ? "cloak-tone-warn text-warn" : "bg-subtle border border-hairline text-sec"}`}>
      <span className="inline-flex min-w-0 flex-wrap items-center gap-1.5 [overflow-wrap:anywhere]">
        {receipt.modelMismatch ? <AlertTriangle aria-hidden="true" className="h-3.5 w-3.5 shrink-0" /> : <Sparkles aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-info" />}
        <span className="font-medium text-ink">Served by {receipt.provider ?? "Surplus"}</span>
        {receipt.costUsd !== null && <span className="tabular-nums">· ${formatDecimalString(receipt.costUsd, 4)}</span>}
        {receipt.discountPct !== null && Number.isFinite(receipt.discountPct) && receipt.discountPct > 0 && <span className="font-semibold text-ok">· {Math.round(receipt.discountPct)}% saved</span>}
        {receipt.modelMismatch && <span>· Model mismatch ({receipt.actualModel ?? "different model"} instead of {receipt.requestedModel ?? "requested model"})</span>}
      </span>
      {receipt.modelMismatch && <CopyButton value={report} label="Copy mismatch report" announceMsg="Copied secret-free Surplus mismatch report." onAnnounce={onAnnounce} className="cloak-btn-secondary py-0.5 text-[11px]" />}
    </div>
  );
}

const shortId = (s: string) => (s.length > 14 ? `${s.slice(0, 14)}…` : s);
export function SentDialog({ request, signature, surplusReceipt, phalaReceipt, phalaProof, restoredCount, waiting, onClose }: { request: SentRequest | undefined; signature: NearSignature | undefined; surplusReceipt?: SurplusTurnReceipt | null; phalaReceipt?: PhalaReceipt | null; phalaProof?: PhalaProof | null; restoredCount?: number; waiting: boolean; onClose: () => void }) {
  const [saved, setSaved] = useState<string | null>(null);
  const exportReceipt = async () => { if (!request) return; try { const d = await cloakIpc.exportChatReceipt(request, signature ?? null, restoredCount ?? null); if (d !== null) setSaved(`Saved (${d}…)`); } catch { setSaved("Export failed"); } };
  return (
    <Modal open={request !== undefined} title="Sent" subtitle={request?.destination} onClose={onClose} maxWidth="max-w-xl">
      {request && <div className="space-y-4">
        <RequestSections request={request} sent />
        {request.route === "near" && <Section title="Response signature">{signature ? <><p className={`flex items-center gap-1.5 text-[12.5px] font-semibold ${signatureVerified(signature) ? "text-info" : "text-err"}`}><SigIcon s={signature} className="h-3.5 w-3.5 shrink-0" />{SIG_COPY[signature.state][0]}</p>{sigPairs(signature).length > 0 && kv(sigPairs(signature), true)}</> : <p className="text-[12.5px] text-sec">{waiting ? "Waiting" : "None"}</p>}</Section>}
        {request.route === "phala" && <Section title="Receipt">{phalaReceipt ? kv([["ID", phalaReceipt.id], ["Time", formatDateTime(phalaReceipt.servedAt * 1000, { dateStyle: "medium", timeStyle: "medium" })], ["Hosts", [...new Set(phalaReceipt.upstream.map((u) => u.host))].join(", "), phalaReceipt.upstream.length > 0]], true) : <p className="text-[12.5px] text-sec">{waiting ? "Waiting" : "None"}</p>}</Section>}
        {request.route === "phala" && phalaProof && <Section title="Proof">{kv([["Code", phalaProof.repoCommit.slice(0, 7)], ["App", shortId(phalaProof.appId)]], true)}</Section>}
        {request.route === "surplus" && surplusReceipt && <Section title="Surplus routing receipt">{kv([["Provider", surplusReceipt.provider ?? "Surplus"], ["Requested", surplusReceipt.requestedModel ?? request.model], ["Served", surplusReceipt.actualModel ?? surplusReceipt.requestedModel ?? request.model], ["Payment", surplusReceipt.paymentScheme ?? "api_key"], ["Cost", `$${formatDecimalString(surplusReceipt.costUsd, 4)}`, surplusReceipt.costUsd !== null], ["Savings", `${Math.round(surplusReceipt.discountPct ?? 0)}% vs list price`, surplusReceipt.discountPct !== null], ["Request ID", surplusReceipt.requestId, Boolean(surplusReceipt.requestId)], ["Routing time", `${formatInt(surplusReceipt.routingDecisionMs ?? 0)} ms`, surplusReceipt.routingDecisionMs !== null]], true)}</Section>}
        <div className="flex items-center gap-3 pt-3 border-t border-hairline"><button type="button" className="cloak-btn-secondary" disabled={!isTauriRuntime()} onClick={() => void exportReceipt()}>Export Receipt…</button>{saved && <span className="min-w-0 truncate text-[12px] text-sec">{saved}</span>}<button type="button" className="cloak-btn-primary ml-auto" onClick={onClose}>Done</button></div>
      </div>}
    </Modal>
  );
}

export interface ContinueOption { route: CloudRoute; model: string; }
export interface ContinueSource { chatId: string; title: string; question: string; answer: string; earlierTurns: boolean; attachments: boolean; }
export const ContinueDialog = ({ source, options, nearKey, onAddNearKey, onContinue, onClose }: { source: ContinueSource | null; options: ContinueOption[]; nearKey: boolean; onAddNearKey: () => void; onContinue: (option: ContinueOption, text: string) => void; onClose: () => void }) => (
  <Modal open={source !== null} title="Cloud model" onClose={onClose} maxWidth="max-w-xl">{source && <ContinueForm source={source} options={options} nearKey={nearKey} onAddNearKey={onAddNearKey} onContinue={onContinue} onClose={onClose} />}</Modal>
);

function ContinueForm({ source, options, nearKey, onAddNearKey, onContinue, onClose }: { source: ContinueSource; options: ContinueOption[]; nearKey: boolean; onAddNearKey: () => void; onContinue: (option: ContinueOption, text: string) => void; onClose: () => void }) {
  const [picked, setPicked] = useState<CloudRoute | null>(null), [question, setQuestion] = useState(source.question), [withAnswer, setWithAnswer] = useState(false);
  const chosen = options.find((o) => o.route === picked) ?? options[0], notCopied = ["local notes", ...(source.earlierTurns ? ["earlier local turns"] : []), ...(source.attachments ? ["local attachments"] : [])];
  const excerpt = withAnswer ? source.answer.trim() : "", composed = excerpt ? `${question.trim()}\n\nFor comparison, here is an earlier draft answer I want you to improve or check:\n${excerpt}` : question.trim();
  return (
    <div className="space-y-4">
      <Section title="Destination">
        <div role="radiogroup" aria-label="Destination" className="space-y-1.5">
          {options.map((o) => { const sel = o === chosen; return (
            <button key={o.route} type="button" role="radio" aria-checked={sel} onClick={() => setPicked(o.route)} className={`flex w-full items-start gap-2 rounded-[8px] px-2.5 py-2 text-left cursor-pointer transition-colors duration-150 hover:bg-hover ${sel ? "bg-[color-mix(in_srgb,var(--status-blue)_10%,transparent)]" : "bg-card"}`}>
              {sel ? <CheckCircle2 aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0 text-info" /> : <Circle aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0 text-muted" />}
              <span className="min-w-0 space-y-0.5"><span className={`block text-[12.5px] break-words ${sel ? "font-semibold" : "font-medium"}`}>{DOOR_ROUTE_META[o.route].label}{o.model && ` · ${o.model}`}</span><span className="block text-[11.5px] text-sec">{CONTINUE_DETAILS[o.route]}</span></span>
            </button>
          ); })}
          {!nearKey && options.some((o) => o.route === "near") && <div className={`flex flex-wrap items-center gap-2 pt-1 text-[12px] text-sec ${chosen?.route === "near" ? "" : "invisible"}`}><KeyRound aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-warn" /><span className="min-w-0 flex-1">Add your NEAR API key in Private Cloud before sending.</span><button type="button" className="cloak-btn-secondary text-[11.5px]" onClick={onAddNearKey}>Add NEAR Key…</button></div>}
        </div>
      </Section>
      <Section title="Message">
        <label htmlFor="continue-question" className="sr-only">Message</label><textarea id="continue-question" rows={4} value={question} onChange={(e) => setQuestion(e.target.value)} className="cloak-input w-full resize-none" />
        {source.answer.trim() && <label className="inline-flex items-center gap-2 text-[12px] cursor-pointer"><input type="checkbox" checked={withAnswer} onChange={(e) => setWithAnswer(e.target.checked)} /><span>Include answer</span></label>}
        <div className="space-y-1 text-[12px] text-sec"><p>Your original local chat stays strictly on this PC.</p><p>Not copied: {notCopied.join(", ")}.</p></div>
      </Section>
      <div className="flex items-center gap-2 pt-3 border-t border-hairline"><button type="button" className="cloak-btn-secondary" onClick={onClose}>Cancel</button><button type="button" className="cloak-btn-primary ml-auto inline-flex items-center gap-1.5" disabled={!chosen || !question.trim()} onClick={() => chosen && onContinue(chosen, composed)}><Eye aria-hidden="true" className="h-3.5 w-3.5" />Review…</button></div>
    </div>
  );
}
