import { useCallback, useEffect, useState, type CSSProperties, type ReactNode } from "react";
import { AlertTriangle, Eye, KeyRound, LoaderCircle, RefreshCw, Send, ShieldAlert, ShieldCheck, Sparkles } from "lucide-react";
import { DOOR_ROUTE_META, type CloudCostEstimate, type NearSignature, type PhalaProof, type PhalaReceipt, type ReviewMessage, type SentRequest, type SpendPolicyDto, type SpendSnapshot, type SurplusTurnReceipt } from "../types/cloak";
import { cloakIpc, isTauriRuntime, plural } from "../lib/ipc";
import { formatDateTime, formatDecimalString, formatInt } from "../lib/format";
import { usePolling } from "../lib/hooks";
import { humanizeSlug } from "../lib/uiHelpers";
import type { Chat, PendingTurn } from "../lib/chatHistory";
import type { CloudRoute } from "../lib/models";
import { ChoicePills, Modal } from "./Controls";
import { AlertBanner, CopyButton, KvList, LabeledBox } from "./primitives";

const signatureVerified = (s: NearSignature) => s.state === "modelVerified" || s.state === "gatewayVerified";
const SIG_COPY: Record<NearSignature["state"], [string, string]> = {
  modelVerified: ["Model signature verified", "Cloak verified that the model’s protected server signed this encrypted request and response."],
  gatewayVerified: ["Gateway signature verified", "Cloak verified that the NEAR gateway signed this encrypted request and response."],
  unavailable: ["Signature unavailable", "Cloak could open the encrypted reply but could not verify a separate response signature."],
  invalidBlocked: ["Invalid signature · reply blocked", "The signature did not match this response. Cloak blocked the reply."],
  unavailableBlocked: ["Signature unavailable · reply blocked", "This firewall policy requires a verified NEAR signature. Cloak blocked the reply."],
};
const PRE_SEND_RATES: Record<string, [number, number, string]> = {
  venice: [0.75, 2.5, "Venice account DIEM/USD credits or Base USDC wallet"], surplus: [0.15, 0.6, "Surplus isolated Base USDC or Surplus API key"],
  near: [0.6, 2.0, "NEAR AI account credits"], tempo: [0.5, 1.8, "Boundless Tempo USDC.e deposit"], zkapi: [1.0, 3.0, "Anonymous Cloud ETH deposit (one-time pass)"],
  orbio_incognito: [0.8, 2.4, "Orbio account credits (verified private text)"],
  orbio_gateway: [0.8, 2.4, "Orbio account credits (Standard Cloud)"],
  opengradient_private: [0.5, 1.8, "OpenGradient account (no wallet)"],
  opengradient_verified: [0.5, 1.8, "OpenGradient Base $OPG wallet"],
  blackthorn: [0.5, 1.5, "Arcium Blackthorn portal credits (GPU-only CC + 3-party MPC)"],
};
const CONTINUE_DETAILS: Record<CloudRoute, string> = {
  near: "Encrypted to sealed, verified hardware. Uses your NEAR key.",
  phala: "Verified hardware. Phala promises not to keep your messages. Uses your Phala key.",
  blackthorn:
    "Sealed locally to NVIDIA H100/B300 GPU memory via your local Blackthorn bridge " +
    "(3-party Arcium MPC, no CPU TEE).",
  pearl: "Prepaid USD cloud inference (Global or Enterprise EU residency; Store prompts verified in Pearl dashboard).",
  venice: "No-logging provider. Uses your Venice key or Base USDC wallet.",
  surplus: "Discounted no-logging routing across 500+ models via Base USDC or Surplus API key.",
  tempo: "Paid from your Boundless wallet.",
  boundless_x402: DOOR_ROUTE_META.boundless_x402.label, boundlessX402: DOOR_ROUTE_META.boundlessX402.label,
  boundless_key: DOOR_ROUTE_META.boundless_key.label, boundlessKey: DOOR_ROUTE_META.boundlessKey.label,
  zkapi: "Each message uses a fresh pass that can't be linked to your deposit or to each other. Sent over Tor.",
  prime_inference: "Prime Inference API key (hosted vs gateway models labeled separately; local spend cap).",
  openrouter: "OpenRouter API key with strict provider allowlist and clear retention disclosures.",
  engy: "Engy with independent no-logging, region, and verification controls.",
  deepinfra: "Direct DeepInfra server with no gateway middleman.",
  akashml: "Direct AkashML server (temporary processing with up to 30-day error-log exception).",
  malibu: "Malibu Client — Apple Silicon inference pool with your API key (1M free tokens/day; hosts see plaintext, no compute proofs).",
  gray: "MegaETH Gray.ai — Intel TDX gateway strips identity/IP; serving hosts see plaintext. Verify x-receipt-id with gray-lane-verify.",
  antseed: "Antseed P2P Buyer — local loopback proxy (127.0.0.1:8377) paid from your Base USDC buyer deposit; serving peers read prompt plaintext.",
  chutes: "Chutes — standard HTTPS is not end-to-end encrypted; encrypted mode is currently blocked.",
  orbio_incognito: "Encrypted single-prompt private text verified offline via your Orbio account (key custody not independently verified).",
  orbio_gateway: "Standard Orbio cloud models (streaming, tools, and vision — not privately verified).",
  opengradient_private: "OpenGradient Account/Key — verified proxy with local signature checks (no wallet); upstream providers receive plaintext.",
  opengradient_verified: "OpenGradient ($OPG) — pay per message with Base $OPG and local signature checks (defaults to private settlement).",
};
const formatPaymentScheme = (scheme: string | null | undefined) => humanizeSlug(scheme, { api_key: "API key" }, "API key");

export const signatureBorder = (signature: NearSignature): CSSProperties["border"] => (signatureVerified(signature) ? "2px solid var(--status-blue)" : "2px dashed var(--status-red)");
const kv = (pairs: Array<[string, ReactNode, boolean?]>, mono = false) => <KvList rows={pairs.map(([label, value, show]) => ({ label, value, mono, show }))} />;
const sigPairs = (s: NearSignature): Array<[string, ReactNode]> =>
  s.state === "modelVerified" || s.state === "gatewayVerified" ? [["Completion", s.completion], ["Algorithm", s.algorithm.toUpperCase()], ["Signer key", s.signerKey], ["Request hash", s.requestHash], ["Response hash", s.responseHash]]
  : s.state === "unavailable" && s.completion ? [["Completion", s.completion]] : [];
const SigIcon = ({ s, className }: { s: NearSignature; className: string }) => signatureVerified(s) ? <ShieldCheck aria-hidden="true" className={className} /> : <ShieldAlert aria-hidden="true" className={className} />;

const NEAR_SCOPE_NOTE =
  "Proves the attested enclave server, Ed25519 key, and request/response hashes — not model weights or host non-retention.";

export function SignatureLine({
  signature,
  attestationSummary,
  answer,
}: {
  signature: NearSignature;
  attestationSummary?: string | null;
  answer?: string;
}) {
  const [open, setOpen] = useState(false);
  const [full, setFull] = useState(false);
  const close = useCallback(() => {
    setOpen(false);
    setFull(false);
  }, []);
  const color = signatureVerified(signature) ? "text-info" : "text-err";
  const rows = sigPairs(signature);
  const [rawTitle, detail] = SIG_COPY[signature.state];
  const title = signature.state === "modelVerified" && attestationSummary
    ? "Verified · Intel TDX + GPU + Ed25519"
    : signature.state === "gatewayVerified" ? "Gateway signed · Ed25519" : rawTitle;
  return (
    <>
      <button
        type="button"
        onClick={() => setOpen(true)}
        className={
          `inline-flex max-w-full items-center gap-1.5 rounded-[6px] px-1.5 py-0.5 -mx-1.5 `
          + `text-left text-[11.5px] font-medium [overflow-wrap:anywhere] cursor-pointer `
          + `transition-colors duration-150 hover:bg-hover ${color}`
        }
      >
        <SigIcon s={signature} className="h-3.5 w-3.5 shrink-0" />
        {title}
      </button>
      <Modal open={open} title="NEAR Attestation & Signature Proof" onClose={close}>
        <div className="space-y-3">
          <div className="flex items-start gap-2">
            <span className={color}><SigIcon s={signature} className="mt-0.5 h-4 w-4 shrink-0" /></span>
            <div className="min-w-0 space-y-1 [overflow-wrap:anywhere]">
              <p className="text-[13px] font-semibold">{title}</p>
              <p className="text-[12.5px] text-sec">{detail}</p>
              <p className="text-[11.5px] text-muted">{NEAR_SCOPE_NOTE}</p>
            </div>
          </div>
          {attestationSummary && (
            <LabeledBox label="Hardware Attestation">
              <p className="text-[12px] font-medium [overflow-wrap:anywhere]">{attestationSummary}</p>
            </LabeledBox>
          )}
          {rows.length > 0 && <LabeledBox label="Response Signature">{kv(rows, true)}</LabeledBox>}
          {answer !== undefined && (
            !full ? (
              <button type="button" className="cloak-btn-secondary" onClick={() => setFull(true)}>
                See full response
              </button>
            ) : (
              <p className="max-h-56 overflow-y-auto overscroll-contain whitespace-pre-wrap [overflow-wrap:anywhere] rounded-[9px] bg-subtle border border-hairline px-3 py-2.5 text-[12.5px] leading-relaxed select-text">
                {answer}
              </p>
            )
          )}
        </div>
      </Modal>
    </>
  );
}

export const SentButton = ({ onClick }: { onClick: () => void }) => <button type="button" aria-label="What Cloak sent" title="What Cloak sent" onClick={onClick} className="inline-flex h-6 w-6 shrink-0 items-center justify-center rounded-[6px] cursor-pointer transition-colors duration-150 text-muted hover:bg-active hover:text-ink"><Eye aria-hidden="true" className="h-3.5 w-3.5" /></button>;
export function Elapsed({ since }: { since: number }) {
  const [now, setNow] = useState(() => Date.now());
  usePolling(true, 1000, () => setNow(Date.now()));
  const s = Math.max(0, Math.floor((now - since) / 1000));
  return <span className="tabular-nums text-muted">{Math.floor(s / 60)}:{String(s % 60).padStart(2, "0")}</span>;
}

const PREPARING_DETAIL = "Cloak is preparing the request. Details appear when it starts sending.";
export function PendingTurnRow({
  pending,
  cloakStarted,
  requireNearSignature = false,
  onShowSent,
}: {
  pending: PendingTurn;
  cloakStarted: number | null;
  requireNearSignature?: boolean;
  onShowSent: () => void;
}) {
  const [explaining, setExplaining] = useState(false);
  const local = pending.route === "local";
  const sending = pending.sentRequest !== undefined;
  const sendingLabel = pending.route === "near" && requireNearSignature
    ? "Verifying Ed25519 signature before display"
    : "Sending";
  return (
    <div className="flex min-h-8 items-center gap-2 px-1 text-[12.5px] text-sec">
      <LoaderCircle aria-hidden="true" className="h-3.5 w-3.5 shrink-0 animate-spin" />
      <span role="status" className="relative">
        {cloakStarted !== null ? "Starting Cloak" : local ? "Answering" : sending ? sendingLabel : (
          <>
            <button
              type="button"
              title={PREPARING_DETAIL}
              aria-expanded={explaining}
              onClick={() => setExplaining((v) => !v)}
              onBlur={() => setExplaining(false)}
              className="cursor-pointer rounded-[6px] px-1 -mx-1 transition-colors duration-150 hover:bg-hover"
            >
              Preparing
            </button>
            {explaining && (
              <span className="absolute bottom-full left-0 z-10 mb-1.5 w-[min(16rem,calc(100vw-2rem))] rounded-[9px] bg-card border border-strong shadow-[var(--shadow-float)] px-3 py-2 text-[12px] text-ink">
                {PREPARING_DETAIL}
              </span>
            )}
          </>
        )}
      </span>
      {cloakStarted !== null ? <Elapsed since={cloakStarted} /> : (local || sending) && <Elapsed since={pending.started} />}
      {sending && <SentButton onClick={onShowSent} />}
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
      <LabeledBox label="Destination">{kv([["Route", `${DOOR_ROUTE_META[request.route].label} · ${request.model}`], ["Transport", request.viaTor ? "Tor" : "Direct HTTPS"], ["Rewriting", request.rewrittenLocally ? "Rewritten locally" : "Original wording"], ["Sent", formatDateTime(request.sentAt, { dateStyle: "medium", timeStyle: "short" }), sent]])}</LabeledBox>
      <LabeledBox label="Outgoing message"><p dir="auto" className="max-h-48 overflow-y-auto overscroll-contain whitespace-pre-wrap [unicode-bidi:plaintext] [overflow-wrap:anywhere] text-[12.5px] leading-relaxed select-text">{request.message}</p></LabeledBox>
      <LabeledBox label="Replacements">
        <p className="text-[12.5px] font-medium">{request.maskedCount === 0 ? "No personal details replaced" : plural(request.maskedCount, "detail replaced", "details replaced")}</p>
        {request.secretsScrubbed > 0 && <p className="text-[12.5px] font-medium">{plural(request.secretsScrubbed, "secret removed", "secrets removed")}</p>}
      </LabeledBox>
      <LabeledBox label="Included context">
        {kv([["Earlier messages", formatInt(request.earlierMessages)], ["Local notes", request.noteFiles.length ? request.noteFiles.join(", ") : "None"]])}
        {earlier.length > 0 && <details><summary className="block w-full cursor-pointer text-[12px] font-medium text-sec">Show messages</summary><ol className="mt-2 max-h-56 space-y-2 overflow-y-auto overscroll-contain">{earlier.map((m, i) => <li key={i} className="space-y-0.5"><p className="text-[11px] font-semibold text-muted">{m.role === "user" ? "Earlier message" : "Earlier reply"}</p><p dir="auto" className="whitespace-pre-wrap [overflow-wrap:anywhere] rounded-[6px] bg-card border border-hairline px-2 py-1.5 text-[12px] leading-relaxed select-text">{m.content}</p></li>)}</ol></details>}
      </LabeledBox>
      <LabeledBox label="Spending">
        {kv([["Payment", request.spendingMethod], ["Details", request.spendingDetail], ["Est. tokens", costEstimate ? `~${costEstimate.approxInputTokens.toLocaleString()} in · ${costEstimate.typicalReplyMinTokens.toLocaleString()}–${costEstimate.typicalReplyMaxTokens.toLocaleString()} out` : `~${pre?.promptTokens.toLocaleString()} prompt tokens`, Boolean(costEstimate || pre)], [costEstimate ? "Est. cost" : "Est. compute", costEstimate ? `${costEstimate.displayRange} (${costEstimate.fundingSourceLabel})` : `${pre?.rangeText} (${pre?.rail})`, Boolean(costEstimate || pre)]])}
        {costEstimate?.isCapacityWarning && costEstimate.availableCapacityNote && <AlertBanner tone="warn" role="alert" className="px-2.5 py-2 text-[11.5px]"><span>{costEstimate.availableCapacityNote}</span></AlertBanner>}
        {(costEstimate || pre) && <p className="text-[11px] text-muted">Pre-send estimate computed on this PC with zero network calls; actual billing depends on provider token counts and reply length.</p>}
      </LabeledBox>
    </>
  );
}

function paranoidBoundaryNoteForRoute(route: string): string {
  const lower = route.toLowerCase();
  if (lower.includes("zkapi") || lower.includes("anon")) {
    return "zkAPI separates payment credentials from inference. The provider can still read the submitted question; Cloak does not claim confidential execution or zero retention without independent evidence.";
  }
  if (lower.includes("near")) {
    return "NEAR TEE encrypts requests to attested enclave hardware; Cloak reports only locally observed signatures and cannot independently audit host retention.";
  }
  if (lower.includes("blackthorn")) {
    return (
      "Routed via your local Blackthorn E2EE bridge (NVIDIA GPU-only CC + 3-party Arcium MPC; no CPU TEE). " +
      "Cloak cross-checks the public policy digest and records local bridge receipts."
    );
  }
  if (lower.includes("gray")) {
    return (
      "Routed through Gray's Intel TDX gateway (strips account and IP). Serving hosts still see prompt " +
      "plaintext; verify x-receipt-id locally with gray-lane-verify within 30 days."
    );
  }
  if (lower.includes("phala") || lower.includes("orbio") || lower.includes("opengradient")) {
    return "Routed to a TEE or gateway provider; Cloak reports only locally observed checks and cannot certify provider hardware or non-logging behavior.";
  }
  return "The selected cloud provider can read the submitted question; Cloak does not claim confidential execution or zero retention without independent evidence.";
}

export function ReviewDialog({ review, stale, busy, privateTermsRaw = "", spendPolicy, spendSnapshot, onRefresh, onApplyEditedQuestion, onSend, onClose }: { review: { request: SentRequest; earlier: ReviewMessage[]; costEstimate?: CloudCostEstimate | null } | null; stale: boolean; busy: boolean; privateTermsRaw?: string; spendPolicy?: SpendPolicyDto; spendSnapshot?: SpendSnapshot; onRefresh: () => void; onApplyEditedQuestion?: (text: string) => void; onSend: () => void; onClose: () => void }) {
  const [pReview, setPReview] = useState<{ questionSent: string; staysHere: string[]; stillReveals: Array<{ id: string; category: string; excerpt: string; reason: string; isCombination: boolean }>; blockedReason: string | null; quote: { privacyBoundaryNote: string } } | null>(null);
  const parseTerms = (raw: string) => raw.split(/[\n,]/).map((s) => s.trim()).filter((s) => s.length >= 3);
  useEffect(() => {
    if (!review) { setPReview(null); return; }
    const terms = parseTerms(privateTermsRaw);
    const ceilingEnforceable = Boolean(spendPolicy?.enabled) && !spendSnapshot?.corruptLedgerReason;
    const maxChargeMicroUsd = ceilingEnforceable ? spendPolicy!.perCallLimitMicroUsd : null;
    const remainingBudgetMicroUsd = ceilingEnforceable && spendSnapshot
      ? Math.max(0, spendPolicy!.dailyLimitMicroUsd - (spendSnapshot.spentTodayMicroUsd + spendSnapshot.reservedMicroUsd))
      : null;
    void cloakIpc.paranoidAction("prepare_review", {
      proposedQuestion: review.request.message,
      staysHere: ["Local notes, files, and prior local turns stay on this device."],
      policy: { blockSecrets: true, maskEntities: true, privateTerms: terms },
      priorUserTurns: review.earlier.filter((m) => m.role === "user").map((m) => m.content),
      viaTor: review.request.viaTor,
      quote: {
        model: review.request.model,
        provider: review.request.route,
        destination: review.request.destination,
        maxChargeMicroUsd,
        remainingBudgetMicroUsd,
        ceilingEnforceable,
        stoppableNow: true,
        privacyBoundaryNote: paranoidBoundaryNoteForRoute(review.request.route),
      },
    }).then((r) => setPReview(r as typeof pReview)).catch(() => setPReview(null));
  }, [review, privateTermsRaw, spendPolicy, spendSnapshot]);
  const removeFact = (factId: string) => {
    if (!pReview || !review) return;
    void cloakIpc.paranoidAction("remove_fact", {
      review: pReview,
      factId,
      policy: { blockSecrets: true, maskEntities: true, privateTerms: parseTerms(privateTermsRaw) },
      priorUserTurns: review.earlier.filter((m) => m.role === "user").map((m) => m.content),
    }).then((next) => {
      const updated = next as NonNullable<typeof pReview>;
      setPReview(updated); onApplyEditedQuestion?.(updated.questionSent);
    }).catch(() => undefined);
  };
  return (
    <Modal open={review !== null} title="Review" subtitle={review?.request.destination} onClose={onClose} maxWidth="max-w-xl"
      footer={<div className="flex items-center gap-2"><button type="button" className="cloak-btn-secondary" onClick={onClose}>Cancel</button><button type="button" className="cloak-btn-secondary" disabled={busy} onClick={onRefresh}>Refresh</button><button type="button" className="cloak-btn-primary ml-auto inline-flex items-center gap-1.5" disabled={busy || Boolean(pReview?.blockedReason)} onClick={onSend}><Send aria-hidden="true" className="h-3.5 w-3.5" />Send</button></div>}>
      {review && <div className="space-y-3">
        {stale && <AlertBanner tone="warn" role="status" icon={<RefreshCw aria-hidden="true" className="h-3.5 w-3.5" />} title="Request updated"><p className="text-sec">The text, route, or context changed after preview. Review the updated request before sending.</p></AlertBanner>}
        <RequestSections request={pReview ? { ...review.request, message: pReview.questionSent } : review.request} sent={false} earlier={review.earlier} costEstimate={review.costEstimate} />
        {pReview && <LabeledBox label="Stays here & Still reveals">
          {pReview.staysHere.map((s) => <p key={s} className="text-[11.5px] text-sec">{s}</p>)}
          {pReview.stillReveals.length === 0 ? <p className="text-[11.5px] text-ok">No additional quasi-identifiers detected. Cancel prevents sending before submission.</p> : pReview.stillReveals.map((f) => <div key={f.id} className="flex items-start justify-between gap-2 text-[11.5px]"><span className="text-warn"><strong>{f.isCombination ? "Combination risk" : f.category}:</strong> {f.excerpt} — {f.reason}</span>{!f.isCombination && <button type="button" className="cloak-btn-secondary shrink-0 text-[11px]" onClick={() => removeFact(f.id)}>Remove</button>}</div>)}
          {pReview.blockedReason && <p className="text-[11.5px] font-medium text-warn">{pReview.blockedReason}</p>}
          <p className="text-[11px] text-muted">{pReview.quote.privacyBoundaryNote}</p>
        </LabeledBox>}
      </div>}
    </Modal>
  );
}

export function SurplusReceiptLine({ receipt, onAnnounce }: { receipt: SurplusTurnReceipt; onAnnounce?: (msg: string) => void }) {
  const report = `=== Regents Cloak · Surplus Model Mismatch Report (Secret-Free) ===\nRequested model: ${receipt.requestedModel ?? "unknown"}\nActual model:    ${receipt.actualModel ?? "unknown"}\nProvider:        ${receipt.provider ?? "unknown"}\nProvider family: ${receipt.providerFamily ?? "n/a"}\nPayment scheme:  ${formatPaymentScheme(receipt.paymentScheme)}\nRequest ID:      ${receipt.requestId ?? "n/a"}\nCost USD:        ${receipt.costUsd ?? "n/a"}\nNote: Contains zero prompts, replies, API keys, or private keys.`;
  return (
    <div className={`flex flex-wrap items-center justify-between gap-2 rounded-[7px] px-2.5 py-1.5 text-[11.5px] [overflow-wrap:anywhere] ${receipt.modelMismatch ? "cloak-tone-warn text-warn" : "bg-subtle border border-hairline text-sec"}`}>
      <span className="inline-flex min-w-0 flex-wrap items-center gap-1.5 [overflow-wrap:anywhere]">
        {receipt.modelMismatch ? <AlertTriangle aria-hidden="true" className="h-3.5 w-3.5 shrink-0" /> : <Sparkles aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-info" />}
        <span className="font-medium text-ink">Served by {receipt.provider ?? "Surplus"}</span>
        {receipt.costUsd !== null && <span className="tabular-nums">· ${formatDecimalString(receipt.costUsd, 4)}</span>}
        {receipt.discountPct !== null && Number.isFinite(receipt.discountPct) && receipt.discountPct > 0 && <span className="font-semibold text-ok">· {Math.round(receipt.discountPct)}% saved</span>}
        {receipt.modelMismatch && <span>· Model mismatch ({receipt.actualModel ?? "different model"} instead of {receipt.requestedModel ?? "requested model"})</span>}
      </span>
      {receipt.modelMismatch && <CopyButton value={report} label="Copy mismatch report" size="xs" announceMsg="Copied secret-free Surplus mismatch report." onAnnounce={onAnnounce} />}
    </div>
  );
}

const shortId = (s: string) => (s.length > 14 ? `${s.slice(0, 14)}…` : s);
export function SentDialog({
  request,
  signature,
  attestationSummary,
  surplusReceipt,
  phalaReceipt,
  phalaProof,
  restoredCount,
  waiting,
  onClose,
}: {
  request: SentRequest | undefined;
  signature: NearSignature | undefined;
  attestationSummary?: string | null;
  surplusReceipt?: SurplusTurnReceipt | null;
  phalaReceipt?: PhalaReceipt | null;
  phalaProof?: PhalaProof | null;
  restoredCount?: number;
  waiting: boolean;
  onClose: () => void;
}) {
  const [saved, setSaved] = useState<string | null>(null);
  const exportReceipt = async () => {
    if (!request) return;
    try {
      const d = await cloakIpc.exportChatReceipt(request, signature ?? null, restoredCount ?? null);
      if (d !== null) setSaved(`Saved (${d}…)`);
    } catch {
      setSaved("Export failed");
    }
  };
  return (
    <Modal open={request !== undefined} title="Sent" subtitle={request?.destination} onClose={onClose} maxWidth="max-w-xl"
      footer={<div className="flex items-center gap-3"><button type="button" className="cloak-btn-secondary" disabled={!isTauriRuntime()} onClick={() => void exportReceipt()}>Export Receipt…</button>{saved && <span className="min-w-0 truncate text-[12px] text-sec">{saved}</span>}<button type="button" className="cloak-btn-primary ml-auto" onClick={onClose}>Done</button></div>}>
      {request && <div className="space-y-4">
        <p className="text-[11.5px] text-muted">Local observation record only. A receipt records what Cloak observed on this device and cannot certify provider retention, hardware, or non-logging behavior.</p>
        <RequestSections request={request} sent />
        {request.route === "near" && attestationSummary && (
          <LabeledBox label="Hardware (NEAR TEE)">
            <p className="text-[12.5px] font-medium [overflow-wrap:anywhere]">{attestationSummary}</p>
            <p className="text-[11.5px] text-muted">{NEAR_SCOPE_NOTE}</p>
          </LabeledBox>
        )}
        {request.route === "near" && <LabeledBox label="Response signature">{signature ? <><p className={`flex items-center gap-1.5 text-[12.5px] font-semibold ${signatureVerified(signature) ? "text-info" : "text-err"}`}><SigIcon s={signature} className="h-3.5 w-3.5 shrink-0" />{SIG_COPY[signature.state][0]}</p>{sigPairs(signature).length > 0 && kv(sigPairs(signature), true)}</> : <p className="text-[12.5px] text-sec">{waiting ? "Waiting" : "None"}</p>}</LabeledBox>}
        {request.route === "phala" && <LabeledBox label="Receipt">{phalaReceipt ? kv([["ID", phalaReceipt.id], ["Time", formatDateTime(phalaReceipt.servedAt * 1000, { dateStyle: "medium", timeStyle: "medium" })], ["Hosts", [...new Set(phalaReceipt.upstream.map((u) => u.host))].join(", "), phalaReceipt.upstream.length > 0]], true) : <p className="text-[12.5px] text-sec">{waiting ? "Waiting" : "None"}</p>}</LabeledBox>}
        {request.route === "phala" && phalaProof && <LabeledBox label="Proof">{kv([["Code", phalaProof.repoCommit.slice(0, 7)], ["App", shortId(phalaProof.appId)]], true)}</LabeledBox>}
        {request.route === "surplus" && surplusReceipt && (
          <LabeledBox label="Surplus routing receipt">{kv([
            ["Provider", surplusReceipt.provider ?? "Surplus"], ["Requested", surplusReceipt.requestedModel ?? request.model],
            ["Served", surplusReceipt.actualModel ?? surplusReceipt.requestedModel ?? request.model], ["Payment", formatPaymentScheme(surplusReceipt.paymentScheme)],
            ["Cost", `$${formatDecimalString(surplusReceipt.costUsd, 4)}`, surplusReceipt.costUsd !== null], ["Savings", `${Math.round(surplusReceipt.discountPct ?? 0)}% vs list price`, surplusReceipt.discountPct !== null],
            ["Request ID", surplusReceipt.requestId, Boolean(surplusReceipt.requestId)], ["Routing time", `${formatInt(surplusReceipt.routingDecisionMs ?? 0)} ms`, surplusReceipt.routingDecisionMs !== null],
          ], true)}</LabeledBox>
        )}
      </div>}
    </Modal>
  );
}

export interface LiveConsultationPreviewDto {
  review: {
    questionSent: string;
    staysHere: string[];
    stillReveals: Array<{ id: string; category: string; excerpt: string; reason: string; isCombination: boolean }>;
    blockedReason: string | null;
    questionSha256: string;
    quote: { privacyBoundaryNote: string; destination: string; model: string };
  };
  whatStaysLocal: string[];
  fullContextTokens: number;
  outboundTokens: number;
  tokensSaved: number;
  tokenReductionPct: number;
  questionSha256: string;
}

export function ParanoidConsultationModal({
  open,
  draftText,
  preview,
  platform,
  onEditDraft,
  onRemoveFact,
  onCopyScrubbed,
  onClose,
}: {
  open: boolean;
  draftText: string;
  preview: LiveConsultationPreviewDto | null;
  platform: string;
  onEditDraft: (nextText: string) => void;
  onRemoveFact: (factId: string) => void;
  onCopyScrubbed: (text: string) => void;
  onClose: () => void;
}) {
  return (
    <Modal
      open={open && preview !== null}
      title="Abstract Remote Consultation"
      subtitle="Keep your files local and inspect the exact scrubbed question before anything leaves over Tor"
      onClose={onClose}
      maxWidth="max-w-2xl"
      footer={
        <div className="flex flex-wrap items-center gap-2">
          <button type="button" className="cloak-btn-secondary" onClick={onClose}>Close</button>
          {preview && (
            <button
              type="button"
              className="cloak-btn-secondary ml-auto"
              disabled={Boolean(preview.review.blockedReason) || !preview.review.questionSent.trim()}
              onClick={() => onCopyScrubbed(preview.review.questionSent)}
            >
              Copy Scrubbed Question
            </button>
          )}
        </div>
      }
    >
      {preview && (
        <div className="space-y-3.5">
          <div className="cloak-subtle p-3 space-y-1">
            <div className="flex flex-wrap items-center justify-between gap-2 text-[12.5px]">
              <span className="font-semibold tabular-nums">~{preview.outboundTokens} outbound tokens vs ~{preview.fullContextTokens} full local context tokens</span>
              <span className="rounded-full bg-ok-bg px-2 py-0.5 text-[11px] font-semibold text-ok tabular-nums">{preview.tokenReductionPct}% smaller</span>
            </div>
            <p className="font-mono-cloak text-[11px] text-muted break-all">SHA-256: {preview.questionSha256}</p>
          </div>
          <div className="grid gap-3 sm:grid-cols-2">
            <LabeledBox label="What stays on this device">
              {preview.whatStaysLocal.map((item) => <p key={item} className="text-[12px] text-sec">{item}</p>)}
            </LabeledBox>
            <LabeledBox label="Exact scrubbed prompt leaving over Tor">
              <p className="whitespace-pre-wrap rounded-[6px] border border-hairline bg-card px-2.5 py-2 font-mono-cloak text-[11.5px] [overflow-wrap:anywhere]">{preview.review.questionSent}</p>
              <label htmlFor="paranoid-abstract-editor" className="block pt-1 text-[11px] text-muted">Refine abstract question</label>
              <textarea
                id="paranoid-abstract-editor"
                rows={3}
                value={draftText}
                onChange={(e) => onEditDraft(e.target.value)}
                className="cloak-input w-full resize-none text-[12px]"
              />
            </LabeledBox>
          </div>
          <LabeledBox label="Remaining identifying risk">
            {preview.review.stillReveals.length === 0 ? (
              <p className="text-[12px] text-ok">No additional quasi-identifiers detected in this abstract question.</p>
            ) : (
              preview.review.stillReveals.map((f) => (
                <div key={f.id} className="flex items-start justify-between gap-2 text-[11.5px]">
                  <span className="text-warn"><strong>{f.isCombination ? "Combination risk" : f.category}:</strong> {f.excerpt} — {f.reason}</span>
                  {!f.isCombination && <button type="button" className="cloak-btn-secondary shrink-0 text-[11px]" onClick={() => onRemoveFact(f.id)}>Remove</button>}
                </div>
              ))
            )}
            {preview.review.blockedReason && <p className="text-[12px] font-medium text-warn">{preview.review.blockedReason}</p>}
            <p className="text-[11.5px] text-muted">{preview.review.quote.privacyBoundaryNote}</p>
            {platform !== "macos" && (
              <p className="text-[11.5px] text-warn">zkAPI Sealed VM remote dispatch is currently available on macOS only. Cloak pauses remote sending here instead of substituting an account-linked provider; continue answering locally.</p>
            )}
          </LabeledBox>
        </div>
      )}
    </Modal>
  );
}

export interface ContinueOption { route: CloudRoute; model: string; }
export interface ContinueSource { chatId: string; origin: Chat["source"]; title: string; question: string; answer: string; earlierTurns: boolean; attachments: boolean; }
export const ContinueDialog = ({ source, options, nearKey, onAddNearKey, onContinue, onClose }: { source: ContinueSource | null; options: ContinueOption[]; nearKey: boolean; onAddNearKey: () => void; onContinue: (option: ContinueOption, text: string) => void; onClose: () => void }) => (
  <Modal open={source !== null} title="Cloud model" onClose={onClose} maxWidth="max-w-xl">{source && <ContinueForm source={source} options={options} nearKey={nearKey} onAddNearKey={onAddNearKey} onContinue={onContinue} onClose={onClose} />}</Modal>
);

function ContinueForm({ source, options, nearKey, onAddNearKey, onContinue, onClose }: { source: ContinueSource; options: ContinueOption[]; nearKey: boolean; onAddNearKey: () => void; onContinue: (option: ContinueOption, text: string) => void; onClose: () => void }) {
  const [picked, setPicked] = useState<CloudRoute | null>(null), [question, setQuestion] = useState(source.question), [withAnswer, setWithAnswer] = useState(false);
  const chosen = options.find((o) => o.route === picked) ?? options[0], notCopied = ["local notes", ...(source.earlierTurns ? ["earlier local turns"] : []), ...(source.attachments ? ["local attachments"] : [])];
  const excerpt = withAnswer ? source.answer.trim() : "", composed = excerpt ? `${question.trim()}\n\nFor comparison, here is an earlier draft answer I want you to improve or check:\n${excerpt}` : question.trim();
  return (
    <div className="space-y-4">
      <LabeledBox label="Destination">
        {chosen && (
          <>
            <ChoicePills ariaLabel="Destination" role="radiogroup" itemRole="radio" value={chosen.route} onChange={setPicked} options={options.map((o) => ({ value: o.route, label: `${DOOR_ROUTE_META[o.route].label}${o.model ? ` · ${o.model}` : ""}`, title: CONTINUE_DETAILS[o.route] }))} />
            <p className="pt-1 text-[11.5px] text-sec">{CONTINUE_DETAILS[chosen.route]}</p>
          </>
        )}
        {!nearKey && options.some((o) => o.route === "near") && <div className={`flex flex-wrap items-center gap-2 pt-1 text-[12px] text-sec ${chosen?.route === "near" ? "" : "invisible"}`}><KeyRound aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-warn" /><span className="min-w-0 flex-1">Add your NEAR API key in Private Cloud before sending.</span><button type="button" className="cloak-btn-secondary text-[11.5px]" onClick={onAddNearKey}>Add NEAR Key…</button></div>}
      </LabeledBox>
      <LabeledBox label="Message">
        <label htmlFor="continue-question" className="sr-only">Message</label><textarea id="continue-question" dir="auto" rows={4} value={question} onChange={(e) => setQuestion(e.target.value)} className="cloak-input w-full resize-none" />
        {source.answer.trim() && <label className="inline-flex items-center gap-2 text-[12px] cursor-pointer"><input type="checkbox" checked={withAnswer} onChange={(e) => setWithAnswer(e.target.checked)} /><span>Include answer</span></label>}
        <div dir="auto" className="space-y-1 text-[12px] text-sec"><p>Review opens a draft with the message above{excerpt && " and the answer"}. Check the text before sending.</p><p>Cloak leaves out {new Intl.ListFormat("en").format(notCopied)}.</p></div>
      </LabeledBox>
      <div className="flex items-center gap-2 pt-3 border-t border-hairline"><button type="button" className="cloak-btn-secondary" onClick={onClose}>Cancel</button><button type="button" className="cloak-btn-primary ml-auto inline-flex items-center gap-1.5" dir="auto" disabled={!chosen || !question.trim()} onClick={() => chosen && onContinue(chosen, composed)}><Eye aria-hidden="true" className="h-3.5 w-3.5" />Review…</button></div>
    </div>
  );
}
