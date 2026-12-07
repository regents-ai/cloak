import { useEffect, useId, useMemo, useRef, useState } from "react";
import { ArrowDownLeft, ArrowUpRight, Loader2, Send } from "lucide-react";
import { Modal, StatusPill } from "./Controls";
import { AlertBanner, FormRow, PrivacyHintsList, SubtlePanel, TechnicalErrorBanner } from "./primitives";
import type {
  PoolBucketDto, ShieldedAction, ShieldedActionKind, ShieldedActivityEntryDto, ShieldedNoteDto,
  ShieldedOpenedDto, ShieldedProgressEventDto, ShieldedQuoteHandleDto, ShieldedSnapshotDto,
  ShieldedWalletNetwork, TransportMode,
} from "../types/shieldedWallet";
import {
  chainDisplayName, evaluatePrivacyHints, formatShieldedCeiling, formatShieldedEntry,
  formatShieldedUnits, networkKeyToChainId, parseShieldedAmount, shortShieldedAddress,
} from "../lib/shieldedWallet";
import { shieldedWalletIpc } from "../lib/shieldedWalletIpc";

interface TokenChoice { id: string; address: string | null; symbol: string; decimals: number; balanceUnits: string }

const ACTION_COPY: Record<ShieldedActionKind, { title: string; verb: string; visibility: string }> = {
  deposit: {
    title: "Shield funds", verb: "Shield",
    visibility: "Visible on Ethereum: your public address, the token, and the amount entering the pool.",
  },
  send: {
    title: "Private send", verb: "Send privately",
    visibility: "Visible on Ethereum: your public address paid gas. The amount, token, and 0zk recipient stay private.",
  },
  withdraw: {
    title: "Unshield funds", verb: "Unshield",
    visibility: "Visible on Ethereum: the destination 0x address, the token, and the withdrawn amount.",
  },
};

const STEP_LABELS: Record<string, string> = {
  proving: "Generating zero-knowledge proof…",
  sending: "Broadcasting transaction…",
  confirming: "Waiting for confirmation…",
};

export function ShieldedWalletActionModal({
  open, kind, network, transportMode, opened, snapshot, buckets, recentActivity, notes,
  initialAmount, onClose, onCompleted, onAnnounce,
}: {
  open: boolean; kind: ShieldedActionKind; network: ShieldedWalletNetwork; transportMode: TransportMode;
  opened: ShieldedOpenedDto; snapshot: ShieldedSnapshotDto | null; buckets: PoolBucketDto[];
  recentActivity: ShieldedActivityEntryDto[]; notes: ShieldedNoteDto[]; initialAmount?: string;
  onClose: () => void; onCompleted: (nextSnapshot: ShieldedSnapshotDto) => void; onAnnounce: (msg: string) => void;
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
    return kind === "deposit"
      ? snapshot.public.map((t) => ({ id: t.token ?? "ETH", address: t.token, symbol: t.symbol, decimals: t.decimals, balanceUnits: t.amount }))
      : snapshot.private.map((t) => ({ id: t.token, address: t.token, symbol: t.symbol, decimals: t.decimals, balanceUnits: t.available }));
  }, [kind, snapshot]);

  const [tokenId, setTokenId] = useState("");
  const [amount, setAmount] = useState(initialAmount ?? "");
  const [recipient, setRecipient] = useState("");
  const [fieldError, setFieldError] = useState<{ field: "amount" | "to" | "general"; message: string } | null>(null);
  const [quoting, setQuoting] = useState(false);
  const [review, setReview] = useState<{ handle: ShieldedQuoteHandleDto; token: TokenChoice } | null>(null);
  const [sending, setSending] = useState(false);
  const [sendStep, setSendStep] = useState<string | null>(null);
  const [confirmedHashes, setConfirmedHashes] = useState<string[]>([]);
  const prevOpenRef = useRef(false);
  const prevKindRef = useRef<ShieldedActionKind>(kind);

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
    if (open && !tokenId && tokens[0]) setTokenId(tokens[0].id);
  }, [open, tokenId, tokens]);

  useEffect(() => {
    if (!open) return;
    let active = true;
    let unlisten = () => {};
    void shieldedWalletIpc.onProgress((evt: ShieldedProgressEventDto) => {
      if (active && evt.kind === "step") setSendStep(evt.step);
    }).then((fn) => { if (active) unlisten = fn; else fn(); });
    return () => { active = false; unlisten(); };
  }, [open]);

  const selectedToken = tokens.find((t) => t.id === tokenId) ?? tokens[0] ?? null;
  const parsedAmount = selectedToken ? parseShieldedAmount(amount, selectedToken.decimals) : null;

  const hints = useMemo(() => {
    if (!selectedToken) return [];
    return evaluatePrivacyHints({
      kind, symbol: selectedToken.symbol, decimals: selectedToken.decimals,
      amountUnits: parsedAmount?.ok ? parsedAmount.units ?? null : null,
      transportMode, buckets, recentActivity, notes,
    });
  }, [selectedToken, kind, parsedAmount, transportMode, buckets, recentActivity, notes]);

  const onlineAllowed = transportMode === "tor" || transportMode === "directDegraded";
  const copy = ACTION_COPY[kind];

  const handleRequestQuote = async (e: React.FormEvent) => {
    e.preventDefault();
    if (quoting || sending || review || confirmedHashes.length > 0) return;
    setFieldError(null);
    if (!onlineAllowed) {
      return setFieldError({
        field: "general",
        message: transportMode === "torRequiredUnavailable"
          ? "Start Tor in Private Cloud before quoting or broadcasting."
          : "Allowed connections is set to Local PC only. Switch to zkAPI only (with Tor) or Cloud allowed to continue.",
      });
    }
    if (!selectedToken) return setFieldError({ field: "general", message: "Sync the wallet first to load available token balances." });

    const parsed = parseShieldedAmount(amount, selectedToken.decimals);
    if (!parsed.ok || !parsed.units) {
      setFieldError({
        field: "amount",
        message: parsed.reason === "tooPrecise" ? `Use at most ${selectedToken.decimals} decimal places for ${selectedToken.symbol}.`
          : parsed.reason === "zero" ? "Enter an amount greater than zero." : "Enter a valid numeric amount.",
      });
      amountInputRef.current?.focus();
      return;
    }

    const trimmedTo = recipient.trim();
    if (kind !== "deposit" && !trimmedTo) {
      setFieldError({
        field: "to",
        message: kind === "send" ? "Enter the recipient’s private 0zk address." : "Enter the destination public 0x address.",
      });
      recipientInputRef.current?.focus();
      return;
    }

    const action: ShieldedAction = kind === "deposit"
      ? { kind: "deposit", token: selectedToken.address, amount: parsed.units }
      : { kind, token: selectedToken.address, amount: parsed.units, to: trimmedTo };

    setQuoting(true);
    try {
      setReview({ handle: await shieldedWalletIpc.quote(action), token: selectedToken });
    } catch (err) {
      setFieldError({ field: "general", message: String(err) });
    } finally {
      setQuoting(false);
    }
  };

  const handleConfirmSend = async () => {
    if (!review || sending || confirmedHashes.length > 0) return;
    setFieldError(null); setSending(true); setSendStep("proving");
    try {
      const sent = await shieldedWalletIpc.send(review.handle.quoteId);
      setConfirmedHashes(sent.transactions);
      onCompleted(sent.snapshot);
      onAnnounce(`${copy.title} confirmed on-chain`);
    } catch (err) {
      setFieldError({ field: "general", message: String(err) });
    } finally {
      setSending(false); setSendStep(null);
    }
  };

  const ActionIcon = kind === "deposit" ? ArrowDownLeft : kind === "send" ? Send : ArrowUpRight;
  const destAddr = review
    ? (kind === "deposit" ? opened.privateAddress : "to" in review.handle.quote.action ? review.handle.quote.action.to : "")
    : "";

  return (
    <Modal open={open} onClose={() => { if (!sending) onClose(); }} title={copy.title}
      subtitle={network === "testChain" ? "Test chain · Test funds only" : network === "sepolia" ? "Sepolia testnet" : `${chainDisplayName(networkKeyToChainId(network))} mainnet`}
      maxWidth="max-w-lg">
      {confirmedHashes.length > 0 ? (
        <div className="space-y-4">
          <AlertBanner tone="ok" title="Confirmed">
            <p className="text-sec">Your shielded wallet snapshot has been updated.</p>
          </AlertBanner>
          <div className="space-y-2">
            <p className="text-[12px] font-medium text-sec">Transaction hash</p>
            {confirmedHashes.map((hash) => (
              <SubtlePanel key={hash} className="flex items-center justify-between gap-2 rounded-[6px] px-3 py-2">
                <code className="font-mono-cloak text-[12px] truncate" title={hash}>{shortShieldedAddress(hash)}</code>
                <button type="button" className="cloak-btn-secondary" onClick={async () => {
                  await shieldedWalletIpc.copySecret(hash, true);
                  onAnnounce("Transaction hash copied (auto-clears in 30s)");
                }}>Copy</button>
              </SubtlePanel>
            ))}
          </div>
          <div className="flex justify-end pt-1">
            <button type="button" className="cloak-btn-primary" onClick={onClose}>Done</button>
          </div>
        </div>
      ) : review ? (
        <div className="space-y-4">
          <dl className="divide-y divide-hairline rounded-[8px] bg-subtle border border-hairline text-[13px]">
            <div className="flex items-center justify-between gap-3 px-3.5 py-2.5">
              <dt className="text-sec">Amount</dt>
              <dd className="font-semibold tabular-nums">{formatShieldedUnits(review.handle.quote.action.amount, review.token.decimals, review.token.symbol)}</dd>
            </div>
            <div className="space-y-1.5 px-3.5 py-2.5">
              <div className="flex items-center justify-between gap-2">
                <dt className="text-sec">Destination</dt>
                <button type="button" className="cloak-btn-secondary py-0.5 px-2 text-[11px]" onClick={async () => {
                  if (!destAddr) return;
                  await shieldedWalletIpc.copySecret(destAddr, false);
                  onAnnounce("Destination address copied (auto-clears in 30s)");
                }}>Copy</button>
              </div>
              <dd className="font-mono-cloak text-[11.5px] leading-relaxed [overflow-wrap:anywhere] select-all">{destAddr}</dd>
            </div>
            {review.handle.quote.protocolFee !== "0" && (
              <div className="flex items-center justify-between gap-3 px-3.5 py-2.5">
                <dt className="text-sec">Protocol fee</dt>
                <dd className="tabular-nums">{formatShieldedUnits(review.handle.quote.protocolFee, review.token.decimals, review.token.symbol)}</dd>
              </div>
            )}
            <div className="flex items-center justify-between gap-3 px-3.5 py-2.5">
              <dt className="text-sec">Network fee</dt>
              <dd className="tabular-nums">Up to {formatShieldedCeiling(review.handle.quote.networkFee, 18, "ETH")}</dd>
            </div>
            <div className="flex items-center justify-between gap-3 px-3.5 py-2.5">
              <dt className="font-medium">Arrives</dt>
              <dd className="font-semibold tabular-nums">{formatShieldedUnits(review.handle.quote.arrives, review.token.decimals, review.token.symbol)}</dd>
            </div>
          </dl>

          <p className="text-[12px] leading-relaxed text-sec">{copy.visibility}</p>
          <PrivacyHintsList hints={hints} title="Privacy hints (non-blocking)" />
          <TechnicalErrorBanner error={fieldError?.message ?? null} />

          <div className="sticky bottom-0 -mx-5 -mb-5 flex items-center justify-between gap-3 bg-card border-t border-hairline px-5 py-3">
            <div role="status" aria-live="polite" className="text-[12px] flex items-center gap-2">
              {sending && (
                <>
                  <Loader2 aria-hidden="true" className="h-3.5 w-3.5 animate-spin" />
                  <span className="text-sec">{(sendStep && STEP_LABELS[sendStep]) || "Working…"}</span>
                </>
              )}
            </div>
            <div className="flex items-center gap-2">
              <button type="button" className="cloak-btn-secondary" disabled={sending} onClick={() => { setReview(null); setFieldError(null); }}>Back</button>
              <button type="button" className="cloak-btn-primary inline-flex items-center gap-1.5" disabled={sending || !onlineAllowed} onClick={() => void handleConfirmSend()}>
                <ActionIcon aria-hidden="true" className="h-3.5 w-3.5" />
                <span>{sending ? "Sending…" : copy.verb}</span>
              </button>
            </div>
          </div>
        </div>
      ) : (
        <form onSubmit={(e) => void handleRequestQuote(e)} className="space-y-4" noValidate>
          <FormRow label="Token" htmlFor={tokenFieldId}>
            {tokens.length === 0 ? (
              <p className="text-[12.5px] text-sec">Sync the wallet first to load available balances.</p>
            ) : (
              <select id={tokenFieldId} value={selectedToken?.id ?? ""} onChange={(e) => setTokenId(e.target.value)} className="cloak-input w-full">
                {tokens.map((t) => (
                  <option key={t.id} value={t.id}>{t.symbol} — Available {formatShieldedUnits(t.balanceUnits, t.decimals, t.symbol)}</option>
                ))}
              </select>
            )}
          </FormRow>

          <FormRow
            label="Amount"
            htmlFor={amountFieldId}
            actions={selectedToken && (
              <button type="button" className="text-[12px] font-medium underline underline-offset-2 cursor-pointer text-sec"
                onClick={() => setAmount(formatShieldedEntry(selectedToken.balanceUnits, selectedToken.decimals))}>
                Max ({formatShieldedUnits(selectedToken.balanceUnits, selectedToken.decimals, selectedToken.symbol)})
              </button>
            )}
          >
            <input ref={amountInputRef} id={amountFieldId} name="amount" type="text" inputMode="decimal" autoComplete="off" data-autofocus="true"
              value={amount} onChange={(e) => { setAmount(e.target.value); if (fieldError?.field === "amount") setFieldError(null); }}
              aria-invalid={fieldError?.field === "amount" ? "true" : undefined}
              aria-describedby={fieldError?.field === "amount" ? amountErrorId : undefined}
              placeholder="0.00" className="cloak-input w-full tabular-nums" />
            {fieldError?.field === "amount" && <p id={amountErrorId} className="text-[12px] text-err">{fieldError.message}</p>}
          </FormRow>

          {kind !== "deposit" && (
            <FormRow
              label="Recipient"
              htmlFor={recipientFieldId}
              actions={kind === "withdraw" && opened.publicAddress && (
                <button type="button" className="text-[12px] font-medium underline underline-offset-2 cursor-pointer text-sec"
                  onClick={() => setRecipient(opened.publicAddress ?? "")}>
                  Use my public address
                </button>
              )}
            >
              <input ref={recipientInputRef} id={recipientFieldId} name="recipient" type="text" autoComplete="off" value={recipient}
                onChange={(e) => { setRecipient(e.target.value); if (fieldError?.field === "to") setFieldError(null); }}
                aria-invalid={fieldError?.field === "to" ? "true" : undefined}
                aria-describedby={fieldError?.field === "to" ? recipientErrorId : undefined}
                placeholder={kind === "send" ? "0zk…" : "0x…"} className="cloak-input font-mono-cloak w-full text-[12.5px]" />
              {fieldError?.field === "to" && <p id={recipientErrorId} className="text-[12px] text-err">{fieldError.message}</p>}
            </FormRow>
          )}

          <PrivacyHintsList hints={hints} title="Privacy hints (non-blocking)" />
          {fieldError?.field === "general" && <AlertBanner tone="err" role="alert"><span>{fieldError.message}</span></AlertBanner>}

          <div className="flex items-center justify-between gap-3 pt-1">
            <StatusPill tone={transportMode === "tor" ? "green" : transportMode === "directDegraded" ? "amber" : "neutral"}>
              {transportMode === "tor" ? "Tor SOCKS5" : transportMode === "directDegraded" ? "Direct · Degraded" : "Offline"}
            </StatusPill>
            <div className="flex items-center gap-2">
              <button type="button" className="cloak-btn-secondary" onClick={onClose}>Cancel</button>
              <button type="submit" className="cloak-btn-primary inline-flex items-center gap-1.5" disabled={quoting}>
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
