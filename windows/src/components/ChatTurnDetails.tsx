import { useCallback, useEffect, useState, type CSSProperties, type ReactNode } from "react";
import { Eye, LoaderCircle, RefreshCw, Send, ShieldAlert, ShieldCheck } from "lucide-react";
import { DOOR_ROUTE_META, type NearSignature, type ReviewMessage, type SentRequest } from "../types/cloak";
import { cloakIpc, isTauriRuntime } from "../lib/ipc";
import type { PendingTurn } from "../lib/chatHistory";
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

function Elapsed({ since }: { since: number }) {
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
export function PendingTurnRow({ pending, onShowSent }: { pending: PendingTurn; onShowSent: () => void }) {
  const [explaining, setExplaining] = useState(false);
  const local = pending.route === "local";
  const sending = pending.sentRequest !== undefined;

  return (
    <div className="flex h-8 items-center gap-2 px-1 text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
      <LoaderCircle aria-hidden="true" className="h-3.5 w-3.5 shrink-0 animate-spin" />
      <span role="status" className="relative">
        {local ? (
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
      {(local || sending) && <Elapsed since={pending.started} />}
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

/**
 * A request's destination, message, replacements, context and spending, in the
 * Mac's order. `sent` adds when it went out; `earlier` lists the earlier
 * messages a review shows as the provider receives them.
 */
function RequestSections({
  request,
  sent,
  earlier = [],
}: {
  request: SentRequest;
  sent: boolean;
  earlier?: ReviewMessage[];
}) {
  return (
    <>
      <Section title="Destination">
        <DetailRows
          rows={[
            ["Route", `${DOOR_ROUTE_META[request.route].label} · ${request.model}`],
            ["Transport", request.viaTor ? "Tor" : "Direct HTTPS"],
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
          ]}
        />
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
  review: { request: SentRequest; earlier: ReviewMessage[] } | null;
  stale: boolean;
  busy: boolean;
  onRefresh: () => void;
  onSend: () => void;
  onClose: () => void;
}) {
  return (
    <Modal open={review !== null} title="Review" subtitle={review?.request.destination} onClose={onClose} maxWidth="max-w-xl">
      {review && (
        <div className="space-y-4">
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

          <RequestSections request={review.request} sent={false} earlier={review.earlier} />

          <div className="flex items-center gap-2 pt-3" style={{ borderTop: "1px solid var(--border-hairline)" }}>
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

/**
 * What Cloak handed to the provider for one turn. `signature` is the NEAR reply's
 * result; `waiting` is true until the reply comes back. Key it by turn so the
 * export line starts empty for each turn.
 */
export function SentDialog({
  request,
  signature,
  waiting,
  onClose,
}: {
  request: SentRequest | undefined;
  signature: NearSignature | undefined;
  waiting: boolean;
  onClose: () => void;
}) {
  const [saved, setSaved] = useState<string | null>(null);

  const exportReceipt = async () => {
    if (!request) return;
    try {
      const digest = await cloakIpc.exportChatReceipt(request, signature ?? null);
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
