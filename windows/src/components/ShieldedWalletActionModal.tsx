import { useEffect, useId, useMemo, useRef, useState, type ReactNode } from "react";
import { ArrowDownLeft, ArrowUpRight, CheckCircle2, Loader2, Send } from "lucide-react";
import { Disclosure, Modal, StatusPill } from "./Controls";
import { AlertBanner, CopyButton, FormRow, PrivacyExitRiskAck, PrivacyHintsList, RefreshButton, SubtlePanel, TechnicalErrorBanner } from "./primitives";
import { FreshRecipientButton } from "./WalletPrimitives";
import type {
  PoolBucketDto, ShieldedAction, ShieldedActionKind, ShieldedActivityEntryDto, ShieldedBroadcastMode, ShieldedBroadcastOptionsDto, ShieldedNoteDto,
  ShieldedOpenedDto, ShieldedQuoteHandleDto, ShieldedSnapshotDto, ShieldedWalletNetwork, TransportMode,
} from "../types/shieldedWallet";
import { chainDisplayName, evaluatePrivacyHints, formatShieldedCeiling, formatShieldedEntry, formatShieldedUnits, isValidEvmAddress, networkKeyToChainId, parseShieldedAmount, shortShieldedAddress } from "../lib/shieldedWallet";
import { cloakIpc } from "../lib/ipc";
import { shieldedWalletIpc } from "../lib/shieldedWalletIpc";
import { errText } from "../lib/format";
import { useAsyncAction, useTauriEvent } from "../lib/hooks";

interface ReviewRow { label: string; value: ReactNode; mono?: boolean; full?: boolean; action?: ReactNode; show?: boolean; }

export function useKnownPersonas(active: boolean) {
  const [knownPersonas, setKnownPersonas] = useState<Array<{ label: string; address: string }>>([]);
  useEffect(() => {
    if (!active) return;
    void cloakIpc.taskmarketAction<{ wallets: Array<{ label: string; address: string }> }>("cloak_base_wallets", {})
      .then((r) => setKnownPersonas((r.wallets ?? []).filter((w) => w.address).map((w) => ({ label: w.label, address: w.address }))))
      .catch(() => {});
  }, [active]);
  return knownPersonas;
}

/** Shared 3-step form -> review -> confirmed modal shell for Shielded & Privacy Pools txs. */
export function ShieldedTxStepModal({ open, title, subtitle, busy, onClose, step, form, review, done }: {
  open: boolean; title: string; subtitle: string; busy: boolean; onClose: () => void; step: "form" | "review" | "done";
  form: { slot: ReactNode; footerLeft?: ReactNode; error?: string | null; submitLabel: string; busyLabel: string; disabled?: boolean; busy: boolean; onSubmit: (e: React.FormEvent) => void };
  review: { rows: ReviewRow[]; extra?: ReactNode; error?: string | null; status?: string | null; confirmLabel: string; busyLabel: string; icon?: ReactNode; disabled?: boolean; busy: boolean; onBack: () => void; onConfirm: () => void };
  done: { title: string; tone?: "ok" | "warn" | "err"; body: ReactNode; hashes: string[]; hashLabel?: string; onCopyHash: (h: string) => void };
}) {
  return (
    <Modal open={open} busy={busy} editing={step === "review"} onClose={() => { if (!busy) onClose(); }} title={title} subtitle={subtitle} maxWidth="max-w-lg">
      {step === "done" ? (
        <div className="space-y-4">
          <AlertBanner tone={done.tone ?? "ok"} icon={done.tone && done.tone !== "ok" ? undefined : <CheckCircle2 aria-hidden="true" className="h-4 w-4" />} title={done.title}>{done.body}</AlertBanner>
          <div className="space-y-2">
            {done.hashLabel && <p className="text-[12px] font-medium text-sec">{done.hashLabel}</p>}
            {done.hashes.map((hash) => <SubtlePanel key={hash} className="flex items-center justify-between gap-2 rounded-[6px] px-3 py-2"><code className="font-mono-cloak text-[12px] truncate" title={hash}>{shortShieldedAddress(hash)}</code><CopyButton value={hash} label="Copy" size="xs" onCopy={() => done.onCopyHash(hash)} /></SubtlePanel>)}
          </div>
          <div className="flex justify-end pt-1"><button type="button" className="cloak-btn-primary" onClick={onClose}>Done</button></div>
        </div>
      ) : step === "review" ? (
        <div className="space-y-4">
          <dl className="divide-y divide-hairline rounded-[8px] bg-subtle border border-hairline text-[12.5px]">
            {review.rows.filter((r) => r.show !== false).map((r) => r.full ? (
              <div key={r.label} className="space-y-1.5 px-3.5 py-2.5"><div className="flex items-center justify-between gap-2"><dt className="text-sec">{r.label}</dt>{r.action}</div><dd className="min-w-0 font-mono-cloak text-[11.5px] leading-relaxed [overflow-wrap:anywhere] select-all">{r.value}</dd></div>
            ) : <div key={r.label} className="flex flex-wrap items-center justify-between gap-3 px-3.5 py-2"><dt className="shrink-0 text-sec">{r.label}</dt><dd className={`min-w-0 tabular-nums [overflow-wrap:anywhere] ${r.mono ? "font-mono-cloak" : ""}`}>{r.value}</dd></div>)}
          </dl>
          {review.extra}
          <TechnicalErrorBanner error={review.error ?? null} />
          <div className="sticky bottom-0 -mx-5 -mb-5 flex items-center justify-between gap-3 bg-card border-t border-hairline px-5 py-3">
            <div role="status" aria-live="polite" className="text-[12px] flex items-center gap-2 text-sec">{review.busy && <><Loader2 aria-hidden="true" className="h-3.5 w-3.5 animate-spin" /><span>{review.status || "Working…"}</span></>}</div>
            <div className="flex items-center gap-2">
              <button type="button" className="cloak-btn-secondary" disabled={review.busy} onClick={review.onBack}>Back</button>
              <button type="button" className="cloak-btn-primary inline-flex items-center gap-1.5" disabled={review.busy || review.disabled} onClick={review.onConfirm}>{review.icon}<span>{review.busy ? review.busyLabel : review.confirmLabel}</span></button>
            </div>
          </div>
        </div>
      ) : (
        <form onSubmit={form.onSubmit} className="space-y-4" noValidate>
          {form.slot}
          <TechnicalErrorBanner error={form.error ?? null} />
          <div className="flex items-center justify-between gap-3 pt-1">
            <div>{form.footerLeft}</div>
            <div className="flex items-center gap-2"><button type="button" className="cloak-btn-secondary" disabled={form.busy} onClick={onClose}>Cancel</button><button type="submit" className="cloak-btn-primary inline-flex items-center gap-1.5" disabled={form.busy || form.disabled}>{form.busy && <Loader2 aria-hidden="true" className="h-3.5 w-3.5 animate-spin" />}<span>{form.busy ? form.busyLabel : form.submitLabel}</span></button></div>
          </div>
        </form>
      )}
    </Modal>
  );
}

interface TokenChoice { id: string; address: string | null; symbol: string; decimals: number; balanceUnits: string }
const ACTION_COPY: Record<ShieldedActionKind, { title: string; verb: string; visibility: string; Icon: typeof Send }> = {
  deposit: { title: "Shield funds", verb: "Shield", visibility: "Visible on Ethereum: your public address, the token, and the amount entering the pool.", Icon: ArrowDownLeft },
  send: { title: "Private send", verb: "Send privately", visibility: "Visible on Ethereum: your public address paid gas. The amount, token, and 0zk recipient stay private.", Icon: Send },
  withdraw: { title: "Unshield funds", verb: "Unshield", visibility: "Visible on Ethereum: the destination 0x address, the token, and the withdrawn amount.", Icon: ArrowUpRight },
};
const STEP_LABELS: Record<string, string> = { proving: "Generating zero-knowledge proof…", sending: "Broadcasting transaction…", confirming: "Waiting for confirmation…" };

export function ShieldedWalletActionModal({
  open, kind, network, transportMode, opened, snapshot, buckets, recentActivity, notes, initialAmount, syncing = false, onSyncNow, onClose, onCompleted, onAnnounce,
}: {
  open: boolean; kind: ShieldedActionKind; network: ShieldedWalletNetwork; transportMode: TransportMode; opened: ShieldedOpenedDto; snapshot: ShieldedSnapshotDto | null;
  buckets: PoolBucketDto[]; recentActivity: ShieldedActivityEntryDto[]; notes: ShieldedNoteDto[]; initialAmount?: string; syncing?: boolean; onSyncNow?: () => void;
  onClose: () => void; onCompleted: (nextSnapshot: ShieldedSnapshotDto) => void; onAnnounce: (msg: string) => void;
}) {
  const id = useId(),
    amountRef = useRef<HTMLInputElement | null>(null),
    rcptRef = useRef<HTMLInputElement | null>(null),
    prevRef = useRef({ open: false, kind });
  const tokens = useMemo<TokenChoice[]>(() => !snapshot ? [] : kind === "deposit" ? snapshot.public.map((t) => ({ id: t.token ?? "ETH", address: t.token, symbol: t.symbol, decimals: t.decimals, balanceUnits: t.amount })) : snapshot.private.map((t) => ({ id: t.token, address: t.token, symbol: t.symbol, decimals: t.decimals, balanceUnits: t.available })), [kind, snapshot]);
  const [tokenId, setTokenId] = useState(""), [amount, setAmount] = useState(initialAmount ?? ""), [recipient, setRecipient] = useState(""), [broadcastMode, setBroadcastMode] = useState<ShieldedBroadcastMode>("self_eoa");
  const [broadcasterUrl, setBroadcasterUrl] = useState(""), [broadcasterAddr, setBroadcasterAddr] = useState(""), [broadcasterFee, setBroadcasterFee] = useState("0.20"), [broadcasterCap, setBroadcasterCap] = useState("0.25");
  const [contract7702, setContract7702] = useState(""), [builderRpc7702, setBuilderRpc7702] = useState(""), [tipCapEth, setTipCapEth] = useState("0.005");
  const [fieldError, setFieldError] = useState<{ field: "amount" | "to" | "general"; message: string } | null>(null);
  const [review, setReview] = useState<{ handle: ShieldedQuoteHandleDto; token: TokenChoice } | null>(null), [sendStep, setSendStep] = useState<string | null>(null), [hashes, setHashes] = useState<string[]>([]);

  useEffect(() => {
    const reset = (open && !prevRef.current.open) || (open && prevRef.current.kind !== kind);
    prevRef.current = { open, kind };
    if (reset) {
      setTokenId(tokens[0]?.id ?? "");
      setAmount(initialAmount ?? "");
      setRecipient("");
      setBroadcastMode(
        kind !== "deposit" && network !== "testChain" ? "public_broadcaster" : "self_eoa"
      );
      setRiskAck(false);
      setFieldError(null);
      setReview(null);
      setSendStep(null);
      setHashes([]);
    }
  }, [open, kind, initialAmount, network]);
  const [riskAck, setRiskAck] = useState(false), [advBroadcastOpen, setAdvBroadcastOpen] = useState(false);
  const allocAct = useAsyncAction(async () => setRecipient((await shieldedWalletIpc.allocateEphemeralRecipient("railgun_withdraw")).address), (message) => setFieldError({ field: "to", message }));
  const knownPersonas = useKnownPersonas(open);
  useEffect(() => { setRiskAck(false); }, [amount, recipient, tokenId, broadcastMode]);
  useEffect(() => { if (open && !tokenId && tokens[0]) setTokenId(tokens[0].id); }, [open, tokenId, tokens]);
  useTauriEvent(shieldedWalletIpc.onProgress, (evt) => { if (open && evt.kind === "step") setSendStep(evt.step); });

  const selectedToken = tokens.find((t) => t.id === tokenId) ?? tokens[0] ?? null, parsedAmount = selectedToken ? parseShieldedAmount(amount, selectedToken.decimals) : null;
  const hints = useMemo(() => !selectedToken ? [] : evaluatePrivacyHints({ kind, symbol: selectedToken.symbol, decimals: selectedToken.decimals, amountUnits: parsedAmount?.ok ? parsedAmount.units ?? null : null, transportMode, buckets, recentActivity, notes, recipientAddress: kind === "withdraw" ? recipient : null, ownDepositAddress: opened.publicAddress, knownPersonas, availableBalanceUnits: kind === "withdraw" ? selectedToken.balanceUnits : null, usesRelayer: broadcastMode !== "self_eoa" }), [selectedToken, kind, parsedAmount, transportMode, buckets, recentActivity, notes, recipient, opened.publicAddress, knownPersonas, broadcastMode]);
  const needsRiskAck = hints.some((h) => h.requiresAck);
  const onlineAllowed = transportMode === "tor" || transportMode === "directDegraded", copy = ACTION_COPY[kind], ActionIcon = copy.Icon;
  const isMainnetRailgunLocked = network === "ethereum" || network === "arbitrum" || network === "polygon";

  const quoteAct = useAsyncAction(async (action: ShieldedAction, token: TokenChoice, broadcast?: ShieldedBroadcastOptionsDto) => { setReview({ handle: await shieldedWalletIpc.quote(action, broadcast), token }); }, (message) => setFieldError({ field: "general", message }));
  const sendAct = useAsyncAction(async () => {
    if (!review || hashes.length) return;
    setFieldError(null); setSendStep("proving");
    try { const sent = await shieldedWalletIpc.send(review.handle.quoteId); setHashes(sent.transactions); onCompleted(sent.snapshot); onAnnounce(`${copy.title} confirmed on-chain`); }
    catch (err) { const msg = errText(err), cancelled = /cancel/i.test(msg); if (!cancelled) setReview(null); setFieldError({ field: "general", message: cancelled ? msg : `${msg} Review a fresh quote before retrying.` }); }
    finally { setSendStep(null); }
  });

  const handleRequestQuote = (e: React.FormEvent) => {
    e.preventDefault();
    if (isMainnetRailgunLocked || quoteAct.busy || sendAct.busy || allocAct.busy || review || hashes.length) return;
    setFieldError(null);
    if (!onlineAllowed) return setFieldError({ field: "general", message: transportMode === "torRequiredUnavailable" ? "Start Tor in Cloud AI before quoting or broadcasting." : "Allowed connections is set to Local only. Switch to zkAPI only (with Tor) or Cloud allowed to continue." });
    if (!selectedToken) return setFieldError({ field: "general", message: "Sync the wallet first to load available token balances." });
    const parsed = parseShieldedAmount(amount, selectedToken.decimals);
    if (!parsed.ok || !parsed.units) {
      const msg = parsed.reason === "tooPrecise" ? `Use at most ${selectedToken.decimals} decimal places for ${selectedToken.symbol}.`
        : parsed.reason === "zero" ? "Enter an amount greater than zero."
        : amount.includes(",") ? "Use a dot (.) for decimals and avoid commas (e.g. 1.5)."
        : "Enter a valid numeric amount.";
      setFieldError({ field: "amount", message: msg }); amountRef.current?.focus(); return;
    }
    const to = recipient.trim();
    if (kind !== "deposit" && !to) { setFieldError({ field: "to", message: kind === "send" ? "Enter the recipient’s private 0zk address." : "Enter the destination public 0x address." }); rcptRef.current?.focus(); return; }
    if (needsRiskAck && !riskAck) { setFieldError({ field: "general", message: "Acknowledge the high linkability risk warning (or adjust amount / recipient) before reviewing." }); return; }
    let broadcast: ShieldedBroadcastOptionsDto | undefined;
    if (kind !== "deposit") {
      if (broadcastMode === "self_eoa") {
        broadcast = { mode: "self_eoa" };
      } else if (broadcastMode === "public_broadcaster") {
        const url = broadcasterUrl.trim(), addr = broadcasterAddr.trim();
        if (!selectedToken.address) { setAdvBroadcastOpen(true); return setFieldError({ field: "general", message: "Choose a shielded ERC-20 token for gasless broadcast." }); }
        if (!url.startsWith("https://") || !addr.startsWith("0zk")) { setAdvBroadcastOpen(true); return setFieldError({ field: "general", message: "Enter a valid HTTPS broadcaster URL and 0zk broadcaster address in Advanced broadcast options." }); }
        const feeP = parseShieldedAmount(broadcasterFee, selectedToken.decimals), capP = parseShieldedAmount(broadcasterCap, selectedToken.decimals);
        if (!feeP.ok || !feeP.units || !capP.ok || !capP.units) { setAdvBroadcastOpen(true); return setFieldError({ field: "general", message: "Enter a valid broadcaster fee and max fee cap." }); }
        if (BigInt(feeP.units) > BigInt(capP.units)) { setAdvBroadcastOpen(true); return setFieldError({ field: "general", message: "Broadcaster fee exceeds your max fee cap." }); }
        broadcast = { mode: "public_broadcaster", broadcaster: { url, railgunAddress: addr, feeToken: selectedToken.address, feeAmount: feeP.units, maxFeeCap: capP.units } };
      } else {
        const contract = contract7702.trim(), rpc = builderRpc7702.trim(), tipP = parseShieldedAmount(tipCapEth, 18);
        if (!isValidEvmAddress(contract) || !rpc.startsWith("https://")) { setAdvBroadcastOpen(true); return setFieldError({ field: "general", message: "Enter a valid 0x RelayAdapt7702 contract address and HTTPS block builder RPC URL." }); }
        if (!tipP.ok || !tipP.units) { setAdvBroadcastOpen(true); return setFieldError({ field: "general", message: "Enter a valid max coinbase tip in ETH." }); }
        broadcast = { mode: "relay_adapt_7702", relayAdapt7702: { contract, builderRpc: rpc, maxCoinbaseTip: tipP.units } };
      }
    }
    void quoteAct.run(kind === "deposit" ? { kind: "deposit", token: selectedToken.address, amount: parsed.units } : { kind, token: selectedToken.address, amount: parsed.units, to }, selectedToken, broadcast);
  };

  const destAddr = review ? (kind === "deposit" ? opened.privateAddress : "to" in review.handle.quote.action ? review.handle.quote.action.to : "") : "";
  const copySecret = (v: string, msg: string, sens: boolean) => void shieldedWalletIpc.copySecret(v, sens).then(() => onAnnounce(msg));
  const subtitle = network === "testChain" ? "Test chain · Test funds only" : network === "sepolia" ? "Sepolia testnet" : `${chainDisplayName(networkKeyToChainId(network))} mainnet`;

  return (
    <ShieldedTxStepModal
      open={open}
      title={copy.title}
      subtitle={subtitle}
      busy={sendAct.busy || quoteAct.busy}
      onClose={onClose}
      step={hashes.length ? "done" : review ? "review" : "form"}
      done={{
        title: "Confirmed",
        body: <p className="text-sec">Your Cloak Private Funds snapshot has been updated.</p>,
        hashes,
        hashLabel: "Transaction hash",
        onCopyHash: (h) => copySecret(h, "Transaction hash copied (auto-clears in 30s)", true),
      }}
      review={{
        rows: review
          ? [
              {
                label: "Amount",
                value: (
                  <span className="font-semibold">
                    {formatShieldedUnits(
                      review.handle.quote.action.amount,
                      review.token.decimals,
                      review.token.symbol
                    )}
                  </span>
                ),
              },
              {
                label: "Destination",
                value: destAddr,
                full: true,
                action: (
                  <CopyButton
                    value={destAddr}
                    label="Copy"
                    size="xs"
                    onCopy={() => {
                      if (destAddr)
                        copySecret(
                          destAddr,
                          "Destination address copied (auto-clears in 30s)",
                          false
                        );
                    }}
                  />
                ),
              },
              {
                label: "Protocol fee",
                value: formatShieldedUnits(
                  review.handle.quote.protocolFee,
                  review.token.decimals,
                  review.token.symbol
                ),
                show: review.handle.quote.protocolFee !== "0",
              },
              {
                label: "Network fee",
                value: `Up to ${formatShieldedCeiling(review.handle.quote.networkFee, 18, "ETH")}`,
              },
              {
                label: "Arrives",
                value: (
                  <span className="font-semibold">
                    {formatShieldedUnits(
                      review.handle.quote.arrives,
                      review.token.decimals,
                      review.token.symbol
                    )}
                  </span>
                ),
              },
            ]
          : [],
        extra: <><p className="text-[12px] leading-relaxed text-sec">{copy.visibility}</p><PrivacyHintsList hints={hints} title="Privacy hints (non-blocking)" /></>,
        error: fieldError?.message ?? null, status: (sendStep && STEP_LABELS[sendStep]) || "Working…", confirmLabel: isMainnetRailgunLocked ? "Paused on Mainnet" : copy.verb, busyLabel: "Sending…", icon: <ActionIcon aria-hidden="true" className="h-3.5 w-3.5" />, disabled: !onlineAllowed || isMainnetRailgunLocked, busy: sendAct.busy,
        onBack: () => { setReview(null); setFieldError(null); }, onConfirm: () => void sendAct.run(),
      }}
      form={{
        error: fieldError?.field === "general" ? fieldError.message : null, submitLabel: isMainnetRailgunLocked ? "Paused on Mainnet" : "Review quote", busyLabel: "Quoting…", disabled: isMainnetRailgunLocked, busy: quoteAct.busy, onSubmit: handleRequestQuote,
        footerLeft: <StatusPill tone={transportMode === "tor" ? "green" : transportMode === "directDegraded" ? "amber" : "neutral"}>{transportMode === "tor" ? "Tor" : transportMode === "directDegraded" ? "Direct" : "Offline"}</StatusPill>,
        slot: <>
          {isMainnetRailgunLocked && (
            <AlertBanner tone="warn" title="Mainnet RAILGUN is paused pending security audit">
              Mainnet RAILGUN shielding, private sends, and unshields are paused in this version of Cloak until an independent security audit completes. Use <strong>Test Chain</strong> or <strong>Sepolia</strong> for RAILGUN testing, or <strong>Privacy Pools v2</strong> for private ETH withdrawals.
            </AlertBanner>
          )}
          <FormRow label="Token" htmlFor={`${id}-token`}>
            {!tokens.length ? (
              <SubtlePanel className="flex flex-wrap items-center justify-between gap-2 px-3 py-2">
                <p className="text-[12.5px] text-sec">Sync first to load available balances on this network.</p>
                {onSyncNow && (
                  <RefreshButton
                    busy={syncing}
                    disabled={!onlineAllowed}
                    label="Sync now"
                    busyLabel="Syncing…"
                    onClick={onSyncNow}
                  />
                )}
              </SubtlePanel>
              ) : (
                <select
                  id={`${id}-token`}
                  value={selectedToken?.id ?? ""}
                  onChange={(e) => setTokenId(e.target.value)}
                  className="cloak-input w-full"
                >
                  {tokens.map((t) => (
                    <option key={t.id} value={t.id}>
                      {t.symbol} — Available {formatShieldedUnits(t.balanceUnits, t.decimals, t.symbol)}
                    </option>
                  ))}
                </select>
              )}
          </FormRow>
          <FormRow label="Amount" htmlFor={`${id}-amount`} error={fieldError?.field === "amount" ? fieldError.message : undefined} actions={selectedToken && <button type="button" className="text-[12px] font-medium underline underline-offset-2 cursor-pointer text-sec" onClick={() => setAmount(formatShieldedEntry(selectedToken.balanceUnits, selectedToken.decimals))}>Max ({formatShieldedUnits(selectedToken.balanceUnits, selectedToken.decimals, selectedToken.symbol)})</button>}>
            <input ref={amountRef} id={`${id}-amount`} name="amount" type="text" inputMode="decimal" autoComplete="off" data-autofocus="true" value={amount} onChange={(e) => { setAmount(e.target.value); if (fieldError?.field === "amount") setFieldError(null); }} aria-invalid={fieldError?.field === "amount" ? "true" : undefined} placeholder="0.00" className="cloak-input w-full tabular-nums" />
          </FormRow>
          {kind !== "deposit" && (
            <FormRow label="Recipient" htmlFor={`${id}-to`} error={fieldError?.field === "to" ? fieldError.message : undefined} actions={kind === "withdraw" && <FreshRecipientButton busy={allocAct.busy} onAllocate={() => allocAct.run()} />}>
              <input ref={rcptRef} id={`${id}-to`} name="recipient" type="text" autoComplete="off" value={recipient} onChange={(e) => { setRecipient(e.target.value); if (fieldError?.field === "to") setFieldError(null); }} aria-invalid={fieldError?.field === "to" ? "true" : undefined} placeholder={kind === "send" ? "0zk…" : "0x…"} className="cloak-input font-mono-cloak w-full text-[12.5px]" />
            </FormRow>
          )}
          <PrivacyHintsList hints={hints} title="Privacy Guardrails" symbol={selectedToken?.symbol} onSelectAmount={(a) => setAmount(a)} />
          <PrivacyExitRiskAck needed={needsRiskAck} checked={riskAck} onChange={setRiskAck} />
          {kind !== "deposit" && network !== "testChain" && (
            <Disclosure title="Advanced broadcast options" subtitle={broadcastMode === "public_broadcaster" ? "Public Broadcaster" : broadcastMode === "relay_adapt_7702" ? "EIP-7702 Relay" : "Self-broadcast"} open={advBroadcastOpen} onToggle={() => setAdvBroadcastOpen((v) => !v)}>
              <FormRow label="Broadcast mode" htmlFor={`${id}-bcast`}>
                <select id={`${id}-bcast`} value={broadcastMode} onChange={(e) => { setBroadcastMode(e.target.value as ShieldedBroadcastMode); setFieldError(null); }} className="cloak-input w-full text-[12.5px]">
                  <option value="public_broadcaster">Public Broadcaster (gasless, hides public wallet)</option>
                  <option value="self_eoa">Self-broadcast (own public wallet pays gas)</option>
                  <option value="relay_adapt_7702">EIP-7702 Relay Adapt (sponsored gas)</option>
                </select>
              </FormRow>
              {broadcastMode === "public_broadcaster" && (
                <div className="space-y-2 rounded-[8px] border border-hairline bg-card p-3">
                  <input type="text" autoComplete="off" value={broadcasterUrl} onChange={(e) => setBroadcasterUrl(e.target.value)} placeholder="Broadcaster HTTPS URL (https://…)" className="cloak-input font-mono-cloak w-full text-[12px]" />
                  <input type="text" autoComplete="off" value={broadcasterAddr} onChange={(e) => setBroadcasterAddr(e.target.value)} placeholder="Broadcaster 0zk address" className="cloak-input font-mono-cloak w-full text-[12px]" />
                  <div className="grid grid-cols-2 gap-2">
                    <input type="text" inputMode="decimal" autoComplete="off" value={broadcasterFee} onChange={(e) => setBroadcasterFee(e.target.value)} placeholder={`Fee (${selectedToken?.symbol ?? "token"})`} className="cloak-input w-full text-[12px] tabular-nums" />
                    <input type="text" inputMode="decimal" autoComplete="off" value={broadcasterCap} onChange={(e) => setBroadcasterCap(e.target.value)} placeholder={`Max cap (${selectedToken?.symbol ?? "token"})`} className="cloak-input w-full text-[12px] tabular-nums" />
                  </div>
                </div>
              )}
              {broadcastMode === "relay_adapt_7702" && (
                <div className="space-y-2 rounded-[8px] border border-hairline bg-card p-3">
                  <input type="text" autoComplete="off" value={contract7702} onChange={(e) => setContract7702(e.target.value)} placeholder="RelayAdapt7702 contract (0x…)" className="cloak-input font-mono-cloak w-full text-[12px]" />
                  <input type="text" autoComplete="off" value={builderRpc7702} onChange={(e) => setBuilderRpc7702(e.target.value)} placeholder="Block builder RPC (https://…)" className="cloak-input font-mono-cloak w-full text-[12px]" />
                  <input type="text" inputMode="decimal" autoComplete="off" value={tipCapEth} onChange={(e) => setTipCapEth(e.target.value)} placeholder="Max coinbase tip (ETH, e.g. 0.005)" className="cloak-input w-full text-[12px] tabular-nums" />
                </div>
              )}
            </Disclosure>
          )}
        </>,
      }}
    />
  );
}
