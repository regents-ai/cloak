import { useEffect, useId, useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  ArrowDownLeft,
  ArrowUpRight,
  CheckCircle2,
  Info,
  Loader2,
  Send,
  ShieldAlert,
} from "lucide-react";
import { Modal, StatusPill } from "./Controls";
import type {
  PoolBucketDto,
  ShieldedAction,
  ShieldedActionKind,
  ShieldedActivityEntryDto,
  ShieldedNoteDto,
  ShieldedOpenedDto,
  ShieldedProgressEventDto,
  ShieldedQuoteHandleDto,
  ShieldedSnapshotDto,
  ShieldedWalletNetwork,
  TransportMode,
} from "../types/shieldedWallet";
import {
  chainDisplayName,
  evaluatePrivacyHints,
  formatShieldedCeiling,
  formatShieldedEntry,
  formatShieldedUnits,
  networkKeyToChainId,
  parseShieldedAmount,
  shortShieldedAddress,
  summarizeTechnicalError,
} from "../lib/shieldedWallet";
import { shieldedWalletIpc } from "../lib/shieldedWalletIpc";

interface TokenChoice {
  id: string;
  address: string | null;
  symbol: string;
  decimals: number;
  balanceUnits: string;
}

const ACTION_COPY: Record<
  ShieldedActionKind,
  { title: string; verb: string; visibility: string }
> = {
  deposit: {
    title: "Shield funds",
    verb: "Shield",
    visibility:
      "Visible on Ethereum: your public address, the token, and the amount entering the pool.",
  },
  send: {
    title: "Private send",
    verb: "Send privately",
    visibility:
      "Visible on Ethereum: your public address paid gas. The amount, token, and 0zk recipient stay private.",
  },
  withdraw: {
    title: "Unshield funds",
    verb: "Unshield",
    visibility:
      "Visible on Ethereum: the destination 0x address, the token, and the withdrawn amount.",
  },
};

export function ShieldedWalletActionModal({
  open,
  kind,
  network,
  transportMode,
  opened,
  snapshot,
  buckets,
  recentActivity,
  notes,
  initialAmount,
  onClose,
  onCompleted,
  onAnnounce,
}: {
  open: boolean;
  kind: ShieldedActionKind;
  network: ShieldedWalletNetwork;
  transportMode: TransportMode;
  opened: ShieldedOpenedDto;
  snapshot: ShieldedSnapshotDto | null;
  buckets: PoolBucketDto[];
  recentActivity: ShieldedActivityEntryDto[];
  notes: ShieldedNoteDto[];
  initialAmount?: string;
  onClose: () => void;
  onCompleted: (nextSnapshot: ShieldedSnapshotDto) => void;
  onAnnounce: (msg: string) => void;
}) {
  const tokenFieldId = useId();
  const amountFieldId = useId();
  const amountErrorId = useId();
  const recipientFieldId = useId();
  const recipientErrorId = useId();
  const amountInputRef = useRef<HTMLInputElement | null>(null);
  const recipientInputRef = useRef<HTMLInputElement | null>(null);

  const tokens = useMemo<TokenChoice[]>(() => {
    if (!snapshot) return [];
    if (kind === "deposit") {
      return snapshot.public.map((t) => ({
        id: t.token ?? "ETH",
        address: t.token,
        symbol: t.symbol,
        decimals: t.decimals,
        balanceUnits: t.amount,
      }));
    }
    return snapshot.private.map((t) => ({
      id: t.token,
      address: t.token,
      symbol: t.symbol,
      decimals: t.decimals,
      balanceUnits: t.available,
    }));
  }, [kind, snapshot]);

  const [tokenId, setTokenId] = useState<string>("");
  const [amount, setAmount] = useState(initialAmount ?? "");
  const [recipient, setRecipient] = useState("");
  const [fieldError, setFieldError] = useState<{
    field: "amount" | "to" | "general";
    message: string;
  } | null>(null);
  const [quoting, setQuoting] = useState(false);
  const [review, setReview] = useState<{
    handle: ShieldedQuoteHandleDto;
    token: TokenChoice;
  } | null>(null);
  const [sending, setSending] = useState(false);
  const [sendStep, setSendStep] = useState<string | null>(null);
  const [confirmedHashes, setConfirmedHashes] = useState<string[]>([]);
  const prevOpenRef = useRef(false);
  const prevKindRef = useRef<ShieldedActionKind>(kind);

  // Reset modal session ONLY when opening (false -> true) or switching action kind,
  // never when `snapshot`/`tokens` updates after a confirmed send (preserves tx receipt).
  useEffect(() => {
    const justOpened = open && !prevOpenRef.current;
    const kindChanged = open && prevKindRef.current !== kind;
    prevOpenRef.current = open;
    prevKindRef.current = kind;
    if (!justOpened && !kindChanged) return;
    setTokenId(tokens[0]?.id ?? "");
    setAmount(initialAmount ?? "");
    setRecipient("");
    setFieldError(null);
    setReview(null);
    setSending(false);
    setSendStep(null);
    setConfirmedHashes([]);
  }, [open, kind, initialAmount]);

  useEffect(() => {
    if (open && !tokenId && tokens[0]) {
      setTokenId(tokens[0].id);
    }
  }, [open, tokenId, tokens]);

  useEffect(() => {
    if (!open) return;
    let active = true;
    let unlisten = () => {};
    void shieldedWalletIpc
      .onProgress((evt: ShieldedProgressEventDto) => {
        if (active && evt.kind === "step") {
          setSendStep(evt.step);
        }
      })
      .then((fn) => {
        if (active) unlisten = fn;
        else fn();
      });
    return () => {
      active = false;
      unlisten();
    };
  }, [open]);

  const selectedToken = tokens.find((t) => t.id === tokenId) ?? tokens[0] ?? null;
  const parsedAmount = selectedToken
    ? parseShieldedAmount(amount, selectedToken.decimals)
    : null;

  const hints = useMemo(() => {
    if (!selectedToken) return [];
    return evaluatePrivacyHints({
      kind,
      symbol: selectedToken.symbol,
      decimals: selectedToken.decimals,
      amountUnits: parsedAmount?.ok ? parsedAmount.units ?? null : null,
      transportMode,
      buckets,
      recentActivity,
      notes,
    });
  }, [selectedToken, kind, parsedAmount, transportMode, buckets, recentActivity, notes]);

  const onlineAllowed =
    transportMode === "tor" || transportMode === "directDegraded";
  const copy = ACTION_COPY[kind];

  const handleRequestQuote = async (e: React.FormEvent) => {
    e.preventDefault();
    if (quoting || sending || review || confirmedHashes.length > 0) return;
    setFieldError(null);

    if (!onlineAllowed) {
      setFieldError({
        field: "general",
        message:
          transportMode === "torRequiredUnavailable"
            ? "Start Tor in Private Cloud before quoting or broadcasting."
            : "Allowed connections is set to Local PC only. Switch to zkAPI only (with Tor) or Cloud allowed to continue.",
      });
      return;
    }
    if (!selectedToken) {
      setFieldError({
        field: "general",
        message: "Sync the wallet first to load available token balances.",
      });
      return;
    }

    const parsed = parseShieldedAmount(amount, selectedToken.decimals);
    if (!parsed.ok || !parsed.units) {
      const msg =
        parsed.reason === "tooPrecise"
          ? `Use at most ${selectedToken.decimals} decimal places for ${selectedToken.symbol}.`
          : parsed.reason === "zero"
            ? "Enter an amount greater than zero."
            : "Enter a valid numeric amount.";
      setFieldError({ field: "amount", message: msg });
      amountInputRef.current?.focus();
      return;
    }

    const trimmedTo = recipient.trim();
    if (kind !== "deposit" && !trimmedTo) {
      setFieldError({
        field: "to",
        message:
          kind === "send"
            ? "Enter the recipient’s private 0zk address."
            : "Enter the destination public 0x address.",
      });
      recipientInputRef.current?.focus();
      return;
    }

    const action: ShieldedAction =
      kind === "deposit"
        ? { kind: "deposit", token: selectedToken.address, amount: parsed.units }
        : kind === "send"
          ? {
              kind: "send",
              token: selectedToken.address,
              amount: parsed.units,
              to: trimmedTo,
            }
          : {
              kind: "withdraw",
              token: selectedToken.address,
              amount: parsed.units,
              to: trimmedTo,
            };

    setQuoting(true);
    try {
      const handle = await shieldedWalletIpc.quote(action);
      setReview({ handle, token: selectedToken });
    } catch (err) {
      setFieldError({ field: "general", message: String(err) });
    } finally {
      setQuoting(false);
    }
  };

  const handleConfirmSend = async () => {
    if (!review || sending || confirmedHashes.length > 0) return;
    setFieldError(null);
    setSending(true);
    setSendStep("proving");
    try {
      const sent = await shieldedWalletIpc.send(review.handle.quoteId);
      setConfirmedHashes(sent.transactions);
      onCompleted(sent.snapshot);
      onAnnounce(`${copy.title} confirmed on-chain`);
    } catch (err) {
      setFieldError({ field: "general", message: String(err) });
    } finally {
      setSending(false);
      setSendStep(null);
    }
  };

  const stepLabel =
    sendStep === "proving"
      ? "Generating zero-knowledge proof…"
      : sendStep === "sending"
        ? "Broadcasting transaction…"
        : sendStep === "confirming"
          ? "Waiting for confirmation…"
          : "Working…";

  const ActionIcon =
    kind === "deposit"
      ? ArrowDownLeft
      : kind === "send"
        ? Send
        : ArrowUpRight;

  return (
    <Modal
      open={open}
      onClose={() => {
        if (!sending) onClose();
      }}
      title={copy.title}
      subtitle={
        network === "testChain"
          ? "Test chain · Test funds only"
          : network === "sepolia"
            ? "Sepolia testnet"
            : `${chainDisplayName(networkKeyToChainId(network))} mainnet`
      }
      maxWidth="max-w-lg"
    >
      {confirmedHashes.length > 0 ? (
        <div className="space-y-4">
          <div
            className="flex items-start gap-2.5 rounded-[8px] p-3"
            style={{
              background: "var(--status-green-bg)",
              border: "1px solid var(--status-green-border)",
            }}
          >
            <CheckCircle2
              aria-hidden="true"
              className="mt-0.5 h-4 w-4 shrink-0"
              style={{ color: "var(--status-green)" }}
            />
            <div className="space-y-1 text-[12.5px]">
              <p className="font-semibold" style={{ color: "var(--status-green)" }}>
                Confirmed
              </p>
              <p style={{ color: "var(--text-secondary)" }}>
                Your shielded wallet snapshot has been updated.
              </p>
            </div>
          </div>

          <div className="space-y-2">
            <p className="text-[12px] font-medium" style={{ color: "var(--text-secondary)" }}>
              Transaction hash
            </p>
            {confirmedHashes.map((hash) => (
              <div
                key={hash}
                className="flex items-center justify-between gap-2 rounded-[6px] px-3 py-2"
                style={{
                  background: "var(--bg-card-subtle)",
                  border: "1px solid var(--border-hairline)",
                }}
              >
                <code className="font-mono-cloak text-[12px] truncate" title={hash}>
                  {shortShieldedAddress(hash)}
                </code>
                <button
                  type="button"
                  className="cloak-btn-secondary"
                  onClick={async () => {
                    await shieldedWalletIpc.copySecret(hash, true);
                    onAnnounce("Transaction hash copied (auto-clears in 30s)");
                  }}
                >
                  Copy
                </button>
              </div>
            ))}
          </div>

          <div className="flex justify-end pt-1">
            <button type="button" className="cloak-btn-primary" onClick={onClose}>
              Done
            </button>
          </div>
        </div>
      ) : review ? (
        <div className="space-y-4">
          <dl
            className="divide-y rounded-[8px] text-[13px]"
            style={{
              background: "var(--bg-card-subtle)",
              border: "1px solid var(--border-hairline)",
            }}
          >
            <div className="flex items-center justify-between gap-3 px-3.5 py-2.5">
              <dt style={{ color: "var(--text-secondary)" }}>Amount</dt>
              <dd className="font-semibold tabular-nums">
                {formatShieldedUnits(
                  review.handle.quote.action.amount,
                  review.token.decimals,
                  review.token.symbol
                )}
              </dd>
            </div>
            <div className="space-y-1.5 px-3.5 py-2.5">
              <div className="flex items-center justify-between gap-2">
                <dt style={{ color: "var(--text-secondary)" }}>Destination</dt>
                <button
                  type="button"
                  className="cloak-btn-secondary py-0.5 px-2 text-[11px]"
                  onClick={async () => {
                    const destAddr =
                      kind === "deposit"
                        ? opened.privateAddress
                        : "to" in review.handle.quote.action
                          ? review.handle.quote.action.to
                          : "";
                    if (!destAddr) return;
                    await shieldedWalletIpc.copySecret(destAddr, false);
                    onAnnounce("Destination address copied (auto-clears in 30s)");
                  }}
                >
                  Copy
                </button>
              </div>
              <dd className="font-mono-cloak text-[11.5px] leading-relaxed [overflow-wrap:anywhere] select-all">
                {kind === "deposit"
                  ? opened.privateAddress
                  : "to" in review.handle.quote.action
                    ? review.handle.quote.action.to
                    : ""}
              </dd>
            </div>
            {review.handle.quote.protocolFee !== "0" && (
              <div className="flex items-center justify-between gap-3 px-3.5 py-2.5">
                <dt style={{ color: "var(--text-secondary)" }}>Protocol fee</dt>
                <dd className="tabular-nums">
                  {formatShieldedUnits(
                    review.handle.quote.protocolFee,
                    review.token.decimals,
                    review.token.symbol
                  )}
                </dd>
              </div>
            )}
            <div className="flex items-center justify-between gap-3 px-3.5 py-2.5">
              <dt style={{ color: "var(--text-secondary)" }}>Network fee</dt>
              <dd className="tabular-nums">
                Up to{" "}
                {formatShieldedCeiling(review.handle.quote.networkFee, 18, "ETH")}
              </dd>
            </div>
            <div className="flex items-center justify-between gap-3 px-3.5 py-2.5">
              <dt className="font-medium">Arrives</dt>
              <dd className="font-semibold tabular-nums">
                {formatShieldedUnits(
                  review.handle.quote.arrives,
                  review.token.decimals,
                  review.token.symbol
                )}
              </dd>
            </div>
          </dl>

          <p className="text-[12px] leading-relaxed" style={{ color: "var(--text-secondary)" }}>
            {copy.visibility}
          </p>

          {hints.length > 0 && <PrivacyHintsList hints={hints} />}

          {fieldError && (() => {
            const formatted = summarizeTechnicalError(fieldError.message);
            return (
              <div
                role="alert"
                className="flex items-start gap-2 rounded-[8px] p-3 text-[12.5px]"
                style={{
                  background: "var(--status-red-bg)",
                  border: "1px solid var(--status-red-border)",
                  color: "var(--status-red)",
                }}
              >
                <AlertTriangle aria-hidden="true" className="mt-0.5 h-4 w-4 shrink-0" />
                <div className="min-w-0 flex-1 space-y-1.5 [overflow-wrap:anywhere]">
                  <p>{formatted.summary}</p>
                  {formatted.detail && (
                    <details className="text-[11.5px]">
                      <summary className="cursor-pointer underline">Technical details</summary>
                      <pre
                        className="mt-1.5 max-h-28 overflow-auto rounded p-2 font-mono-cloak text-[11px] whitespace-pre-wrap [overflow-wrap:anywhere]"
                        style={{ background: "var(--bg-card)", color: "var(--text-secondary)" }}
                      >
                        {formatted.detail}
                      </pre>
                    </details>
                  )}
                </div>
              </div>
            );
          })()}

          <div
            className="sticky bottom-0 -mx-5 -mb-5 flex items-center justify-between gap-3 px-5 py-3"
            style={{
              background: "var(--bg-card)",
              borderTop: "1px solid var(--border-hairline)",
            }}
          >
            <div role="status" aria-live="polite" className="text-[12px] flex items-center gap-2">
              {sending && (
                <>
                  <Loader2 aria-hidden="true" className="h-3.5 w-3.5 animate-spin" />
                  <span style={{ color: "var(--text-secondary)" }}>{stepLabel}</span>
                </>
              )}
            </div>
            <div className="flex items-center gap-2">
              <button
                type="button"
                className="cloak-btn-secondary"
                disabled={sending}
                onClick={() => {
                  setReview(null);
                  setFieldError(null);
                }}
              >
                Back
              </button>
              <button
                type="button"
                className="cloak-btn-primary inline-flex items-center gap-1.5"
                disabled={sending || !onlineAllowed}
                onClick={() => void handleConfirmSend()}
              >
                <ActionIcon aria-hidden="true" className="h-3.5 w-3.5" />
                <span>{sending ? "Sending…" : copy.verb}</span>
              </button>
            </div>
          </div>
        </div>
      ) : (
        <form onSubmit={(e) => void handleRequestQuote(e)} className="space-y-4" noValidate>
          <div className="space-y-1.5">
            <label htmlFor={tokenFieldId} className="block text-[12.5px] font-medium">
              Token
            </label>
            {tokens.length === 0 ? (
              <p className="text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
                Sync the wallet first to load available balances.
              </p>
            ) : (
              <select
                id={tokenFieldId}
                value={selectedToken?.id ?? ""}
                onChange={(e) => setTokenId(e.target.value)}
                className="cloak-input w-full"
              >
                {tokens.map((t) => (
                  <option key={t.id} value={t.id}>
                    {t.symbol} — Available{" "}
                    {formatShieldedUnits(t.balanceUnits, t.decimals, t.symbol)}
                  </option>
                ))}
              </select>
            )}
          </div>

          <div className="space-y-1.5">
            <div className="flex items-center justify-between gap-2">
              <label htmlFor={amountFieldId} className="text-[12.5px] font-medium">
                Amount
              </label>
              {selectedToken && (
                <button
                  type="button"
                  className="text-[12px] font-medium underline underline-offset-2 cursor-pointer"
                  style={{ color: "var(--text-secondary)" }}
                  onClick={() =>
                    setAmount(
                      formatShieldedEntry(selectedToken.balanceUnits, selectedToken.decimals)
                    )
                  }
                >
                  Max ({formatShieldedUnits(selectedToken.balanceUnits, selectedToken.decimals, selectedToken.symbol)})
                </button>
              )}
            </div>
            <input
              ref={amountInputRef}
              id={amountFieldId}
              name="amount"
              type="text"
              inputMode="decimal"
              autoComplete="off"
              data-autofocus="true"
              value={amount}
              onChange={(e) => {
                setAmount(e.target.value);
                if (fieldError?.field === "amount") setFieldError(null);
              }}
              aria-invalid={fieldError?.field === "amount" ? "true" : undefined}
              aria-describedby={fieldError?.field === "amount" ? amountErrorId : undefined}
              placeholder="0.00"
              className="cloak-input w-full tabular-nums"
            />
            {fieldError?.field === "amount" && (
              <p id={amountErrorId} className="text-[12px]" style={{ color: "var(--status-red)" }}>
                {fieldError.message}
              </p>
            )}
          </div>

          {kind !== "deposit" && (
            <div className="space-y-1.5">
              <div className="flex items-center justify-between gap-2">
                <label htmlFor={recipientFieldId} className="text-[12.5px] font-medium">
                  Recipient
                </label>
                {kind === "withdraw" && opened.publicAddress && (
                  <button
                    type="button"
                    className="text-[12px] font-medium underline underline-offset-2 cursor-pointer"
                    style={{ color: "var(--text-secondary)" }}
                    onClick={() => setRecipient(opened.publicAddress ?? "")}
                  >
                    Use my public address
                  </button>
                )}
              </div>
              <input
                ref={recipientInputRef}
                id={recipientFieldId}
                name="recipient"
                type="text"
                autoComplete="off"
                value={recipient}
                onChange={(e) => {
                  setRecipient(e.target.value);
                  if (fieldError?.field === "to") setFieldError(null);
                }}
                aria-invalid={fieldError?.field === "to" ? "true" : undefined}
                aria-describedby={fieldError?.field === "to" ? recipientErrorId : undefined}
                placeholder={kind === "send" ? "0zk…" : "0x…"}
                className="cloak-input font-mono-cloak w-full text-[12.5px]"
              />
              {fieldError?.field === "to" && (
                <p
                  id={recipientErrorId}
                  className="text-[12px]"
                  style={{ color: "var(--status-red)" }}
                >
                  {fieldError.message}
                </p>
              )}
            </div>
          )}

          {/* Inline non-blocking Privacy Hints */}
          {hints.length > 0 && <PrivacyHintsList hints={hints} />}

          {fieldError?.field === "general" && (
            <div
              role="alert"
              className="flex items-start gap-2 rounded-[8px] p-3 text-[12.5px]"
              style={{
                background: "var(--status-red-bg)",
                border: "1px solid var(--status-red-border)",
                color: "var(--status-red)",
              }}
            >
              <AlertTriangle aria-hidden="true" className="mt-0.5 h-4 w-4 shrink-0" />
              <span>{fieldError.message}</span>
            </div>
          )}

          <div className="flex items-center justify-between gap-3 pt-1">
            <StatusPill
              tone={
                transportMode === "tor"
                  ? "green"
                  : transportMode === "directDegraded"
                    ? "amber"
                    : "neutral"
              }
            >
              {transportMode === "tor"
                ? "Tor SOCKS5"
                : transportMode === "directDegraded"
                  ? "Direct · Degraded"
                  : "Offline"}
            </StatusPill>
            <div className="flex items-center gap-2">
              <button type="button" className="cloak-btn-secondary" onClick={onClose}>
                Cancel
              </button>
              <button
                type="submit"
                className="cloak-btn-primary inline-flex items-center gap-1.5"
                disabled={quoting}
              >
                {quoting && <Loader2 aria-hidden="true" className="h-3.5 w-3.5 animate-spin" />}
                <span>{quoting ? "Quoting…" : "Review quote"}</span>
              </button>
            </div>
          </div>
        </form>
      )}
    </Modal>
  );
}

function PrivacyHintsList({
  hints,
}: {
  hints: ReturnType<typeof evaluatePrivacyHints>;
}) {
  return (
    <section
      aria-label="Privacy hints"
      className="space-y-2 rounded-[8px] p-3"
      style={{
        background: "var(--bg-card-subtle)",
        border: "1px solid var(--border-hairline)",
      }}
    >
      <div className="flex items-center justify-between gap-2">
        <p className="text-[11.5px] font-semibold" style={{ color: "var(--text-secondary)" }}>
          Privacy hints (non-blocking)
        </p>
        <span className="text-[11px] tabular-nums" style={{ color: "var(--text-muted)" }}>
          {hints.length} {hints.length === 1 ? "note" : "notes"}
        </span>
      </div>
      <ul className="space-y-2">
        {hints.map((hint) => {
          const isCaution = hint.severity === "caution";
          return (
            <li
              key={hint.id}
              className="flex items-start gap-2 rounded-[6px] p-2.5 text-[12px]"
              style={
                isCaution
                  ? {
                      background: "var(--status-amber-bg)",
                      border: "1px solid var(--status-amber-border)",
                    }
                  : {
                      background: "var(--bg-card)",
                      border: "1px solid var(--border-hairline)",
                    }
              }
            >
              {isCaution ? (
                <ShieldAlert
                  aria-hidden="true"
                  className="mt-0.5 h-3.5 w-3.5 shrink-0"
                  style={{ color: "var(--status-amber)" }}
                />
              ) : (
                <Info
                  aria-hidden="true"
                  className="mt-0.5 h-3.5 w-3.5 shrink-0"
                  style={{ color: "var(--text-secondary)" }}
                />
              )}
              <div className="space-y-0.5 min-w-0">
                <p
                  className="font-semibold leading-snug"
                  style={{
                    color: isCaution ? "var(--status-amber)" : "var(--text-primary)",
                  }}
                >
                  {hint.title}
                </p>
                <p className="leading-relaxed" style={{ color: "var(--text-secondary)" }}>
                  {hint.detail}
                </p>
              </div>
            </li>
          );
        })}
      </ul>
    </section>
  );
}
