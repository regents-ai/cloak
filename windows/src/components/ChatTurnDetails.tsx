import { useCallback, useEffect, useState, type CSSProperties, type ReactNode } from "react";
import { AlertTriangle, Check, CheckCircle2, Circle, Copy, Eye, KeyRound, LoaderCircle, RefreshCw, Send, ShieldAlert, ShieldCheck, Sparkles } from "lucide-react";
import {
  DOOR_ROUTE_META,
  type CloudCostEstimate,
  type NearSignature,
  type ReviewMessage,
  type SentRequest,
  type SurplusTurnReceipt,
} from "../types/cloak";
import { cloakIpc, isTauriRuntime } from "../lib/ipc";
import type { PendingTurn } from "../lib/chatHistory";
import type { CloudRoute } from "../lib/models";
import { Modal } from "./Controls";

function signatureVerified(signature: NearSignature): boolean {
  return signature.state === "modelVerified" || signature.state === "gatewayVerified";
}

function signatureTitle(signature: NearSignature): string {
  switch (signature.state) {
    case "modelVerified":
      return "Model signature verified";
    case "gatewayVerified":
      return "Gateway signature verified";
    case "unavailable":
      return "Signature unavailable";
    case "invalidBlocked":
      return "Invalid signature · reply blocked";
    case "unavailableBlocked":
      return "Signature unavailable · reply blocked";
  }
}

function signatureExplanation(signature: NearSignature): string {
  switch (signature.state) {
    case "modelVerified":
      return "Cloak verified that the model’s protected server signed this encrypted request and response.";
    case "gatewayVerified":
      return "Cloak verified that the NEAR gateway signed this encrypted request and response.";
    case "unavailable":
      return "Cloak could open the encrypted reply but could not verify a separate response signature.";
    case "invalidBlocked":
      return "The signature did not match this response. Cloak blocked the reply.";
    case "unavailableBlocked":
      return "This firewall policy requires a verified NEAR signature. Cloak blocked the reply.";
  }
}

/** The edge of a NEAR reply: solid blue once its signature is verified, dashed red otherwise. */
export function signatureBorder(signature: NearSignature): CSSProperties["border"] {
  return signatureVerified(signature) ? "2px solid var(--status-blue)" : "2px dashed var(--status-red)";
}

/** The rows of a signed NEAR response, in the Mac's order. */
function signatureRows(signature: NearSignature): [string, string][] {
  if (signature.state === "modelVerified" || signature.state === "gatewayVerified") {
    return [
      ["Completion", signature.completion],
      ["Algorithm", signature.algorithm.toUpperCase()],
      ["Signer key", signature.signerKey],
      ["Request hash", signature.requestHash],
      ["Response hash", signature.responseHash],
    ];
  }
  if (signature.state === "unavailable" && signature.completion) {
    return [["Completion", signature.completion]];
  }
  return [];
}

/** Label and value rows. `mono` sets long keys and hashes in the code face. */
function DetailRows({ rows, mono = false }: { rows: [string, string][]; mono?: boolean }) {
  return (
    <dl className="grid grid-cols-[104px_minmax(0,1fr)] gap-x-3 gap-y-1.5 text-[12px]">
      {rows.map(([label, value]) => (
        <div key={label} className="contents">
          <dt style={{ color: "var(--text-muted)" }}>{label}</dt>
          <dd className={`select-text ${mono ? "font-mono-cloak break-all" : "break-words"}`}>{value}</dd>
        </div>
      ))}
    </dl>
  );
}

function Section({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section className="space-y-1.5">
      <h3 className="text-[12px] font-semibold" style={{ color: "var(--text-secondary)" }}>
        {title}
      </h3>
      <div
        className="space-y-2 rounded-[9px] px-3 py-2.5"
        style={{ background: "var(--bg-card-subtle)", border: "1px solid var(--border-hairline)" }}
      >
        {children}
      </div>
    </section>
  );
}

function SignatureIcon({ signature, className }: { signature: NearSignature; className: string }) {
  return signatureVerified(signature) ? (
    <ShieldCheck aria-hidden="true" className={className} />
  ) : (
    <ShieldAlert aria-hidden="true" className={className} />
  );
}

/** The NEAR signature result under a reply. Pressing it shows what Cloak checked. */
export function SignatureLine({ signature, answer }: { signature: NearSignature; answer?: string }) {
  const [open, setOpen] = useState(false);
  const [full, setFull] = useState(false);
  const close = useCallback(() => {
    setOpen(false);
    setFull(false);
  }, []);
  const color = signatureVerified(signature) ? "var(--status-blue)" : "var(--status-red)";
  const rows = signatureRows(signature);

  return (
    <>
      <button
        type="button"
        onClick={() => setOpen(true)}
        className="inline-flex items-center gap-1.5 rounded-[6px] px-1.5 py-0.5 -mx-1.5 text-[11.5px] font-medium cursor-pointer transition-colors duration-150 hover:bg-[var(--bg-hover)]"
        style={{ color }}
      >
        <SignatureIcon signature={signature} className="h-3.5 w-3.5 shrink-0" />
        {signatureTitle(signature)}
      </button>
      <Modal open={open} title="NEAR response" onClose={close}>
        <div className="space-y-3">
          <div className="flex items-start gap-2">
            <span style={{ color }}>
              <SignatureIcon signature={signature} className="mt-0.5 h-4 w-4 shrink-0" />
            </span>
            <div className="space-y-1">
              <p className="text-[13px] font-semibold">{signatureTitle(signature)}</p>
              <p className="text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
                {signatureExplanation(signature)}
              </p>
            </div>
          </div>
          {answer !== undefined && !full && (
            <button type="button" className="cloak-btn-secondary" onClick={() => setFull(true)}>
              See full response
            </button>
          )}
          {answer !== undefined && full && (
            <div className="space-y-3">
              <p
                className="max-h-56 overflow-y-auto overscroll-contain whitespace-pre-wrap rounded-[9px] px-3 py-2.5 text-[12.5px] leading-relaxed select-text"
                style={{ background: "var(--bg-card-subtle)", border: "1px solid var(--border-hairline)" }}
              >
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

/** Opens what Cloak sent for a turn. */
export function SentButton({ onClick }: { onClick: () => void }) {
  return (
    <button
      type="button"
      aria-label="What Cloak sent"
      title="What Cloak sent"
      onClick={onClick}
      className="inline-flex h-6 w-6 shrink-0 items-center justify-center rounded-[6px] cursor-pointer transition-colors duration-150 hover:bg-[var(--bg-active)] hover:text-[var(--text-primary)]"
      style={{ color: "var(--text-muted)" }}
    >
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
  const seconds = Math.max(0, Math.floor((now - since) / 1000));
  return (
    <span className="tabular-nums" style={{ color: "var(--text-muted)" }}>
      {Math.floor(seconds / 60)}:{String(seconds % 60).padStart(2, "0")}
    </span>
  );
}

const PREPARING_DETAIL = "Cloak is preparing the request. Details appear when it starts sending.";

/** The waiting line under the question, one line tall in every state. */
export function PendingTurnRow({
  pending,
  cloakStarted,
  onShowSent,
}: {
  pending: PendingTurn;
  /** When Cloak began starting for this turn, while it starts (`ChatView.swift:1333`). */
  cloakStarted: number | null;
  onShowSent: () => void;
}) {
  const [explaining, setExplaining] = useState(false);
  const local = pending.route === "local";
  const sending = pending.sentRequest !== undefined;

  return (
    <div className="flex h-8 items-center gap-2 px-1 text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
      <LoaderCircle aria-hidden="true" className="h-3.5 w-3.5 shrink-0 animate-spin" />
      <span role="status" className="relative">
        {cloakStarted !== null ? (
          "Starting Cloak"
        ) : local ? (
          "Answering"
        ) : sending ? (
          "Sending"
        ) : (
          <>
            <button
              type="button"
              title={PREPARING_DETAIL}
              aria-expanded={explaining}
              onClick={() => setExplaining((shown) => !shown)}
              onBlur={() => setExplaining(false)}
              className="cursor-pointer rounded-[6px] px-1 -mx-1 transition-colors duration-150 hover:bg-[var(--bg-hover)]"
            >
              Preparing
            </button>
            {explaining && (
              <span
                className="absolute bottom-full left-0 z-10 mb-1.5 w-64 rounded-[9px] px-3 py-2 text-[12px]"
                style={{
                  background: "var(--bg-card)",
                  border: "1px solid var(--border-strong)",
                  boxShadow: "var(--shadow-float)",
                  color: "var(--text-primary)",
                }}
              >
                {PREPARING_DETAIL}
              </span>
            )}
          </>
        )}
      </span>
      {cloakStarted !== null ? (
        <Elapsed since={cloakStarted} />
      ) : (
        (local || sending) && <Elapsed since={pending.started} />
      )}
      {sending && <SentButton onClick={onShowSent} />}
    </div>
  );
}

function replacementSummary(count: number): string {
  if (count === 0) return "No personal details replaced";
  return count === 1 ? "1 detail replaced" : `${count} details replaced`;
}

function secretSummary(count: number): string {
  return count === 1 ? "1 secret removed" : `${count} secrets removed`;
}

function estimatePreSendUsage(
  request: SentRequest,
  earlier: ReviewMessage[],
): { promptTokens: number; rangeText: string; railNote: string } {
  const totalChars =
    request.message.length + earlier.reduce((sum, msg) => sum + msg.content.length, 0);
  const promptTokens = Math.max(1, Math.ceil(totalChars / 4));
  // Conservative midpoint estimates per 1M tokens when exact live catalog rates aren't attached.
  const [inPerM, outPerM, railNote] = (() => {
    switch (request.route) {
      case "venice":
        return [0.75, 2.5, "Venice account DIEM/USD credits or Base USDC x402"];
      case "surplus":
        return [0.15, 0.6, "Surplus isolated Base USDC or Surplus API key"];
      case "near":
        return [0.6, 2.0, "NEAR AI account credits"];
      case "tempo":
        return [0.5, 1.8, "Boundless Tempo USDC.e deposit"];
      case "zkapi":
        return [1.0, 3.0, "zkAPI ETH deposit (private one-time key)"];
      default:
        return [0, 0, "Local on this PC ($0)"];
    }
  })();
  const lowUsd = (promptTokens * inPerM + 200 * outPerM) / 1_000_000;
  const highUsd = (promptTokens * inPerM + 1000 * outPerM) / 1_000_000;
  const fmt = (v: number) =>
    v === 0 ? "$0.00" : v < 0.0001 ? "<$0.0001" : `$${v.toFixed(v < 0.01 ? 4 : 3)}`;
  return {
    promptTokens,
    rangeText:
      lowUsd === 0 && highUsd === 0
        ? "$0.00"
        : `${fmt(lowUsd)} – ${fmt(highUsd)}`,
    railNote,
  };
}

/**
 * A request's destination, message, replacements, context and spending, in the
 * Mac's order. `sent` adds when it went out; `earlier` lists the earlier
 * messages a review shows as the provider receives them.
 */
function RequestSections({
  request,
  sent,
  earlier = [],
  costEstimate,
}: {
  request: SentRequest;
  sent: boolean;
  earlier?: ReviewMessage[];
  costEstimate?: CloudCostEstimate | null;
}) {
  const preSend = !sent ? estimatePreSendUsage(request, earlier) : null;
  return (
    <>
      <Section title="Destination">
        <DetailRows
          rows={[
            ["Route", `${DOOR_ROUTE_META[request.route].label} · ${request.model}`],
            ["Transport", request.viaTor ? "Tor" : "Direct HTTPS"],
            ["Rewriting", request.rewrittenLocally ? "Rewritten on this PC" : "Original wording"],
            ...(sent
              ? [["Sent", new Date(request.sentAt).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" })] as [string, string]]
              : []),
          ]}
        />
      </Section>

      <Section title="Outgoing message">
        <p className="max-h-48 overflow-y-auto overscroll-contain whitespace-pre-wrap text-[12.5px] leading-relaxed select-text">
          {request.message}
        </p>
      </Section>

      <Section title="Replacements">
        <p className="text-[12.5px] font-medium">{replacementSummary(request.maskedCount)}</p>
        {request.secretsScrubbed > 0 && (
          <p className="text-[12.5px] font-medium">{secretSummary(request.secretsScrubbed)}</p>
        )}
      </Section>

      <Section title="Included context">
        <DetailRows
          rows={[
            ["Earlier messages", String(request.earlierMessages)],
            ["Local notes", request.noteFiles.length > 0 ? request.noteFiles.join(", ") : "None"],
          ]}
        />
        {earlier.length > 0 && (
          <details>
            <summary className="cursor-pointer text-[12px] font-medium" style={{ color: "var(--text-secondary)" }}>
              Show messages
            </summary>
            <ol className="mt-2 max-h-56 space-y-2 overflow-y-auto overscroll-contain">
              {earlier.map((message, i) => (
                <li key={i} className="space-y-0.5">
                  <p className="text-[11px] font-semibold" style={{ color: "var(--text-muted)" }}>
                    {message.role === "user" ? "Earlier message" : "Earlier reply"}
                  </p>
                  <p
                    className="whitespace-pre-wrap rounded-[6px] px-2 py-1.5 text-[12px] leading-relaxed select-text"
                    style={{ background: "var(--bg-card)", border: "1px solid var(--border-hairline)" }}
                  >
                    {message.content}
                  </p>
                </li>
              ))}
            </ol>
          </details>
        )}
      </Section>

      <Section title="Spending">
        <DetailRows
          rows={[
            ["Payment", request.spendingMethod],
            ["Details", request.spendingDetail],
            ...(costEstimate
              ? ([
                  [
                    "Est. tokens",
                    `~${costEstimate.approxInputTokens.toLocaleString()} in · ${costEstimate.typicalReplyMinTokens.toLocaleString()}–${costEstimate.typicalReplyMaxTokens.toLocaleString()} out`,
                  ],
                  ["Est. cost", `${costEstimate.displayRange} (${costEstimate.fundingSourceLabel})`],
                ] as [string, string][])
              : preSend
                ? ([
                    ["Est. tokens", `~${preSend.promptTokens.toLocaleString()} prompt tokens`],
                    ["Est. compute", `${preSend.rangeText} (${preSend.railNote})`],
                  ] as [string, string][])
                : []),
          ]}
        />
        {costEstimate?.isCapacityWarning && costEstimate.availableCapacityNote && (
          <div
            role="alert"
            className="flex items-start gap-2 rounded-[7px] px-2.5 py-2 text-[11.5px]"
            style={{
              background: "var(--status-amber-bg)",
              border: "1px solid var(--status-amber-border)",
              color: "var(--status-amber)",
            }}
          >
            <AlertTriangle aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0" />
            <span>{costEstimate.availableCapacityNote}</span>
          </div>
        )}
        {(costEstimate || preSend) && (
          <p className="text-[11px]" style={{ color: "var(--text-muted)" }}>
            Pre-send estimate computed on this PC with zero network calls; actual billing depends on provider token counts and reply length.
          </p>
        )}
      </Section>
    </>
  );
}

/** Said when a reviewed request changed before it was sent (`Chat.swift:1984`). */
const REVIEW_CHANGED = "The text, route, or context changed after preview. Review the updated request before sending.";

/**
 * The exact request a cloud turn would send, before anything leaves this PC
 * (`CloudRequestInspectorSheet.swift`). `stale` says the message box, route or
 * context changed since the review was shown; `busy` while Cloak checks it again.
 */
export function ReviewDialog({
  review,
  stale,
  busy,
  onRefresh,
  onSend,
  onClose,
}: {
  review: { request: SentRequest; earlier: ReviewMessage[]; costEstimate?: CloudCostEstimate | null } | null;
  stale: boolean;
  busy: boolean;
  onRefresh: () => void;
  onSend: () => void;
  onClose: () => void;
}) {
  return (
    <Modal open={review !== null} title="Review" subtitle={review?.request.destination} onClose={onClose} maxWidth="max-w-xl">
      {review && (
        <div className="space-y-3">
          {stale && (
            <div
              role="status"
              className="flex items-start gap-2 rounded-[9px] px-3 py-2.5 text-[12px]"
              style={{ background: "var(--status-amber-bg)", border: "1px solid var(--status-amber-border)" }}
            >
              <RefreshCw aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0" style={{ color: "var(--status-amber)" }} />
              <div className="space-y-0.5">
                <p className="font-semibold">Request updated</p>
                <p style={{ color: "var(--text-secondary)" }}>{REVIEW_CHANGED}</p>
              </div>
            </div>
          )}

          <RequestSections
            request={review.request}
            sent={false}
            earlier={review.earlier}
            costEstimate={review.costEstimate}
          />

          <div
            className="sticky bottom-0 -mx-5 -mb-5 flex items-center gap-2 px-5 py-3"
            style={{
              background: "var(--bg-card)",
              borderTop: "1px solid var(--border-hairline)",
            }}
          >
            <button type="button" className="cloak-btn-secondary" onClick={onClose}>
              Cancel
            </button>
            <button type="button" className="cloak-btn-secondary" disabled={busy} onClick={onRefresh}>
              Refresh
            </button>
            <button type="button" className="cloak-btn-primary ml-auto inline-flex items-center gap-1.5" disabled={busy} onClick={onSend}>
              <Send aria-hidden="true" className="h-3.5 w-3.5" />
              Send
            </button>
          </div>
        </div>
      )}
    </Modal>
  );
}

/** Compact Surplus Intelligence routing & savings badge under a reply, with a secret-free mismatch report button. */
export function SurplusReceiptLine({
  receipt,
  onAnnounce,
}: {
  receipt: SurplusTurnReceipt;
  onAnnounce?: (msg: string) => void;
}) {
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
    <div
      className="flex flex-wrap items-center justify-between gap-2 rounded-[7px] px-2.5 py-1.5 text-[11.5px]"
      style={
        receipt.modelMismatch
          ? {
              background: "var(--status-amber-bg)",
              border: "1px solid var(--status-amber-border)",
              color: "var(--status-amber)",
            }
          : {
              background: "var(--bg-card-subtle)",
              border: "1px solid var(--border-hairline)",
              color: "var(--text-secondary)",
            }
      }
    >
      <span className="inline-flex flex-wrap items-center gap-1.5">
        {receipt.modelMismatch ? (
          <AlertTriangle aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />
        ) : (
          <Sparkles aria-hidden="true" className="h-3.5 w-3.5 shrink-0" style={{ color: "var(--status-blue)" }} />
        )}
        <span className="font-medium" style={{ color: "var(--text-primary)" }}>
          Served by {receipt.provider ?? "Surplus"}
        </span>
        {receipt.costUsd !== null && (
          <span className="tabular-nums">· ${receipt.costUsd}</span>
        )}
        {receipt.discountPct !== null && receipt.discountPct > 0 && (
          <span className="font-semibold" style={{ color: "var(--status-green)" }}>
            · {Math.round(receipt.discountPct)}% saved
          </span>
        )}
        {receipt.modelMismatch && (
          <span>
            · Model mismatch ({receipt.actualModel ?? "different model"} instead of {receipt.requestedModel ?? "requested model"})
          </span>
        )}
      </span>
      {receipt.modelMismatch && (
        <button
          type="button"
          onClick={() => void copyMismatchReport()}
          className="cloak-btn-secondary inline-flex items-center gap-1 py-0.5 text-[11px]"
        >
          {copied ? (
            <>
              <Check aria-hidden="true" className="h-3 w-3" />
              Copied
            </>
          ) : (
            <>
              <Copy aria-hidden="true" className="h-3 w-3" />
              Copy mismatch report
            </>
          )}
        </button>
      )}
    </div>
  );
}

/**
 * What Cloak handed to the provider for one turn. `signature` is the NEAR reply's
 * result; `waiting` is true until the reply comes back. Key it by turn so the
 * export line starts empty for each turn.
 */
export function SentDialog({
  request,
  signature,
  surplusReceipt,
  restoredCount,
  waiting,
  onClose,
}: {
  request: SentRequest | undefined;
  signature: NearSignature | undefined;
  surplusReceipt?: SurplusTurnReceipt | null;
  restoredCount?: number;
  waiting: boolean;
  onClose: () => void;
}) {
  const [saved, setSaved] = useState<string | null>(null);

  const exportReceipt = async () => {
    if (!request) return;
    try {
      const digest = await cloakIpc.exportChatReceipt(
        request,
        signature ?? null,
        restoredCount ?? null,
      );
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
                  <p
                    className="flex items-center gap-1.5 text-[12.5px] font-semibold"
                    style={{ color: signatureVerified(signature) ? "var(--status-blue)" : "var(--status-red)" }}
                  >
                    <SignatureIcon signature={signature} className="h-3.5 w-3.5 shrink-0" />
                    {signatureTitle(signature)}
                  </p>
                  {signatureRows(signature).length > 0 && <DetailRows rows={signatureRows(signature)} mono />}
                </>
              ) : (
                <p className="text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
                  {waiting ? "Waiting" : "None"}
                </p>
              )}
            </Section>
          )}

          {request.route === "surplus" && surplusReceipt && (
            <Section title="Surplus routing receipt">
              <DetailRows
                rows={[
                  ["Provider", surplusReceipt.provider ?? "Surplus"],
                  ["Requested", surplusReceipt.requestedModel ?? request.model],
                  ["Served", surplusReceipt.actualModel ?? surplusReceipt.requestedModel ?? request.model],
                  ["Payment", surplusReceipt.paymentScheme ?? "api_key"],
                  ...(surplusReceipt.costUsd !== null
                    ? [["Cost", `$${surplusReceipt.costUsd}`] as [string, string]]
                    : []),
                  ...(surplusReceipt.discountPct !== null
                    ? [["Savings", `${Math.round(surplusReceipt.discountPct)}% vs list price`] as [string, string]]
                    : []),
                  ...(surplusReceipt.requestId
                    ? [["Request ID", surplusReceipt.requestId] as [string, string]]
                    : []),
                  ...(surplusReceipt.routingDecisionMs !== null
                    ? [["Routing time", `${surplusReceipt.routingDecisionMs} ms`] as [string, string]]
                    : []),
                ]}
                mono
              />
            </Section>
          )}

          <div
            className="flex items-center gap-3 pt-3"
            style={{ borderTop: "1px solid var(--border-hairline)" }}
          >
            <button
              type="button"
              className="cloak-btn-secondary"
              disabled={!isTauriRuntime()}
              onClick={() => void exportReceipt()}
            >
              Export Receipt…
            </button>
            {saved && (
              <span className="min-w-0 truncate text-[12px]" style={{ color: "var(--text-secondary)" }}>
                {saved}
              </span>
            )}
            <button type="button" className="cloak-btn-primary ml-auto" onClick={onClose}>
              Done
            </button>
          </div>
        </div>
      )}
    </Modal>
  );
}

/** A cloud provider a local answer can continue in, with the model it starts on. */
export interface ContinueOption {
  route: CloudRoute;
  model: string;
}

/** The local answer "Try a cloud model…" starts from. */
export interface ContinueSource {
  /** The local chat and its title. */
  chatId: string;
  title: string;
  /** The question the answer replied to, and the answer. */
  question: string;
  answer: string;
  /** The local chat had turns before this one. */
  earlierTurns: boolean;
  /** Files were attached to the question. */
  attachments: boolean;
}

/** What each provider promises, in plain words (`CloudContinuationSheet.label`, CloudRequestInspectorSheet.swift:549). */
const CONTINUE_DETAILS: Record<CloudRoute, string> = {
  near: "Encrypted to sealed, verified hardware. Uses your NEAR key.",
  venice: "Venice promises not to keep your messages. Uses your Venice key.",
  surplus: "Discounted zero-retention routing across 500+ models via isolated Base USDC or Surplus API key.",
  tempo: "Paid from your Tempo wallet.",
  zkapi:
    "Each message uses a fresh pass that can't be linked to your deposit or to each other. Sent through Tor.",
};

/** The question, and the local answer when asked for, as the Mac carries them (`CloudRequestInspector.swift:277`). */
function continuedText(question: string, answer: string | null): string {
  const excerpt = answer?.trim() ?? "";
  return excerpt === ""
    ? question.trim()
    : `${question.trim()}\n\nFor comparison, here is an earlier draft answer I want you to improve or check:\n${excerpt}`;
}

/**
 * Carries one local question into a new cloud chat linked to the local one
 * (`CloudContinuationSheet`, `CloudRequestInspectorSheet.swift:496`). `options`
 * are the providers the security profile allows; the request then opens for
 * review, and nothing is sent until the person presses Send there.
 */
export function ContinueDialog({
  source,
  options,
  nearKey,
  onAddNearKey,
  onContinue,
  onClose,
}: {
  source: ContinueSource | null;
  options: ContinueOption[];
  nearKey: boolean;
  onAddNearKey: () => void;
  onContinue: (option: ContinueOption, text: string) => void;
  onClose: () => void;
}) {
  return (
    <Modal open={source !== null} title="Cloud model" onClose={onClose} maxWidth="max-w-xl">
      {source && (
        <ContinueForm
          source={source}
          options={options}
          nearKey={nearKey}
          onAddNearKey={onAddNearKey}
          onContinue={onContinue}
          onClose={onClose}
        />
      )}
    </Modal>
  );
}

function ContinueForm({
  source,
  options,
  nearKey,
  onAddNearKey,
  onContinue,
  onClose,
}: {
  source: ContinueSource;
  options: ContinueOption[];
  nearKey: boolean;
  onAddNearKey: () => void;
  onContinue: (option: ContinueOption, text: string) => void;
  onClose: () => void;
}) {
  const [picked, setPicked] = useState<CloudRoute | null>(null);
  const [question, setQuestion] = useState(source.question);
  const [withAnswer, setWithAnswer] = useState(false);
  const chosen = options.find((option) => option.route === picked) ?? options[0];
  const hasAnswer = source.answer.trim() !== "";
  const notCopied = ["local notes", ...(source.earlierTurns ? ["earlier local turns"] : []), ...(source.attachments ? ["local attachments"] : [])];

  return (
    <div className="space-y-4">
      <Section title="Destination">
        <div role="radiogroup" aria-label="Destination" className="space-y-1.5">
          {options.map((option) => {
            const selected = option === chosen;
            return (
              <button
                key={option.route}
                type="button"
                role="radio"
                aria-checked={selected}
                onClick={() => setPicked(option.route)}
                className="flex w-full items-start gap-2 rounded-[8px] px-2.5 py-2 text-left cursor-pointer transition-colors duration-150 hover:bg-[var(--bg-hover)]"
                style={
                  selected
                    ? { background: "color-mix(in srgb, var(--status-blue) 10%, transparent)" }
                    : { background: "var(--bg-card)" }
                }
              >
                {selected ? (
                  <CheckCircle2 aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0" style={{ color: "var(--status-blue)" }} />
                ) : (
                  <Circle aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0" style={{ color: "var(--text-muted)" }} />
                )}
                <span className="min-w-0 space-y-0.5">
                  <span className={`block text-[12.5px] break-words ${selected ? "font-semibold" : "font-medium"}`}>
                    {DOOR_ROUTE_META[option.route].label}
                    {option.model !== "" && ` · ${option.model}`}
                  </span>
                  <span className="block text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
                    {CONTINUE_DETAILS[option.route]}
                  </span>
                </span>
              </button>
            );
          })}
          {/* Kept in place while another destination is picked, so a choice never changes the dialog's height. */}
          {!nearKey && options.some((option) => option.route === "near") && (
            <div
              className={`flex flex-wrap items-center gap-2 pt-1 text-[12px] ${chosen?.route === "near" ? "" : "invisible"}`}
              style={{ color: "var(--text-secondary)" }}
            >
              <KeyRound aria-hidden="true" className="h-3.5 w-3.5 shrink-0" style={{ color: "var(--status-amber)" }} />
              <span className="min-w-0 flex-1">Add your NEAR API key in Private Cloud before sending.</span>
              <button type="button" className="cloak-btn-secondary text-[11.5px]" onClick={onAddNearKey}>
                Add NEAR Key…
              </button>
            </div>
          )}
        </div>
      </Section>

      <Section title="Message">
        <label htmlFor="continue-question" className="sr-only">
          Message
        </label>
        <textarea
          id="continue-question"
          rows={4}
          value={question}
          onChange={(e) => setQuestion(e.target.value)}
          className="cloak-input w-full resize-none"
        />
        {hasAnswer && (
          <label className="inline-flex items-center gap-2 text-[12px] cursor-pointer">
            <input type="checkbox" checked={withAnswer} onChange={(e) => setWithAnswer(e.target.checked)} />
            <span>Include answer</span>
          </label>
        )}
        <div className="space-y-1 text-[12px]" style={{ color: "var(--text-secondary)" }}>
          <p>Your original local chat stays strictly on this PC.</p>
          <p>Not copied: {notCopied.join(", ")}.</p>
        </div>
      </Section>

      <div className="flex items-center gap-2 pt-3" style={{ borderTop: "1px solid var(--border-hairline)" }}>
        <button type="button" className="cloak-btn-secondary" onClick={onClose}>
          Cancel
        </button>
        <button
          type="button"
          className="cloak-btn-primary ml-auto inline-flex items-center gap-1.5"
          disabled={chosen === undefined || question.trim() === ""}
          onClick={() => chosen && onContinue(chosen, continuedText(question, withAnswer ? source.answer : null))}
        >
          <Eye aria-hidden="true" className="h-3.5 w-3.5" />
          Review…
        </button>
      </div>
    </div>
  );
}
