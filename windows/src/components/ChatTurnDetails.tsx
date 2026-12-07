import { useCallback, useEffect, useState, type CSSProperties, type ReactNode } from "react";
import { AlertTriangle, Check, CheckCircle2, Circle, Copy, Eye, KeyRound, LoaderCircle, RefreshCw, Send, ShieldAlert, ShieldCheck, Sparkles } from "lucide-react";
import {
  DOOR_ROUTE_META, type CloudCostEstimate, type NearSignature, type ReviewMessage,
  type SentRequest, type SurplusTurnReceipt,
} from "../types/cloak";
import { cloakIpc, isTauriRuntime } from "../lib/ipc";
import type { PendingTurn } from "../lib/chatHistory";
import type { CloudRoute } from "../lib/models";
import { Modal } from "./Controls";
import { AlertBanner } from "./primitives";

const signatureVerified = (s: NearSignature) => s.state === "modelVerified" || s.state === "gatewayVerified";

const SIG_COPY: Record<NearSignature["state"], { title: string; detail: string }> = {
  modelVerified: { title: "Model signature verified", detail: "Cloak verified that the model’s protected server signed this encrypted request and response." },
  gatewayVerified: { title: "Gateway signature verified", detail: "Cloak verified that the NEAR gateway signed this encrypted request and response." },
  unavailable: { title: "Signature unavailable", detail: "Cloak could open the encrypted reply but could not verify a separate response signature." },
  invalidBlocked: { title: "Invalid signature · reply blocked", detail: "The signature did not match this response. Cloak blocked the reply." },
  unavailableBlocked: { title: "Signature unavailable · reply blocked", detail: "This firewall policy requires a verified NEAR signature. Cloak blocked the reply." },
};

export function signatureBorder(signature: NearSignature): CSSProperties["border"] {
  return signatureVerified(signature) ? "2px solid var(--status-blue)" : "2px dashed var(--status-red)";
}

function signatureRows(s: NearSignature): [string, string][] {
  if (s.state === "modelVerified" || s.state === "gatewayVerified") {
    return [["Completion", s.completion], ["Algorithm", s.algorithm.toUpperCase()], ["Signer key", s.signerKey], ["Request hash", s.requestHash], ["Response hash", s.responseHash]];
  }
  return s.state === "unavailable" && s.completion ? [["Completion", s.completion]] : [];
}

function DetailRows({ rows, mono = false }: { rows: [string, string][]; mono?: boolean }) {
  return (
    <dl className="grid grid-cols-[104px_minmax(0,1fr)] gap-x-3 gap-y-1.5 text-[12px]">
      {rows.map(([label, value]) => (
        <div key={label} className="contents">
          <dt className="text-muted">{label}</dt>
          <dd className={`select-text ${mono ? "font-mono-cloak break-all" : "break-words"}`}>{value}</dd>
        </div>
      ))}
    </dl>
  );
}

const Section = ({ title, children }: { title: string; children: ReactNode }) => (
  <section className="space-y-1.5">
    <h3 className="text-[12px] font-semibold text-sec">{title}</h3>
    <div className="space-y-2 rounded-[9px] bg-subtle border border-hairline px-3 py-2.5">{children}</div>
  </section>
);

const SignatureIcon = ({ signature, className }: { signature: NearSignature; className: string }) =>
  signatureVerified(signature) ? <ShieldCheck aria-hidden="true" className={className} /> : <ShieldAlert aria-hidden="true" className={className} />;

export function SignatureLine({ signature, answer }: { signature: NearSignature; answer?: string }) {
  const [open, setOpen] = useState(false);
  const [full, setFull] = useState(false);
  const close = useCallback(() => { setOpen(false); setFull(false); }, []);
  const colorClass = signatureVerified(signature) ? "text-info" : "text-err";
  const rows = signatureRows(signature);
  const copy = SIG_COPY[signature.state];

  return (
    <>
      <button type="button" onClick={() => setOpen(true)}
        className={`inline-flex items-center gap-1.5 rounded-[6px] px-1.5 py-0.5 -mx-1.5 text-[11.5px] font-medium cursor-pointer transition-colors duration-150 hover:bg-hover ${colorClass}`}>
        <SignatureIcon signature={signature} className="h-3.5 w-3.5 shrink-0" />
        {copy.title}
      </button>
      <Modal open={open} title="NEAR response" onClose={close}>
        <div className="space-y-3">
          <div className="flex items-start gap-2">
            <span className={colorClass}><SignatureIcon signature={signature} className="mt-0.5 h-4 w-4 shrink-0" /></span>
            <div className="space-y-1">
              <p className="text-[13px] font-semibold">{copy.title}</p>
              <p className="text-[12.5px] text-sec">{copy.detail}</p>
            </div>
          </div>
          {answer !== undefined && !full && (
            <button type="button" className="cloak-btn-secondary" onClick={() => setFull(true)}>See full response</button>
          )}
          {answer !== undefined && full && (
            <div className="space-y-3">
              <p className="max-h-56 overflow-y-auto overscroll-contain whitespace-pre-wrap rounded-[9px] bg-subtle border border-hairline px-3 py-2.5 text-[12.5px] leading-relaxed select-text">
                {answer}
              </p>
              {rows.length > 0 && <DetailRows rows={rows} mono />}
            </div>
          )}
        </div>
      </Modal>
    </>
  );
}

export function SentButton({ onClick }: { onClick: () => void }) {
  return (
    <button type="button" aria-label="What Cloak sent" title="What Cloak sent" onClick={onClick}
      className="inline-flex h-6 w-6 shrink-0 items-center justify-center rounded-[6px] cursor-pointer transition-colors duration-150 text-muted hover:bg-active hover:text-ink">
      <Eye aria-hidden="true" className="h-3.5 w-3.5" />
    </button>
  );
}

export function Elapsed({ since }: { since: number }) {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, []);
  const s = Math.max(0, Math.floor((now - since) / 1000));
  return <span className="tabular-nums text-muted">{Math.floor(s / 60)}:{String(s % 60).padStart(2, "0")}</span>;
}

const PREPARING_DETAIL = "Cloak is preparing the request. Details appear when it starts sending.";

export function PendingTurnRow({ pending, cloakStarted, onShowSent }: { pending: PendingTurn; cloakStarted: number | null; onShowSent: () => void }) {
  const [explaining, setExplaining] = useState(false);
  const local = pending.route === "local";
  const sending = pending.sentRequest !== undefined;
  return (
    <div className="flex h-8 items-center gap-2 px-1 text-[12.5px] text-sec">
      <LoaderCircle aria-hidden="true" className="h-3.5 w-3.5 shrink-0 animate-spin" />
      <span role="status" className="relative">
        {cloakStarted !== null ? "Starting Cloak" : local ? "Answering" : sending ? "Sending" : (
          <>
            <button type="button" title={PREPARING_DETAIL} aria-expanded={explaining}
              onClick={() => setExplaining((v) => !v)} onBlur={() => setExplaining(false)}
              className="cursor-pointer rounded-[6px] px-1 -mx-1 transition-colors duration-150 hover:bg-hover">
              Preparing
            </button>
            {explaining && (
              <span className="absolute bottom-full left-0 z-10 mb-1.5 w-64 rounded-[9px] bg-card border border-strong shadow-[var(--shadow-float)] px-3 py-2 text-[12px] text-ink">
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

const PRE_SEND_RATES: Record<string, [number, number, string]> = {
  venice: [0.75, 2.5, "Venice account DIEM/USD credits or Base USDC x402"],
  surplus: [0.15, 0.6, "Surplus isolated Base USDC or Surplus API key"],
  near: [0.6, 2.0, "NEAR AI account credits"],
  tempo: [0.5, 1.8, "Boundless Tempo USDC.e deposit"],
  zkapi: [1.0, 3.0, "zkAPI ETH deposit (private one-time key)"],
};

function estimatePreSendUsage(request: SentRequest, earlier: ReviewMessage[]) {
  const totalChars = request.message.length + earlier.reduce((sum, m) => sum + m.content.length, 0);
  const promptTokens = Math.max(1, Math.ceil(totalChars / 4));
  const [inPerM, outPerM, railNote] = PRE_SEND_RATES[request.route] ?? [0, 0, "Local on this PC ($0)"];
  const lowUsd = (promptTokens * inPerM + 200 * outPerM) / 1_000_000;
  const highUsd = (promptTokens * inPerM + 1000 * outPerM) / 1_000_000;
  const fmt = (v: number) => (v === 0 ? "$0.00" : v < 0.0001 ? "<$0.0001" : `$${v.toFixed(v < 0.01 ? 4 : 3)}`);
  return { promptTokens, rangeText: lowUsd === 0 && highUsd === 0 ? "$0.00" : `${fmt(lowUsd)} – ${fmt(highUsd)}`, railNote };
}

function RequestSections({ request, sent, earlier = [], costEstimate }: {
  request: SentRequest; sent: boolean; earlier?: ReviewMessage[]; costEstimate?: CloudCostEstimate | null;
}) {
  const preSend = !sent ? estimatePreSendUsage(request, earlier) : null;
  const spendRows: [string, string][] = [
    ["Payment", request.spendingMethod],
    ["Details", request.spendingDetail],
    ...(costEstimate
      ? [
          ["Est. tokens", `~${costEstimate.approxInputTokens.toLocaleString()} in · ${costEstimate.typicalReplyMinTokens.toLocaleString()}–${costEstimate.typicalReplyMaxTokens.toLocaleString()} out`] as [string, string],
          ["Est. cost", `${costEstimate.displayRange} (${costEstimate.fundingSourceLabel})`] as [string, string],
        ]
      : preSend
        ? [
            ["Est. tokens", `~${preSend.promptTokens.toLocaleString()} prompt tokens`] as [string, string],
            ["Est. compute", `${preSend.rangeText} (${preSend.railNote})`] as [string, string],
          ]
        : []),
  ];

  return (
    <>
      <Section title="Destination">
        <DetailRows rows={[
          ["Route", `${DOOR_ROUTE_META[request.route].label} · ${request.model}`],
          ["Transport", request.viaTor ? "Tor" : "Direct HTTPS"],
          ["Rewriting", request.rewrittenLocally ? "Rewritten on this PC" : "Original wording"],
          ...(sent ? [["Sent", new Date(request.sentAt).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" })] as [string, string]] : []),
        ]} />
      </Section>

      <Section title="Outgoing message">
        <p className="max-h-48 overflow-y-auto overscroll-contain whitespace-pre-wrap text-[12.5px] leading-relaxed select-text">{request.message}</p>
      </Section>

      <Section title="Replacements">
        <p className="text-[12.5px] font-medium">
          {request.maskedCount === 0 ? "No personal details replaced" : request.maskedCount === 1 ? "1 detail replaced" : `${request.maskedCount} details replaced`}
        </p>
        {request.secretsScrubbed > 0 && (
          <p className="text-[12.5px] font-medium">{request.secretsScrubbed === 1 ? "1 secret removed" : `${request.secretsScrubbed} secrets removed`}</p>
        )}
      </Section>

      <Section title="Included context">
        <DetailRows rows={[
          ["Earlier messages", String(request.earlierMessages)],
          ["Local notes", request.noteFiles.length > 0 ? request.noteFiles.join(", ") : "None"],
        ]} />
        {earlier.length > 0 && (
          <details>
            <summary className="cursor-pointer text-[12px] font-medium text-sec">Show messages</summary>
            <ol className="mt-2 max-h-56 space-y-2 overflow-y-auto overscroll-contain">
              {earlier.map((msg, i) => (
                <li key={i} className="space-y-0.5">
                  <p className="text-[11px] font-semibold text-muted">{msg.role === "user" ? "Earlier message" : "Earlier reply"}</p>
                  <p className="whitespace-pre-wrap rounded-[6px] bg-card border border-hairline px-2 py-1.5 text-[12px] leading-relaxed select-text">{msg.content}</p>
                </li>
              ))}
            </ol>
          </details>
        )}
      </Section>

      <Section title="Spending">
        <DetailRows rows={spendRows} />
        {costEstimate?.isCapacityWarning && costEstimate.availableCapacityNote && (
          <AlertBanner tone="warn" role="alert" className="px-2.5 py-2 text-[11.5px]">
            <span>{costEstimate.availableCapacityNote}</span>
          </AlertBanner>
        )}
        {(costEstimate || preSend) && (
          <p className="text-[11px] text-muted">
            Pre-send estimate computed on this PC with zero network calls; actual billing depends on provider token counts and reply length.
          </p>
        )}
      </Section>
    </>
  );
}

const REVIEW_CHANGED = "The text, route, or context changed after preview. Review the updated request before sending.";

export function ReviewDialog({
  review, stale, busy, onRefresh, onSend, onClose,
}: {
  review: { request: SentRequest; earlier: ReviewMessage[]; costEstimate?: CloudCostEstimate | null } | null;
  stale: boolean; busy: boolean; onRefresh: () => void; onSend: () => void; onClose: () => void;
}) {
  return (
    <Modal open={review !== null} title="Review" subtitle={review?.request.destination} onClose={onClose} maxWidth="max-w-xl">
      {review && (
        <div className="space-y-3">
          {stale && (
            <AlertBanner tone="warn" role="status" icon={<RefreshCw aria-hidden="true" className="h-3.5 w-3.5" />} title="Request updated">
              <p className="text-sec">{REVIEW_CHANGED}</p>
            </AlertBanner>
          )}
          <RequestSections request={review.request} sent={false} earlier={review.earlier} costEstimate={review.costEstimate} />
          <div className="sticky bottom-0 -mx-5 -mb-5 flex items-center gap-2 bg-card border-t border-hairline px-5 py-3">
            <button type="button" className="cloak-btn-secondary" onClick={onClose}>Cancel</button>
            <button type="button" className="cloak-btn-secondary" disabled={busy} onClick={onRefresh}>Refresh</button>
            <button type="button" className="cloak-btn-primary ml-auto inline-flex items-center gap-1.5" disabled={busy} onClick={onSend}>
              <Send aria-hidden="true" className="h-3.5 w-3.5" />Send
            </button>
          </div>
        </div>
      )}
    </Modal>
  );
}

export function SurplusReceiptLine({ receipt, onAnnounce }: { receipt: SurplusTurnReceipt; onAnnounce?: (msg: string) => void }) {
  const [copied, setCopied] = useState(false);

  const copyMismatchReport = async () => {
    const report = [
      "=== Regents Cloak · Surplus Model Mismatch Report (Secret-Free) ===",
      `Requested model: ${receipt.requestedModel ?? "unknown"}`,
      `Actual model:    ${receipt.actualModel ?? "unknown"}`,
      `Provider:        ${receipt.provider ?? "unknown"}`,
      `Provider family: ${receipt.providerFamily ?? "n/a"}`,
      `Payment scheme:  ${receipt.paymentScheme ?? "api_key"}`,
      `Request ID:      ${receipt.requestId ?? "n/a"}`,
      `Cost USD:        ${receipt.costUsd ?? "n/a"}`,
      "Note: Contains zero prompts, replies, API keys, or private keys.",
    ].join("\n");
    try {
      await navigator.clipboard.writeText(report);
      setCopied(true);
      onAnnounce?.("Copied secret-free Surplus mismatch report.");
      window.setTimeout(() => setCopied(false), 1800);
    } catch {
      onAnnounce?.("Couldn't access clipboard.");
    }
  };

  return (
    <div className={`flex flex-wrap items-center justify-between gap-2 rounded-[7px] px-2.5 py-1.5 text-[11.5px] ${
      receipt.modelMismatch ? "cloak-tone-warn text-warn" : "bg-subtle border border-hairline text-sec"
    }`}>
      <span className="inline-flex flex-wrap items-center gap-1.5">
        {receipt.modelMismatch
          ? <AlertTriangle aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />
          : <Sparkles aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-info" />}
        <span className="font-medium text-ink">Served by {receipt.provider ?? "Surplus"}</span>
        {receipt.costUsd !== null && <span className="tabular-nums">· ${receipt.costUsd}</span>}
        {receipt.discountPct !== null && receipt.discountPct > 0 && (
          <span className="font-semibold text-ok">· {Math.round(receipt.discountPct)}% saved</span>
        )}
        {receipt.modelMismatch && (
          <span>· Model mismatch ({receipt.actualModel ?? "different model"} instead of {receipt.requestedModel ?? "requested model"})</span>
        )}
      </span>
      {receipt.modelMismatch && (
        <button type="button" onClick={() => void copyMismatchReport()} className="cloak-btn-secondary inline-flex items-center gap-1 py-0.5 text-[11px]">
          {copied ? <><Check aria-hidden="true" className="h-3 w-3" />Copied</> : <><Copy aria-hidden="true" className="h-3 w-3" />Copy mismatch report</>}
        </button>
      )}
    </div>
  );
}

export function SentDialog({
  request, signature, surplusReceipt, restoredCount, waiting, onClose,
}: {
  request: SentRequest | undefined; signature: NearSignature | undefined; surplusReceipt?: SurplusTurnReceipt | null;
  restoredCount?: number; waiting: boolean; onClose: () => void;
}) {
  const [saved, setSaved] = useState<string | null>(null);

  const exportReceipt = async () => {
    if (!request) return;
    try {
      const digest = await cloakIpc.exportChatReceipt(request, signature ?? null, restoredCount ?? null);
      if (digest !== null) setSaved(`Saved (${digest}…)`);
    } catch {
      setSaved("Export failed");
    }
  };

  return (
    <Modal open={request !== undefined} title="Sent" subtitle={request?.destination} onClose={onClose} maxWidth="max-w-xl">
      {request && (
        <div className="space-y-4">
          <RequestSections request={request} sent />
          {request.route === "near" && (
            <Section title="Response signature">
              {signature ? (
                <>
                  <p className={`flex items-center gap-1.5 text-[12.5px] font-semibold ${signatureVerified(signature) ? "text-info" : "text-err"}`}>
                    <SignatureIcon signature={signature} className="h-3.5 w-3.5 shrink-0" />
                    {SIG_COPY[signature.state].title}
                  </p>
                  {signatureRows(signature).length > 0 && <DetailRows rows={signatureRows(signature)} mono />}
                </>
              ) : <p className="text-[12.5px] text-sec">{waiting ? "Waiting" : "None"}</p>}
            </Section>
          )}
          {request.route === "surplus" && surplusReceipt && (
            <Section title="Surplus routing receipt">
              <DetailRows mono rows={[
                ["Provider", surplusReceipt.provider ?? "Surplus"],
                ["Requested", surplusReceipt.requestedModel ?? request.model],
                ["Served", surplusReceipt.actualModel ?? surplusReceipt.requestedModel ?? request.model],
                ["Payment", surplusReceipt.paymentScheme ?? "api_key"],
                ...(surplusReceipt.costUsd !== null ? [["Cost", `$${surplusReceipt.costUsd}`] as [string, string]] : []),
                ...(surplusReceipt.discountPct !== null ? [["Savings", `${Math.round(surplusReceipt.discountPct)}% vs list price`] as [string, string]] : []),
                ...(surplusReceipt.requestId ? [["Request ID", surplusReceipt.requestId] as [string, string]] : []),
                ...(surplusReceipt.routingDecisionMs !== null ? [["Routing time", `${surplusReceipt.routingDecisionMs} ms`] as [string, string]] : []),
              ]} />
            </Section>
          )}
          <div className="flex items-center gap-3 pt-3 border-t border-hairline">
            <button type="button" className="cloak-btn-secondary" disabled={!isTauriRuntime()} onClick={() => void exportReceipt()}>Export Receipt…</button>
            {saved && <span className="min-w-0 truncate text-[12px] text-sec">{saved}</span>}
            <button type="button" className="cloak-btn-primary ml-auto" onClick={onClose}>Done</button>
          </div>
        </div>
      )}
    </Modal>
  );
}

export interface ContinueOption { route: CloudRoute; model: string }
export interface ContinueSource { chatId: string; title: string; question: string; answer: string; earlierTurns: boolean; attachments: boolean }

const CONTINUE_DETAILS: Record<CloudRoute, string> = {
  near: "Encrypted to sealed, verified hardware. Uses your NEAR key.",
  venice: "Venice promises not to keep your messages. Uses your Venice key.",
  surplus: "Discounted zero-retention routing across 500+ models via isolated Base USDC or Surplus API key.",
  tempo: "Paid from your Tempo wallet.",
  zkapi: "Each message uses a fresh pass that can't be linked to your deposit or to each other. Sent through Tor.",
};

const continuedText = (question: string, answer: string | null) => {
  const excerpt = answer?.trim() ?? "";
  return excerpt === "" ? question.trim() : `${question.trim()}\n\nFor comparison, here is an earlier draft answer I want you to improve or check:\n${excerpt}`;
};

export function ContinueDialog({
  source, options, nearKey, onAddNearKey, onContinue, onClose,
}: {
  source: ContinueSource | null; options: ContinueOption[]; nearKey: boolean;
  onAddNearKey: () => void; onContinue: (option: ContinueOption, text: string) => void; onClose: () => void;
}) {
  return (
    <Modal open={source !== null} title="Cloud model" onClose={onClose} maxWidth="max-w-xl">
      {source && <ContinueForm source={source} options={options} nearKey={nearKey} onAddNearKey={onAddNearKey} onContinue={onContinue} onClose={onClose} />}
    </Modal>
  );
}

function ContinueForm({
  source, options, nearKey, onAddNearKey, onContinue, onClose,
}: {
  source: ContinueSource; options: ContinueOption[]; nearKey: boolean;
  onAddNearKey: () => void; onContinue: (option: ContinueOption, text: string) => void; onClose: () => void;
}) {
  const [picked, setPicked] = useState<CloudRoute | null>(null);
  const [question, setQuestion] = useState(source.question);
  const [withAnswer, setWithAnswer] = useState(false);
  const chosen = options.find((o) => o.route === picked) ?? options[0];
  const notCopied = ["local notes", ...(source.earlierTurns ? ["earlier local turns"] : []), ...(source.attachments ? ["local attachments"] : [])];

  return (
    <div className="space-y-4">
      <Section title="Destination">
        <div role="radiogroup" aria-label="Destination" className="space-y-1.5">
          {options.map((option) => {
            const selected = option === chosen;
            return (
              <button key={option.route} type="button" role="radio" aria-checked={selected} onClick={() => setPicked(option.route)}
                className={`flex w-full items-start gap-2 rounded-[8px] px-2.5 py-2 text-left cursor-pointer transition-colors duration-150 hover:bg-hover ${
                  selected ? "bg-[color-mix(in_srgb,var(--status-blue)_10%,transparent)]" : "bg-card"
                }`}>
                {selected
                  ? <CheckCircle2 aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0 text-info" />
                  : <Circle aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0 text-muted" />}
                <span className="min-w-0 space-y-0.5">
                  <span className={`block text-[12.5px] break-words ${selected ? "font-semibold" : "font-medium"}`}>
                    {DOOR_ROUTE_META[option.route].label}{option.model !== "" && ` · ${option.model}`}
                  </span>
                  <span className="block text-[11.5px] text-sec">{CONTINUE_DETAILS[option.route]}</span>
                </span>
              </button>
            );
          })}
          {!nearKey && options.some((o) => o.route === "near") && (
            <div className={`flex flex-wrap items-center gap-2 pt-1 text-[12px] text-sec ${chosen?.route === "near" ? "" : "invisible"}`}>
              <KeyRound aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-warn" />
              <span className="min-w-0 flex-1">Add your NEAR API key in Private Cloud before sending.</span>
              <button type="button" className="cloak-btn-secondary text-[11.5px]" onClick={onAddNearKey}>Add NEAR Key…</button>
            </div>
          )}
        </div>
      </Section>

      <Section title="Message">
        <label htmlFor="continue-question" className="sr-only">Message</label>
        <textarea id="continue-question" rows={4} value={question} onChange={(e) => setQuestion(e.target.value)} className="cloak-input w-full resize-none" />
        {source.answer.trim() !== "" && (
          <label className="inline-flex items-center gap-2 text-[12px] cursor-pointer">
            <input type="checkbox" checked={withAnswer} onChange={(e) => setWithAnswer(e.target.checked)} />
            <span>Include answer</span>
          </label>
        )}
        <div className="space-y-1 text-[12px] text-sec">
          <p>Your original local chat stays strictly on this PC.</p>
          <p>Not copied: {notCopied.join(", ")}.</p>
        </div>
      </Section>

      <div className="flex items-center gap-2 pt-3 border-t border-hairline">
        <button type="button" className="cloak-btn-secondary" onClick={onClose}>Cancel</button>
        <button type="button" className="cloak-btn-primary ml-auto inline-flex items-center gap-1.5"
          disabled={chosen === undefined || question.trim() === ""}
          onClick={() => chosen && onContinue(chosen, continuedText(question, withAnswer ? source.answer : null))}>
          <Eye aria-hidden="true" className="h-3.5 w-3.5" />Review…
        </button>
      </div>
    </div>
  );
}
