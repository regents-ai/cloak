import { useEffect, useRef, useState, type ReactNode } from "react";
import { Check, Copy, Eye, EyeOff, QrCode, RefreshCw } from "lucide-react";
import { VAULT_WALLET_KIND_META, dollarsToCents, ethExact, ethText, ethTextGwei, exactUsd, parseArcUsd, parseDepositDollars, parseTopUpUsd, weiFromEth, zkapiBand, zkapiConfirmBlock, zkapiQuoteDollars, type AppStateSnapshot, type ArcBridges, type Stop, type VaultWalletDto, type VeniceCreditBalanceDto, type VeniceTopUpGuard, type ZkApiQuote, type ZkApiRoute, type ZkApiWalletStatusDto, type ZkApiWithdrawalFee } from "../types/cloak";
import { errText, formatCountdown, formatDateTime, shortMiddle } from "../lib/format";
import { useAsyncAction, usePolling } from "../lib/hooks";
import { cloakIpc } from "../lib/ipc";
import { ConfirmModal, Disclosure, HoldToConfirmButton, Modal, SegmentedControl, StatusPill } from "./Controls";
import { AlertBanner, ConfirmActionBar, CopyButton, FormRow, KvList, MetricStrip, PresetChips, QrCodeSvg, SubtlePanel, ToggleRow } from "./primitives";

export { errText as fundsErrorText };
type Note = { tone: "error" | "ok" | "warn" | "muted"; text: string };
interface Confirmation { title: string; message: string; confirmLabel: string; onConfirm: () => void; }
const NOTE_CLS: Record<Note["tone"], string> = { error: "text-err", ok: "text-ok", warn: "text-warn", muted: "text-sec" };
const shortHash = (h: string) => shortMiddle(h, 10, 4), USD_PRESETS = ["5", "10", "20"] as const;

const NoteLine = ({ note, lines }: { note: Note | null; lines: 2 | 3 }) => <p role="status" aria-live="polite" className={`text-[12px] leading-4 [overflow-wrap:anywhere] ${lines === 3 ? "min-h-12" : "min-h-8"} ${note ? NOTE_CLS[note.tone] : ""}`}>{note?.text}</p>;
const ConfirmPrompt = ({ confirming, onClear }: { confirming: Confirmation | null; onClear: () => void }) => <ConfirmModal open={confirming !== null} title={confirming?.title ?? ""} confirmLabel={confirming?.confirmLabel ?? "Confirm"} body={<p className="whitespace-pre-line [overflow-wrap:anywhere]">{confirming?.message}</p>} onConfirm={() => { const fn = confirming?.onConfirm; onClear(); fn?.(); }} onClose={onClear} />;
const ReviewCard = ({ rows, children }: { rows: Parameters<typeof KvList>[0]["rows"]; children: ReactNode }) => <div className="space-y-1.5 rounded-[7px] bg-card border border-strong p-2.5"><KvList rows={rows} />{children}</div>;
const StackPane = ({ show, className = "", children }: { show: boolean; className?: string; children: ReactNode }) => <div className={`[grid-area:1/1] ${className} ${show ? "" : "invisible"}`} inert={!show}>{children}</div>;
const RowAction = ({ left, block, label, primary = false, disabled, title, onClick }: { left?: string | null; block?: string | null; label: string; primary?: boolean; disabled?: boolean; title?: string; onClick: () => void }) => (
  <div className="flex flex-wrap items-center justify-end gap-2">{left && <span className="mr-auto text-[12px] text-sec">{left}</span>}{block && <span className={`${left ? "" : "mr-auto "}text-[12px] text-sec`}>{block}</span>}<button type="button" disabled={disabled} onClick={onClick} title={title} className={primary ? "cloak-btn-primary" : "cloak-btn-secondary"}>{label}</button></div>
);

function useBusyNote() {
  const [note, setNote] = useState<Note | null>(null), [confirming, setConfirming] = useState<Confirmation | null>(null), [busy, setBusy] = useState(false), busyRef = useRef(false);
  const run = async (fn: () => Promise<void>, onFinally?: () => Promise<void>) => {
    if (busyRef.current) return;
    busyRef.current = true; setBusy(true);
    try { await fn(); } catch (err) { setNote({ tone: "error", text: errText(err) }); }
    finally { try { await onFinally?.(); } finally { busyRef.current = false; setBusy(false); } }
  };
  return { note, setNote, confirming, setConfirming, busy, busyRef, run };
}

export const WalletQrModal = ({ open, title, address, assetHint, onAnnounce, onClose }: { open: boolean; title: string; address: string; assetHint: string; onAnnounce: (msg: string) => void; onClose: () => void }) => (
  <Modal open={open} title={title} subtitle={assetHint} onClose={onClose} maxWidth="max-w-sm">
    <div className="space-y-4 text-center">
      {open && address && <QrCodeSvg value={address} size={200} />}
      <SubtlePanel className="px-3 py-2 text-left"><p className="font-mono-cloak select-all break-all text-[11.5px]">{address}</p></SubtlePanel>
      <p className="text-[11.5px] text-warn">Send only {assetHint} to this address. Other assets can&apos;t be recovered.</p>
      <div className="flex justify-end gap-2"><CopyButton value={address} label="Copy" onAnnounce={onAnnounce} announceMsg="Copied wallet address" /><button type="button" onClick={onClose} className="cloak-btn-primary">Done</button></div>
    </div>
  </Modal>
);

export function PrivateKeyRevealModal({ wallet, onAnnounce, onClose }: { wallet: VaultWalletDto | null; onAnnounce: (msg: string) => void; onClose: () => void }) {
  const [key, setKey] = useState<string | null>(null), [copied, setCopied] = useState(false);
  const revealAct = useAsyncAction(async () => { if (!wallet) return; const r = await cloakIpc.revealWalletPrivateKey(wallet.id); if (r) setKey(r.privateKeyHex); });
  const reset = () => { setKey(null); revealAct.clearError(); setCopied(false); };
  useEffect(reset, [wallet?.id]);
  const close = () => { reset(); onClose(); };
  return (
    <Modal open={wallet !== null} title="Private Key" subtitle={wallet ? `${wallet.label} (${VAULT_WALLET_KIND_META[wallet.kind].label})` : undefined} onClose={close} maxWidth="max-w-md">
      <div className="space-y-4">
        <AlertBanner tone="warn"><p>Anyone with this key controls every asset in this wallet. Keep it off screenshots, cloud notes, and chat logs.</p></AlertBanner>
        {key === null ? (
          <div className="flex justify-end gap-2"><button type="button" onClick={close} className="cloak-btn-secondary">Cancel</button><HoldToConfirmButton disabled={revealAct.busy} onConfirm={() => void revealAct.run()} holdingLabel={<><Eye aria-hidden="true" className="h-3.5 w-3.5" />Keep holding…</>} className="cloak-btn-danger inline-flex items-center gap-1.5"><Eye aria-hidden="true" className="h-3.5 w-3.5" />{revealAct.busy ? "Confirming…" : "Hold to Reveal Key"}</HoldToConfirmButton></div>
        ) : (
          <div className="space-y-3">
            <div className="rounded-[8px] bg-subtle border border-strong p-3"><p className="font-mono-cloak select-all break-all text-[12px]">{key}</p></div>
            <p className="text-[11.5px] text-sec">A copied key is cleared from the clipboard after 60 seconds.</p>
            <div className="flex justify-end gap-2">
              <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" onClick={async () => { try { await cloakIpc.copyPrivateKey(key); setCopied(true); onAnnounce("Private key copied. The clipboard clears in 60 seconds."); } catch { revealAct.setError("Couldn't copy the key. Select it and copy it by hand."); } }}>{copied ? <Check aria-hidden="true" className="h-3.5 w-3.5 text-ok" /> : <Copy aria-hidden="true" className="h-3.5 w-3.5" />}{copied ? "Copied" : "Copy Key"}</button>
              <button type="button" onClick={close} className="cloak-btn-primary inline-flex items-center gap-1.5"><EyeOff aria-hidden="true" className="h-3.5 w-3.5" />Hide</button>
            </div>
          </div>
        )}
        <p role="alert" className="min-h-[36px] text-[12px] text-err">{revealAct.error}</p>
      </div>
    </Modal>
  );
}

type ZkApiReview = { route: "funding"; quote: ZkApiQuote; microUsd: number } | { route: "withdrawal"; quote: ZkApiQuote } | { route: "return"; quote: ZkApiQuote; to: string; wei: string };
const ZK_COPY: Record<ZkApiRoute, { confirm: string; noun: string; cancel: string; note: string }> = {
  funding: { confirm: "Confirm Deposit", noun: "Deposit", cancel: "Cancel", note: "Beta: Ethereum Mainnet deposits can't be undone. Untouched zkAPI deposits expire after 30 days, so withdraw unused ETH before day 30." },
  withdrawal: { confirm: "Confirm Withdrawal", noun: "Withdrawal", cancel: "Close", note: "This withdrawal is reserved and zkAPI chats are paused until it completes. Press Confirm Withdrawal to sign and send on Ethereum Mainnet, or Close to finish it later." },
  return: { confirm: "Confirm Send", noun: "ETH", cancel: "Cancel", note: "Beta: Ethereum Mainnet sends can't be undone. Check the address and fee before confirming." },
};
const ZK_STAGE: Record<string, string> = { fee_wait: "Waiting for ETH for the fee.", finalizing: "Waiting for final confirmation.", activating: "Activating the deposit.", failed_finalizing: "The deposit failed on Ethereum. Waiting for finality." };
const ZK_PHASE: Record<string, string> = { waiting_settlement: "Waiting for the last request to settle.", waiting_funds: "Waiting for ETH for the fee.", confirming: "Confirming with the service.", withdrawal_pending: "Sent. Waiting for confirmation.", reverted: "The last withdrawal failed on Ethereum. Get a new quote to try again." };
const ZK_TIERS = [["$5+", "$4.50", "Tier 25", "Claude Fable 5.2, GPT-5.6 Terra Pro, GPT-5.6 Sol Pro"], ["$3+", "$3.00", "Tier 5", "Claude Opus 5.5, GPT-5.6 Sol, Qwen 3.8 Max Prime"], ["$2+", "$2.00", "Tier 3", "Claude Sonnet 5.5 (default), GPT-5.6 Terra, Grok 4.7"], ["$1+", "$1.00", "Tier 1", "Claude Haiku 5.5, GPT-5.6 Luna, Gemini 3.8 Flash, DeepSeek V4.1 Flash"]] as const;
const ZK_PILL: Record<string, { tone: "green" | "amber" | "red" | "neutral"; label: string }> = { ready: { tone: "green", label: "Ready" }, settling: { tone: "amber", label: "Settling" }, depositing: { tone: "amber", label: "Depositing" }, withdrawing: { tone: "amber", label: "Withdrawing" }, taken: { tone: "neutral", label: "Closed" }, failed: { tone: "red", label: "Stopped" }, none: { tone: "neutral", label: "None" } };
const ETH_ADDR = /^0x[0-9a-fA-F]{40}$/, digits = (t: string | null | undefined) => (t && /^\d+$/.test(t) ? BigInt(t) : null);

export function ZkApiFundsSection({ vmRunning, stop, starting, onStartAgain, autoWithdraw, onStateUpdated, onBalancesChanged, onShowQr, onAnnounce }: {
  vmRunning: boolean; stop: Stop | null; starting: boolean; onStartAgain: () => void; autoWithdraw: boolean;
  onStateUpdated: (next: AppStateSnapshot) => void; onBalancesChanged: () => Promise<unknown>;
  onShowQr: (title: string, address: string, assetHint: string) => void; onAnnounce: (msg: string) => void;
}) {
  const [status, setStatus] = useState<ZkApiWalletStatusDto | null>(null), [readStop, setReadStop] = useState<string | null>(null), [reading, setReading] = useState(false);
  const [review, setReview] = useState<ZkApiReview | null>(null), [preview, setPreview] = useState<ZkApiWithdrawalFee | null>(null), [asking, setAsking] = useState<"quote" | "preview" | "approve" | null>(null);
  const [depositNote, setDepositNote] = useState<Note | null>(null), [walletNote, setWalletNote] = useState<Note | null>(null);
  const [dep, setDep] = useState({ text: "", wrong: false }), [send, setSend] = useState<{ open: boolean; to: string; amt: string; err: string | null }>({ open: false, to: "", amt: "", err: null });
  const [tiersOpen, setTiersOpen] = useState(false), [now, setNow] = useState(() => Date.now());
  const askingRef = useRef(false), refreshingRef = useRef(false);

  const refresh = async (retry = false) => {
    if (refreshingRef.current) return;
    refreshingRef.current = true; setReading(true);
    try {
      const next = await cloakIpc.getZkapiWalletStatus(retry);
      if (!next?.state || !next?.wallet) { setStatus(null); return; }
      const k = next.state.kind;
      setStatus(next); setReadStop(null); if (k !== "ready" && k !== "settling") setPreview(null);
      setReview((c) => !c ? c : c.route === "funding" ? (["depositing", "ready", "settling"].includes(k) ? null : c) : c.route === "withdrawal" ? ((next.state.kind === "withdrawing" && !["quoted", "reverted"].includes(next.state.phase)) || k === "none" || k === "taken" ? null : c) : (next.wallet.returning?.phase === "return_pending" ? null : c));
    } catch (err) { setReadStop(errText(err)); } finally { refreshingRef.current = false; setReading(false); }
  };
  useEffect(() => { if (vmRunning) void refresh(); else { setStatus(null); setReview(null); setPreview(null); setReadStop(null); } }, [vmRunning]);
  const moving = Boolean(status?.state && ["depositing", "withdrawing", "settling"].includes(status.state.kind)) || status?.wallet?.returning?.phase === "return_pending";
  usePolling(vmRunning && (moving || (review !== null && review.quote.expiresAt > now && readStop === null)), readStop ? 15_000 : 10_000, () => refresh());
  usePolling(true, review !== null && review.route !== "return" ? 1000 : 60_000, () => setNow(Date.now()));

  const noteFor = (r: ZkApiRoute) => (r === "return" ? setWalletNote : setDepositNote);
  const withAsk = async (mode: "quote" | "preview" | "approve", setNote: (n: Note | null) => void, fn: () => Promise<void>) => {
    if (askingRef.current) return; askingRef.current = true; setAsking(mode); setNote(null);
    try { await fn(); } catch (err) { setNote({ tone: "error", text: errText(err) }); } finally { askingRef.current = false; setAsking(null); }
  };
  const ask = (r: ZkApiRoute, make: () => Promise<ZkApiReview>) => withAsk("quote", noteFor(r), async () => { setPreview(null); setReview(await make()); setNow(Date.now()); });
  const quoteWithdraw = () => ask("withdrawal", async () => ({ route: "withdrawal", quote: await cloakIpc.quoteZkapiWithdrawal() }));
  const confirm = async (shown: ZkApiReview) => {
    if (shown.quote.expiresAt <= Date.now()) {
      await (shown.route === "funding" ? ask("funding", async () => ({ route: "funding", quote: await cloakIpc.quoteZkapiDeposit(shown.microUsd), microUsd: shown.microUsd })) : shown.route === "withdrawal" ? quoteWithdraw() : ask("return", async () => ({ route: "return", quote: await cloakIpc.quoteZkapiSendEth(shown.to, shown.wei), to: shown.to, wei: shown.wei })));
      return;
    }
    await withAsk("approve", noteFor(shown.route), async () => {
      const res = await cloakIpc.approveZkapiQuote(shown.route, shown.quote.id);
      if (res.outcome === "sent") {
        setReview((c) => (c?.quote.id === shown.quote.id ? null : c));
        const text = `${ZK_COPY[shown.route].noun} sent.${res.transaction ? ` Transaction ${shortHash(res.transaction)}` : ""}`;
        noteFor(shown.route)({ tone: "ok", text }); onAnnounce(text); await refresh(); void onBalancesChanged().catch(() => undefined);
      } else {
        if (res.stale) setReview((c) => (c?.quote.id === shown.quote.id ? { ...c, quote: { ...c.quote, expiresAt: 0 } } : c));
        noteFor(shown.route)({ tone: "error", text: res.message });
      }
    });
  };
  const cancelReview = () => { setReview(null); setPreview(null); };
  const pressDeposit = () => { const { micros } = parseDepositDollars(dep.text); if (micros === null) return setDep((p) => ({ ...p, wrong: true })); setDep((p) => ({ ...p, wrong: false })); void ask("funding", async () => ({ route: "funding", quote: await cloakIpc.quoteZkapiDeposit(micros), microUsd: micros })); };
  const reviewSend = () => {
    const to = send.to.trim(), wei = weiFromEth(send.amt), bal = status?.wallet?.funding?.ethBalance ?? "", held = digits(bal);
    const err = !ETH_ADDR.test(to) ? "Enter an Ethereum address: 0x and 40 characters." : wei === null ? "Enter an amount in ETH, such as 0.005." : held !== null && BigInt(wei) > held ? "That's more than the balance." : null;
    if (err) return setSend((p) => ({ ...p, err }));
    setSend((p) => ({ ...p, open: false, err: null })); void ask("return", async () => ({ route: "return", quote: await cloakIpc.quoteZkapiSendEth(to, wei === bal ? "" : wei!), to, wei: wei === bal ? "" : wei! }));
  };

  const wallet = status?.wallet ?? null, chain = wallet?.view?.chain ?? null, chainBal = digits(chain?.balanceWei), chainNote = chain?.note?.status ?? null;
  const depositBlock = chain ? (chain.paused ? "Paused by operator" : chainNote === "active" ? "One deposit at a time" : null) : null;
  const withdrawBlock = chain ? (chain.paused ? "Paused by operator" : chainNote !== "active" ? "Nothing to withdraw" : null) : null;
  const sendBlock = chain ? (chainNote === "active" ? "Withdraw active deposit first" : chainBal === 0n ? "Nothing to send" : null) : null;
  const expiryTs = wallet?.view?.wallet?.note?.expiryTs ?? null, band = expiryTs !== null ? zkapiBand(expiryTs, now) : null;
  const pill = status?.state ? (status.state.kind === "ready" && band === "due" ? { tone: "red" as const, label: "Expired" } : (ZK_PILL[status.state.kind] ?? null)) : null;

  const reviewBlock = (shown: ZkApiReview) => {
    const { quote } = shown, timed = shown.route !== "return", expired = quote.expiresAt <= now, block = status?.state && status?.wallet ? zkapiConfirmBlock(status, shown.route, quote) : null, copy = ZK_COPY[shown.route];
    const cost = (wei: string) => { const eth = ethText(wei); if (!eth) return "Not read"; const d = zkapiQuoteDollars(quote, wei); return d === null ? eth : `${eth}, about ${dollarsToCents(d)}`; };
    const bal = digits(chain?.balanceWei), tot = digits(quote.requiredTotalWei), fee = digits(quote.requiredFeeWei);
    return (
      <ReviewCard rows={[
        { label: "Amount", value: shown.route === "funding" ? dollarsToCents((quote.inputMicroUsd ?? shown.microUsd) / 1_000_000) : shown.route === "withdrawal" ? ethTextGwei(quote.amount) : (ethText(quote.principalWei) ?? "Not read") },
        { label: "Deposit", value: ethText(quote.principalWei) ?? "Not read", show: shown.route === "funding" },
        { label: "To", value: quote.destination ?? "", mono: true, show: Boolean(quote.destination) },
        { label: "Fee", value: ethText(quote.requiredFeeWei) ? `Up to ${cost(quote.requiredFeeWei)}` : "Not read" },
        { label: "Total", value: cost(quote.requiredTotalWei) },
      ]}>
        <p className={`min-h-8 text-[11.5px] leading-4 ${timed && expired ? "text-warn" : "text-sec"}`}>{timed ? (expired ? "This 30-second quote expired before you confirmed. Press New Quote for a fresh ETH rate and fee." : `Press ${copy.confirm} before the timer runs out to sign and send on Ethereum Mainnet.`) : null}</p>
        {shown.route === "funding" && bal !== null && tot !== null && fee !== null && bal >= tot && bal - tot < fee && <p className="text-[11.5px] leading-4 text-warn">Leaves less than one transaction&apos;s gas in your wallet. Keep a small ETH buffer so you can withdraw unused funds before day 30.</p>}
        <p className="text-[11.5px] leading-4 text-sec">{copy.note}</p>
        <div className="flex flex-wrap items-center gap-2 pt-1">
          <span className="text-[12px] tabular-nums text-sec">{asking === "quote" ? "Getting a new quote over Tor…" : asking === "approve" ? "Sending on Ethereum over Tor…" : timed ? (expired ? "Quote expired" : `Quote valid for ${formatCountdown(Math.ceil((quote.expiresAt - now) / 1000))}`) : null}</span>
          <span className="ml-auto text-[12px] text-sec">{!expired && block}</span>
          <button type="button" disabled={asking !== null} onClick={cancelReview} className="cloak-btn-secondary">{copy.cancel}</button>
          <button type="button" disabled={asking !== null || (!expired && block !== null)} onClick={() => void confirm(shown)} className="cloak-btn-primary">{expired ? (timed ? "New Quote" : "Update Fee") : copy.confirm}</button>
        </div>
      </ReviewCard>
    );
  };

  const withdrawRow = (primary: boolean, previewFirst: boolean) => {
    if (review?.route === "withdrawal") return reviewBlock(review);
    if (previewFirst && preview) {
      const shortfall = digits(preview.shortfallWei), block = chain?.paused ? "Paused by operator" : shortfall !== null && shortfall > 0n ? `Your wallet needs at least ${ethText(preview.shortfallWei, true)} more for gas before a withdrawal can start.` : null;
      return (
        <ReviewCard rows={[{ label: "Amount", value: wallet ? ethTextGwei(wallet.withdrawal.privateBalance) : "", show: Boolean(wallet) }, { label: "To", value: wallet?.funding.address ?? "", mono: true, show: Boolean(wallet) }, { label: "Estimated Fee", value: ethText(preview.feeReserveWei) ? `Up to ${ethText(preview.feeReserveWei)}` : "Not read" }]}>
          <p className={`min-h-8 text-[11.5px] leading-4 ${block ? "text-warn" : "text-sec"}`}>{block ? `${block} Your deposit still pays for chats.` : "Starting a withdrawal reserves this deposit and pauses zkAPI chats until it completes. Cancel now to keep your deposit active."}</p>
          <ConfirmActionBar cancelLabel="Cancel" confirmLabel="Start Withdrawal" disabled={asking !== null || block !== null} onCancel={cancelReview} onConfirm={() => void quoteWithdraw()} left={<span className="text-[12px] text-sec">{asking === "quote" ? "Preparing the withdrawal over Tor…" : null}</span>} />
        </ReviewCard>
      );
    }
    return <RowAction left={asking === "preview" ? "Checking the Ethereum gas fee over Tor…" : asking === "quote" ? "Preparing the withdrawal over Tor…" : null} block={withdrawBlock} label="Withdraw" primary={primary} disabled={asking !== null || withdrawBlock !== null} title="Checks the Ethereum gas fee before a withdrawal starts." onClick={() => void (previewFirst ? withAsk("preview", setDepositNote, async () => { setPreview(null); setPreview(await cloakIpc.estimateZkapiWithdrawalFee()); }) : quoteWithdraw())} />;
  };

  const s = status?.state ?? null;
  return (
    <SubtlePanel className="space-y-3 p-3.5">
      <div className="flex flex-wrap items-center justify-between gap-2"><div className="flex items-center gap-2"><p className="text-[13px] font-semibold">zkAPI Deposit</p>{pill && <StatusPill tone={pill.tone}>{pill.label}</StatusPill>}</div><button type="button" disabled={!vmRunning || reading} onClick={() => void refresh()} className="cloak-btn-secondary inline-flex items-center gap-1"><RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${reading ? "animate-spin" : ""}`} />Refresh</button></div>
      {!vmRunning && <div className="flex min-h-9 items-center justify-between gap-3"><p className="min-w-0 text-[12px] leading-4 line-clamp-2 text-sec">{stop ? (stop.startAgain ? stop.title : `${stop.title} ${stop.remedy}`) : "Start Tor and the Sealed VM to see this wallet."}</p>{stop?.startAgain && <button type="button" disabled={starting} onClick={onStartAgain} className="cloak-btn-secondary shrink-0">{starting ? "Starting…" : "Start Again"}</button>}</div>}
      <NoteLine note={readStop ? { tone: "error", text: readStop } : status?.stop ? { tone: "error", text: status.stop } : null} lines={2} />
      {wallet && (
        <div className="space-y-2">
          <p className="text-[12.5px] font-medium">ETH Wallet</p>
          <div className="flex items-center gap-2"><p className="min-w-0 flex-1 truncate font-mono-cloak text-[11.5px]" title={wallet.funding.address}>{wallet.funding.address}</p><button type="button" onClick={() => onShowQr("ETH Wallet", wallet.funding.address, "ETH on Ethereum Mainnet")} className="cloak-btn-secondary inline-flex items-center gap-1"><QrCode aria-hidden="true" className="h-3.5 w-3.5" />QR</button></div>
          <KvList rows={[{ label: "Asset", value: "ETH · Ethereum Mainnet" }, { label: "Wallet Balance", value: ethText(wallet.funding.ethBalance) ?? "Not read" }, { label: "Send Pending", value: wallet.returning.transactionHash ? shortHash(wallet.returning.transactionHash) : "", show: wallet.returning.phase === "return_pending" }]} />
          <p className="text-[11.5px] leading-4 text-sec">Send only ETH on Ethereum Mainnet here, then move it into your zkAPI deposit below.</p>
          {wallet.returning.phase === "reverted" && <p className="text-[11.5px] leading-4 text-warn">The last ETH send failed on Ethereum. Your balance, less gas, stays in this wallet.</p>}
          {review?.route === "return" ? reviewBlock(review) : <RowAction block={sendBlock} label="Send ETH" disabled={sendBlock !== null} title="Sends ETH from this wallet to an address you type." onClick={() => setSend((p) => ({ ...p, open: true, err: null }))} />}
          <NoteLine note={walletNote} lines={2} />
        </div>
      )}
      {wallet && s && (
        <div className="space-y-2 pt-2.5 border-t border-hairline">
          {s.kind === "none" && (
            <div className="space-y-2">
              <KvList rows={[{ label: "Active Deposit", value: "$0.00 · None yet" }]} />
              <p className="text-[11.5px] leading-4 text-sec">{chainBal === 0n ? "Send ETH to your wallet above first, then deposit ETH here to unlock unlinkable one-time keys." : "Moves ETH from your wallet above into the zkAPI vault. Chats spend from this deposit using fresh one-time keys, and unused ETH can be withdrawn back to your wallet anytime within 30 days."}</p>
              {review?.route === "funding" ? reviewBlock(review) : <>
                <div className="flex flex-wrap items-center gap-1.5"><PresetChips options={USD_PRESETS} selected={dep.text} format={(a) => `$${a}`} onSelect={(text) => setDep({ text, wrong: false })} /><span className="pl-1 text-[12px] text-sec">$</span><input type="text" inputMode="decimal" value={dep.text} onChange={(e) => setDep({ text: e.target.value, wrong: false })} onKeyDown={(e) => { if (e.key === "Enter") pressDeposit(); }} aria-label="Deposit amount in US dollars" placeholder="10" className="cloak-input font-mono-cloak w-[80px]" /></div>
                <p className="text-[11.5px] leading-4 text-sec">Start with $5 to $10: $5 unlocks models up to Tier 25, and $10 or more leaves room for several flagship turns. Keep a little ETH in your wallet for withdrawal gas. Beta: untouched deposits expire after 30 days and can then be claimed by the operator, so withdraw unused ETH before day 30.</p>
                <p className={`min-h-4 text-[12px] leading-4 ${dep.wrong ? "text-err" : "text-warn"}`}>{dep.wrong ? "Enter an amount in dollars, like 10." : parseDepositDollars(dep.text).over50 ? "Over $50. Deposit only what you'll spend." : null}</p>
                <RowAction left={asking === "quote" ? "Getting an ETH quote over Tor…" : null} block={depositBlock} label="Get Deposit Quote" primary disabled={asking !== null || depositBlock !== null} title="Shows what the deposit and Ethereum fee cost in ETH before anything is sent." onClick={pressDeposit} />
              </>}
            </div>
          )}
          {s.kind === "depositing" && <div className="space-y-1.5"><KvList rows={[{ label: "Depositing", value: wallet.funding.transactionHash ? shortHash(wallet.funding.transactionHash) : "" }]} /><p className="text-[11.5px] text-sec">{ZK_STAGE[s.stage] ?? "Sent. Waiting for confirmation."}</p></div>}
          {(s.kind === "ready" || s.kind === "settling") && (
            <div className="space-y-1.5">
              <KvList rows={[{ label: "Balance", value: `${ethTextGwei(wallet.withdrawal.privateBalance)} · ${s.kind === "settling" ? "Settling the last request" : "Ready"}` }, { label: "Expires", value: expiryTs !== null ? formatDateTime(expiryTs, { dateStyle: "medium", timeStyle: "short" }) : "", show: expiryTs !== null }]} />
              {expiryTs !== null && <ToggleRow title="Auto-withdraw" description="Automatically withdraws unspent ETH back to your wallet 3 days before expiry while Cloak is open and running." checked={autoWithdraw} onChange={(on) => { setDepositNote(null); void cloakIpc.updateSettings({ autoWithdrawBeforeExpiry: on }).then(onStateUpdated).catch((e) => setDepositNote({ tone: "error", text: errText(e) })); }} />}
              <p className={`min-h-4 text-[12px] leading-4 ${band === "due" ? "text-err" : "text-warn"}`}>{expiryTs !== null && band === "near" ? `Expires ${formatDateTime(expiryTs, { day: "numeric", month: "short" })}. Withdraw before then.` : band === "due" ? "Expired. Withdraw now." : null}</p>
              <p className="text-[11.5px] leading-4 text-sec">After the expiry the service&apos;s operator can claim the deposit, spent or not. Chats spend from this deposit using fresh one-time keys. To add more ETH, withdraw first and make a new deposit.</p>
              {withdrawRow(band === "near" || band === "due", true)}
            </div>
          )}
          {s.kind === "withdrawing" && <div className="space-y-1.5"><KvList rows={[{ label: "Withdrawing", value: wallet.withdrawal.transactionHash ? shortHash(wallet.withdrawal.transactionHash) : "" }, { label: "To", value: wallet.withdrawal.destination ?? "", mono: true, show: Boolean(wallet.withdrawal.destination) }]} /><p className="text-[11.5px] text-sec">{ZK_PHASE[s.phase] ?? "Quoted. Review it to withdraw."}</p>{["quoted", "waiting_settlement", "waiting_funds", "reverted"].includes(s.phase) && withdrawRow(true, false)}</div>}
          {s.kind === "taken" && <p className="text-[12px] text-sec">This deposit was closed on Ethereum. Any ETH still in the wallet above can still be sent out.</p>}
          {s.kind === "failed" && <div className="flex items-center justify-between gap-2"><p className="text-[12px] text-err" title={s.phase}>The deposit stopped at a step Cloak can&apos;t continue from.</p><button type="button" disabled={reading} onClick={() => void refresh(true)} className="cloak-btn-secondary">Try Again</button></div>}
          <NoteLine note={depositNote} lines={3} />
        </div>
      )}
      <Disclosure title="Tiers" subtitle="What each deposit holds per turn" open={tiersOpen} onToggle={() => setTiersOpen((v) => !v)}>
        <div className="overflow-x-auto"><table className="w-full text-left text-[11.5px] tabular-nums"><thead><tr className="text-muted"><th className="py-1 pr-3 font-medium">Deposit</th><th className="py-1 pr-3 font-medium">Hold</th><th className="py-1 pr-3 font-medium">Tier</th><th className="py-1 font-medium">Models</th></tr></thead><tbody>{ZK_TIERS.map(([d, h, t, m]) => <tr key={t} className="border-t border-hairline"><td className="py-1.5 pr-3 font-medium">{d}</td><td className="py-1.5 pr-3">{h}</td><td className="py-1.5 pr-3">{t}</td><td className="py-1.5 text-sec">{m}</td></tr>)}</tbody></table></div>
      </Disclosure>
      <Modal open={send.open} title="Send ETH" onClose={() => setSend((p) => ({ ...p, open: false }))} maxWidth="max-w-md">
        <form className="space-y-3" onSubmit={(e) => { e.preventDefault(); reviewSend(); }}>
          <FormRow label="To"><input type="text" value={send.to} onChange={(e) => setSend((p) => ({ ...p, to: e.target.value }))} placeholder="0x…" aria-label="Recipient Ethereum address" className="cloak-input font-mono-cloak w-full" /></FormRow>
          <FormRow label="Amount" error={send.err}><div className="flex items-center gap-2"><input type="text" inputMode="decimal" value={send.amt} onChange={(e) => setSend((p) => ({ ...p, amt: e.target.value }))} placeholder="0.0" aria-label="Amount in ETH" className="cloak-input font-mono-cloak w-[160px]" /><span className="text-[12px] text-sec">ETH</span><button type="button" onClick={() => setSend((p) => ({ ...p, amt: ethExact(wallet?.funding.ethBalance ?? "") ?? "" }))} title="All of the balance, less the fee." className="cloak-btn-secondary">Max</button></div></FormRow>
          <p className="text-[11.5px] leading-4 text-sec">Beta: Ethereum Mainnet sends can&apos;t be undone. Check the address before confirming.</p>
          <ConfirmActionBar confirmLabel="Review" submitType="submit" onCancel={() => setSend((p) => ({ ...p, open: false }))} />
        </form>
      </Modal>
    </SubtlePanel>
  );
}

interface SentTopUp { amountMicroUsd: number; beforeUsdcMicro: number | null; beforeCreditUsd: number | null; }
const topUpSettled = (s: SentTopUp, u: number, c: number) => (s.beforeUsdcMicro !== null && s.beforeUsdcMicro - u >= s.amountMicroUsd) || (s.beforeCreditUsd !== null && Math.round((c - s.beforeCreditUsd) * 1_000_000) >= s.amountMicroUsd);

export function VeniceTopUpModal({ open, credit, uncertainTopUp = null, onStateUpdated, onRefresh, onAnnounce, onClose }: {
  open: boolean; credit: VeniceCreditBalanceDto | null; uncertainTopUp?: VeniceTopUpGuard | null;
  onStateUpdated?: (next: AppStateSnapshot) => void; onRefresh: () => Promise<VeniceCreditBalanceDto | null>; onAnnounce: (msg: string) => void; onClose: () => void;
}) {
  const [amountUsd, setAmountUsd] = useState("5"), [sent, setSent] = useState<SentTopUp | null>(null), prevUncertainRef = useRef(uncertainTopUp);
  const { note, setNote, confirming, setConfirming, busy, busyRef, run } = useBusyNote();
  useEffect(() => {
    if (prevUncertainRef.current && !uncertainTopUp) setSent(null);
    prevUncertainRef.current = uncertainTopUp;
  }, [uncertainTopUp]);
  useEffect(() => { if (!open && !busy && !uncertainTopUp) setSent(null); }, [open, busy, uncertainTopUp]);
  const least = credit?.topUpLeastMicroUsd ?? null, funds = credit?.walletBaseUsdcMicro ?? null;
  const activeUncertain = uncertainTopUp ? { amountMicroUsd: uncertainTopUp.amountMicroUsd, beforeUsdcMicro: uncertainTopUp.beforeUsdcMicroUsd, beforeCreditUsd: uncertainTopUp.beforeCreditMicroUsd !== null ? uncertainTopUp.beforeCreditMicroUsd / 1_000_000 : null } : sent;
  const handleClose = () => { if (!busy) onClose(); };

  const prepareTopUp = () => {
    if (busyRef.current || activeUncertain) return;
    const micros = parseTopUpUsd(amountUsd);
    const bad = micros === null ? "Enter a valid dollar amount (e.g. 5)." : least !== null && micros < least ? `Minimum top-up is ${dollarsToCents(least / 1_000_000)} USDC on Base.` : funds !== null && micros > funds ? `Not enough Base USDC in this wallet (${dollarsToCents(funds / 1_000_000)} available).` : null;
    if (bad || micros === null) return setNote({ tone: "error", text: bad! });
    const amt = dollarsToCents(micros / 1_000_000); setNote(null);
    setConfirming({
      title: "Top Up", confirmLabel: `Top Up ${amt}`, message: `Move ${amt} from your Base USDC wallet to Venice credit?\n\nThis signs a Base USDC transfer to Venice with no network fee. Top-ups can't be undone or refunded.`,
      onConfirm: () => void run(async () => {
        const before: SentTopUp = { amountMicroUsd: micros, beforeUsdcMicro: funds, beforeCreditUsd: credit?.walletCreditUsd ?? null };
        setSent(null); setNote({ tone: "muted", text: "Topping up…" });
        const o = await cloakIpc.topUpVeniceCredit(micros, funds, credit?.walletCreditUsd != null ? Math.round(credit.walletCreditUsd * 1_000_000) : null);
        if (o.outcome === "added") { const text = `Added ${dollarsToCents(o.credited)} credit.`; setNote({ tone: "ok", text }); onAnnounce(text); }
        else if (o.uncertain) { setSent(before); setNote({ tone: "warn", text: o.message }); } else setNote({ tone: "error", text: o.message });
        await onRefresh();
      }),
    });
  };
  const clearUncertain = async (text: string, announce?: string, swallow = false) => {
    const next = await cloakIpc.updateSettings({ clearVeniceUncertainTopUp: true }).catch((e) => { if (swallow) return null; throw e; });
    if (next) onStateUpdated?.(next); setSent(null); setNote({ tone: "ok", text }); if (announce) onAnnounce(announce);
  };

  return (
    <>
      <Modal open={open} title="Venice Credit" subtitle="Pays from your Base USDC wallet. No Base ETH needed." onClose={handleClose} maxWidth="max-w-md">
        <div className="space-y-4">
          <MetricStrip cols="grid-cols-1 sm:grid-cols-2" items={[{ label: "Credit", value: credit?.walletCreditUsd != null ? dollarsToCents(credit.walletCreditUsd) : (credit?.walletCreditStop ?? "Not read") }, { label: "Base USDC", value: funds !== null ? dollarsToCents(funds / 1_000_000) : "Not read" }]} />
          <div className="flex flex-wrap items-center gap-2"><PresetChips options={USD_PRESETS} selected={amountUsd} format={(p) => `$${p}`} onSelect={(p) => { setAmountUsd(p); setNote(null); }} /><input type="text" inputMode="decimal" value={amountUsd} placeholder="5" onChange={(e) => { setAmountUsd(e.target.value); setNote(null); }} aria-label="Top-up amount in US dollars" className="cloak-input font-mono-cloak w-[120px]" /></div>
          <div className="space-y-1 text-[11.5px] text-sec">{least !== null && <p>Minimum top-up: {dollarsToCents(least / 1_000_000)} USDC on Base.</p>}<p>Beta: top-ups are Base USDC transfers that can&apos;t be undone. Move only what you expect to spend.</p></div>
          {activeUncertain && (
            <AlertBanner tone="warn" role="alert">
              <p className="[overflow-wrap:anywhere]">A {dollarsToCents(activeUncertain.amountMicroUsd / 1_000_000)} Venice top-up is unconfirmed on Base. New top-ups are paused to prevent double-signing until you verify balances or clear this alert.</p>
              <div className="flex flex-wrap justify-end gap-2 pt-1">
                <button type="button" disabled={busy} className="cloak-btn-secondary" onClick={() => void run(async () => { const n = await onRefresh(); if (!activeUncertain || n?.walletBaseUsdcMicro == null || n.walletCreditUsd === null) return; if (topUpSettled(activeUncertain, n.walletBaseUsdcMicro, n.walletCreditUsd)) await clearUncertain(`Earlier ${dollarsToCents(activeUncertain.amountMicroUsd / 1_000_000)} top-up settled. Balances updated.`, undefined, true); else setNote({ tone: "warn", text: "Balances haven't changed yet. Your signed transfer may still settle on Base. Check again before clearing the alert." }); })}>Verify Balances</button>
                <button type="button" disabled={busy} className="cloak-btn-secondary" onClick={() => void run(() => clearUncertain("Cleared uncertain top-up alert. You can try again if balances stayed unchanged.", "Cleared Venice uncertain top-up alert"))}>Clear Alert</button>
              </div>
            </AlertBanner>
          )}
          <NoteLine note={note} lines={3} />
          <ConfirmActionBar cancelLabel="Close" confirmLabel="Top Up" busyLabel="Working…" busy={busy} disabled={Boolean(activeUncertain)} onCancel={handleClose} onConfirm={prepareTopUp} />
        </div>
      </Modal>
      <ConfirmPrompt confirming={confirming} onClear={() => setConfirming(null)} />
    </>
  );
}

const isArcAddr = (t: string) => { const b = /^0x([0-9a-fA-F]{40})$/.exec(t.trim())?.[1]; return b !== undefined && /[^0]/.test(b); };
const gatewayTone = (s: string): "green" | "amber" | "red" => { const w = s.toLowerCase(); return w === "complete" || w === "completed" ? "green" : w === "failed" || w === "expired" ? "red" : "amber"; };

export function ArcTransfersModal({ open, veniceAddress, onBalancesChanged, onAnnounce, onClose }: {
  open: boolean; veniceAddress: string | null; onBalancesChanged: () => Promise<unknown>; onAnnounce: (msg: string) => void; onClose: () => void;
}) {
  const [tab, setTab] = useState<"send" | "bridge">("send"), [route, setRoute] = useState<"gateway" | "cctp">("gateway");
  const [f, setF] = useState({ sendTo: "", sendAmt: "1", depAmt: "5", bridgeTo: "", bridgeAmt: "5", resume: "", gasWallet: (veniceAddress ? "venice" : "arc") as "venice" | "surplus" | "arc" });
  const [kept, setKept] = useState<ArcBridges>({ cctpBurns: [], gatewayTransfers: [] });
  const { note, setNote, confirming, setConfirming, busy, busyRef, run: runLocked } = useBusyNote();

  const loadKept = async () => { try { setKept(await cloakIpc.listArcBridges()); } catch (err) { setNote({ tone: "error", text: errText(err) }); } };
  useEffect(() => { if (open && veniceAddress && !f.bridgeTo) setF((p) => ({ ...p, bridgeTo: veniceAddress })); }, [open, veniceAddress, f.bridgeTo]);
  useEffect(() => { if (open) void loadKept(); else { setNote(null); setConfirming(null); } }, [open]);

  const setField = (p: Partial<typeof f>) => { setF((c) => ({ ...c, ...p })); setNote(null); };
  const run = (working: string, action: () => Promise<string>) => void runLocked(async () => { setNote({ tone: "muted", text: working }); const t = await action(); setNote({ tone: "ok", text: t }); onAnnounce(t); await onBalancesChanged(); }, loadKept);
  const askConfirm = (title: string, message: string, working: string, action: () => Promise<string>) => { setNote(null); setConfirming({ title, message, confirmLabel: "Confirm & Sign", onConfirm: () => run(working, action) }); };
  const parseArc = (amtRaw: string, addrRaw?: string) => {
    const micros = parseArcUsd(amtRaw); if (!micros) { setNote({ tone: "error", text: "Enter an amount above $0.00." }); return null; }
    const addr = addrRaw !== undefined ? addrRaw.trim() : "";
    if (addrRaw !== undefined && !isArcAddr(addr)) { setNote({ tone: "error", text: "That address does not read. Check it, then try again." }); return null; }
    return { micros, amt: exactUsd(micros), addr };
  };
  const prepareBridge = async () => {
    if (busyRef.current) return;
    const p = parseArc(f.bridgeAmt, f.bridgeTo); if (!p) return;
    if (route === "cctp") return askConfirm("Burn", `Burn ${p.amt} USDC on Arc for ${p.addr} on Base?\n\nCircle takes a small dynamic fast-transfer fee from the burn. When Circle is ready, choose a Base ETH wallet and press Mint to receive it on Base.\n\nCloak keeps the burn after it closes, so you can mint later.`, "Signing…", async () => { const r = await cloakIpc.circleCctpBurn(p.addr, p.micros); return r.confirmed === false ? `Broadcast ${p.amt} USDC burn on Arc (${shortHash(r.burnTxHash)}; confirmation timed out and was saved to journal). Check Status once Circle attests it.` : `Burned ${p.amt} USDC on Arc. Transaction ${shortHash(r.burnTxHash)}. Press Mint once Circle has finished it.`; });
    await runLocked(async () => {
      setNote({ tone: "muted", text: "Getting Circle's fee…" });
      const q = await cloakIpc.circleGatewayEstimate(p.addr, p.micros), fwd = q.forwardingFeeUSDC ? ` + forwarding ${q.forwardingFeeUSDC}` : "";
      askConfirm("Bridge", `Bridge ${p.amt} USDC from Arc to Base?\n\nThis signs a transfer from your Circle Gateway balance on Arc to ${p.addr} on Base.\n\nCircle's fee now: ${q.totalFeeUSDC} USDC (base ${q.baseFeeUSDC}${fwd} USDC). The most it can take is ${exactUsd(q.maxFeeMicros)}.`, "Signing…", async () => { const { transferId, mintTxHash, totalFeeUSDC } = await cloakIpc.circleGatewayTransfer(p.addr, p.micros, q.maxFeeMicros); return `Circle Gateway is sending ${p.amt} USDC from Arc to Base (${mintTxHash ? `Base transaction ${shortHash(mintTxHash)}` : transferId ? `transfer ${shortHash(transferId)}` : "signed"}${totalFeeUSDC ? `, fee ${totalFeeUSDC} USDC` : ""}).`; });
    });
  };
  const checkBurn = (h: string) => run("Checking…", async () => { const c = await cloakIpc.checkCctpBurn(h); return c.alreadyMinted ? `Burn ${shortHash(h.trim())} was already minted on Base — cleared from pending queue.` : c.ready ? "Circle is ready. Choose a Base ETH gas wallet and press Mint to receive it on Base." : `Circle hasn't finished burn ${shortHash(h.trim())} yet. Check again in a few seconds.`; });
  const textRow = (id: string, label: string, val: string, onChange: (v: string) => void, ph: string, extra?: ReactNode) => <div className="flex flex-wrap items-center gap-2"><label htmlFor={id} className="text-[12.5px] font-medium min-w-[72px] shrink-0">{label}</label><input id={id} type="text" value={val} onChange={(e) => onChange(e.target.value)} placeholder={ph} className="cloak-input font-mono-cloak min-w-0 flex-1" />{extra}</div>;
  const amtRow = (id: string, label: string, val: string, onChange: (v: string) => void, btn: string, onClick: () => void, primary = true) => <div className="flex flex-wrap items-center justify-between gap-2"><div className="flex items-center gap-2"><label htmlFor={id} className="text-[12.5px] font-medium min-w-[72px] shrink-0">{label}</label><span className="text-muted">$</span><input id={id} type="text" inputMode="decimal" value={val} onChange={(e) => onChange(e.target.value)} className="cloak-input font-mono-cloak w-[110px]" /></div><button type="button" disabled={busy} onClick={onClick} className={primary ? "cloak-btn-primary" : "cloak-btn-secondary"}>{btn}</button></div>;

  return (
    <>
      <Modal open={open} title="Arc USDC" subtitle="Arc is a public ledger. Anyone can see these transfers." onClose={onClose} maxWidth="max-w-lg">
        <div className="space-y-4">
          <SegmentedControl<"send" | "bridge"> ariaLabel="Arc action" value={tab} onChange={(n) => { setTab(n); setNote(null); }} options={[{ value: "send", label: "Send" }, { value: "bridge", label: "Bridge" }]} />
          <div className="grid grid-cols-1">
            <StackPane show={tab === "send"} className="space-y-3">
              {textRow("arc-recipient", "Recipient", f.sendTo, (sendTo) => setField({ sendTo }), "0x… Arc address")}
              {amtRow("arc-amount", "Amount", f.sendAmt, (sendAmt) => setField({ sendAmt }), "Send", () => { if (busyRef.current) return; const p = parseArc(f.sendAmt, f.sendTo); if (p) askConfirm("Send", `Send ${p.amt} USDC on Arc to ${p.addr}?\n\nAnyone can see this on Arc's public ledger, and it can't be undone once sent.`, "Sending…", async () => `Sent ${p.amt} USDC on Arc. Transaction ${shortHash((await cloakIpc.sendArcUsdc(p.addr, p.micros)).txHash)}.`); })}
            </StackPane>
            <StackPane show={tab === "bridge"} className="space-y-3">
              <SegmentedControl<"gateway" | "cctp"> ariaLabel="Bridge route" value={route} onChange={(n) => { setRoute(n); setNote(null); }} options={[{ value: "gateway", label: "Gateway" }, { value: "cctp", label: "CCTP V2" }]} />
              <div className="grid grid-cols-1">
                <StackPane show={route === "gateway"}>{amtRow("gw-deposit", "Deposit", f.depAmt, (depAmt) => setField({ depAmt }), "Deposit", () => { if (busyRef.current) return; const p = parseArc(f.depAmt); if (p) askConfirm("Deposit", `Deposit ${p.amt} USDC into Circle Gateway?\n\nThis approves and deposits it into your Circle Gateway balance on Arc, which only this wallet can spend. The network fee is paid in Arc USDC.`, "Depositing…", async () => `Deposited ${p.amt} USDC into Circle Gateway. Transaction ${shortHash((await cloakIpc.circleGatewayDeposit(p.micros)).depositTxHash)}.`); }, false)}</StackPane>
                <StackPane show={route === "cctp"}>{textRow("cctp-resume", "Resume", f.resume, (resume) => setField({ resume }), "0x… burn transaction", <button type="button" disabled={busy} onClick={() => checkBurn(f.resume)} className="cloak-btn-secondary shrink-0">Check</button>)}</StackPane>
              </div>
              {textRow("gw-recipient", "Recipient", f.bridgeTo, (bridgeTo) => setField({ bridgeTo }), "0x… Base address", veniceAddress && f.bridgeTo.trim().toLowerCase() !== veniceAddress.toLowerCase() ? <button type="button" onClick={() => setField({ bridgeTo: veniceAddress })} className="cloak-btn-secondary">Use Venice Wallet</button> : undefined)}
              {amtRow("gw-amount", route === "gateway" ? "Bridge" : "Burn", f.bridgeAmt, (bridgeAmt) => setField({ bridgeAmt }), route === "gateway" ? "Bridge" : "Burn", () => void prepareBridge())}
              {kept.cctpBurns.length > 0 && (
                <div className="space-y-2.5 pt-1 text-[12px]">
                  <div className="flex flex-wrap items-center justify-between gap-2"><label htmlFor="cctp-mint-gas-wallet" className="text-[11.5px] font-medium text-sec">Base ETH gas wallet for Mint</label><select id="cctp-mint-gas-wallet" value={f.gasWallet} disabled={busy} onChange={(e) => setField({ gasWallet: e.target.value as "venice" | "surplus" | "arc" })} className="cloak-input py-1 text-[11.5px]"><option value="venice">Venice Base Wallet</option><option value="surplus">Surplus Base Wallet</option><option value="arc">Arc Wallet</option></select></div>
                  {kept.cctpBurns.map((b) => (
                    <div key={b.burnTxHash} className="space-y-1">
                      <p className="flex items-center gap-2 font-medium tabular-nums">{b.amountMicroUnits > 0 ? `Burn ${exactUsd(b.amountMicroUnits)} USDC to Base` : "Burn to Base"}<StatusPill tone={b.ready ? "green" : "amber"}>{b.ready ? "Ready" : "Waiting"}</StatusPill></p>
                      <div className="flex items-center justify-between gap-2"><p className="font-mono-cloak min-w-0 truncate text-[11px] text-muted">{b.burnTxHash}</p><div className="flex shrink-0 gap-2"><button type="button" disabled={busy} onClick={() => checkBurn(b.burnTxHash)} className="cloak-btn-secondary">Check Status</button><button type="button" disabled={busy} onClick={() => run("Signing…", async () => { const r = await cloakIpc.circleCctpMint(b.burnTxHash, f.gasWallet); return r.alreadyMinted ? `Burn ${shortHash(b.burnTxHash.trim())} was already minted on Base — cleared from pending queue.` : `Minted ${b.amountMicroUnits > 0 ? `${exactUsd(b.amountMicroUnits)} ` : ""}USDC on Base. Transaction ${shortHash(r.mintTxHash)}.`; })} className="cloak-btn-primary">Mint</button><button type="button" disabled={busy} onClick={() => run("Clearing…", async () => { await cloakIpc.clearCctpBurn(b.burnTxHash); return `Cleared. To finish it later, use Resume with ${b.burnTxHash}.`; })} className="cloak-btn-secondary">Clear</button></div></div>
                    </div>
                  ))}
                </div>
              )}
              {kept.gatewayTransfers.slice(0, 3).map((rec) => <div key={rec.transferId} className="flex items-center justify-between gap-2 text-[12px]"><div className="min-w-0"><p className="flex items-center gap-2 font-medium tabular-nums">Gateway {exactUsd(rec.amountMicroUnits)} USDC to Base<StatusPill tone={gatewayTone(rec.status)}>{rec.status[0].toUpperCase() + rec.status.slice(1)}</StatusPill></p><p className="font-mono-cloak truncate text-[11px] text-muted">{rec.mintTxHash ?? rec.transferId}</p></div><button type="button" disabled={busy} onClick={() => run("Checking…", async () => { const l = await cloakIpc.circleGatewayStatus(rec.transferId); return `Circle Gateway transfer ${shortHash(rec.transferId)}: ${l.status}${l.mintTxHash ? `. Base transaction ${shortHash(l.mintTxHash)}` : ""}.`; })} className="cloak-btn-secondary shrink-0">Check Status</button></div>)}
            </StackPane>
          </div>
          <NoteLine note={note} lines={3} />
          <div className="flex justify-end"><button type="button" onClick={onClose} className="cloak-btn-secondary">Close</button></div>
        </div>
      </Modal>
      <ConfirmPrompt confirming={confirming} onClear={() => setConfirming(null)} />
    </>
  );
}
