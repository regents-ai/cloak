import { useEffect, useRef, useState, type ReactNode } from "react";
import { Check, Copy, Eye, EyeOff, QrCode, RefreshCw } from "lucide-react";
import {
  VAULT_WALLET_KIND_META, dollarsToCents, ethExact, ethText, ethTextGwei, exactUsd, parseArcUsd,
  parseDepositDollars, parseTopUpUsd, weiFromEth, zkapiBand, zkapiConfirmBlock, zkapiQuoteDollars,
  type AppStateSnapshot, type ArcBridges, type Stop, type VaultWalletDto, type VeniceCreditBalanceDto,
  type VeniceTopUpGuard, type ZkApiQuote, type ZkApiRoute, type ZkApiWalletStatusDto, type ZkApiWithdrawalFee,
} from "../types/cloak";
import { cloakIpc } from "../lib/ipc";
import { Disclosure, HoldToConfirmButton, Modal, SegmentedControl, StatusPill, Switch } from "./Controls";
import { AlertBanner, CopyButton, MetricStrip, QrCodeSvg, SubtlePanel } from "./primitives";

export function WalletQrModal({
  open, title, address, assetHint, onAnnounce, onClose,
}: {
  open: boolean; title: string; address: string; assetHint: string; onAnnounce: (msg: string) => void; onClose: () => void;
}) {
  return (
    <Modal open={open} title={title} subtitle={assetHint} onClose={onClose} maxWidth="max-w-sm">
      <div className="space-y-4 pt-3 text-center">
        {open && address && <QrCodeSvg value={address} size={200} />}
        <SubtlePanel className="px-3 py-2 text-left">
          <p className="font-mono-cloak select-all break-all text-[11.5px]">{address}</p>
        </SubtlePanel>
        <p className="text-[11.5px] text-warn">Send only {assetHint} to this address. Other assets can't be recovered.</p>
        <div className="flex justify-end gap-2">
          <CopyButton value={address} label="Copy" onAnnounce={onAnnounce} announceMsg="Copied wallet address" />
          <button type="button" onClick={onClose} className="cloak-btn-primary">Done</button>
        </div>
      </div>
    </Modal>
  );
}

export function PrivateKeyRevealModal({
  wallet, onAnnounce, onClose,
}: {
  wallet: VaultWalletDto | null; onAnnounce: (msg: string) => void; onClose: () => void;
}) {
  const [revealedKey, setRevealedKey] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);

  const reset = () => { setRevealedKey(null); setError(null); setCopied(false); };
  useEffect(reset, [wallet?.id]);

  const handleClose = () => { reset(); onClose(); };

  const handleReveal = async () => {
    if (!wallet) return;
    setBusy(true);
    setError(null);
    try {
      const res = await cloakIpc.revealWalletPrivateKey(wallet.id);
      if (res) setRevealedKey(res.privateKeyHex);
    } catch (err) {
      setError(fundsErrorText(err));
    } finally {
      setBusy(false);
    }
  };

  const handleCopy = async () => {
    if (!revealedKey) return;
    try {
      await cloakIpc.copyPrivateKey(revealedKey);
      setCopied(true);
      onAnnounce("Private key copied. The clipboard clears in 60 seconds.");
    } catch {
      setError("Couldn't copy the key. Select it and copy it by hand.");
    }
  };

  return (
    <Modal open={wallet !== null} title="Private Key"
      subtitle={wallet ? `${wallet.label} (${VAULT_WALLET_KIND_META[wallet.kind].label})` : undefined}
      onClose={handleClose} maxWidth="max-w-md">
      <div className="space-y-4 pt-3">
        <AlertBanner tone="warn">
          <p>Anyone with this key controls every asset in this wallet. Keep it off screenshots, cloud notes, and chat logs.</p>
        </AlertBanner>
        {revealedKey === null ? (
          <div className="flex justify-end gap-2">
            <button type="button" onClick={handleClose} className="cloak-btn-secondary">Cancel</button>
            <HoldToConfirmButton disabled={busy} onConfirm={handleReveal}
              holdingLabel={<><Eye aria-hidden="true" className="h-3.5 w-3.5" />Keep holding…</>}
              className="cloak-btn-danger inline-flex items-center gap-1.5">
              <Eye aria-hidden="true" className="h-3.5 w-3.5" />
              {busy ? "Confirming…" : "Hold to Reveal Key"}
            </HoldToConfirmButton>
          </div>
        ) : (
          <div className="space-y-3">
            <div className="rounded-[8px] bg-subtle border border-strong p-3">
              <p className="font-mono-cloak select-all break-all text-[12px]">{revealedKey}</p>
            </div>
            <p className="text-[11.5px] text-sec">A copied key is cleared from the clipboard after 60 seconds.</p>
            <div className="flex justify-end gap-2">
              <button type="button" onClick={() => void handleCopy()} className="cloak-btn-secondary inline-flex items-center gap-1.5">
                {copied ? <Check aria-hidden="true" className="h-3.5 w-3.5 text-ok" /> : <Copy aria-hidden="true" className="h-3.5 w-3.5" />}
                {copied ? "Copied" : "Copy Key"}
              </button>
              <button type="button" onClick={handleClose} className="cloak-btn-primary inline-flex items-center gap-1.5">
                <EyeOff aria-hidden="true" className="h-3.5 w-3.5" />
                Hide
              </button>
            </div>
          </div>
        )}
        <p role="alert" className="min-h-[36px] text-[12px] text-err">{error}</p>
      </div>
    </Modal>
  );
}

type ZkApiReview =
  | { route: "funding"; quote: ZkApiQuote; microUsd: number }
  | { route: "withdrawal"; quote: ZkApiQuote }
  | { route: "return"; quote: ZkApiQuote; to: string; wei: string };

const ZKAPI_STAGE: Record<string, string> = {
  fee_wait: "Waiting for ETH for the fee.",
  finalizing: "Waiting for final confirmation.",
  activating: "Activating the deposit.",
  failed_finalizing: "The deposit failed on Ethereum. Waiting for finality.",
};

const ZKAPI_PHASE: Record<string, string> = {
  waiting_settlement: "Waiting for the last request to settle.",
  waiting_funds: "Waiting for ETH for the fee.",
  confirming: "Confirming with the service.",
  withdrawal_pending: "Sent. Waiting for confirmation.",
  reverted: "The last withdrawal failed on Ethereum. Get a new quote to try again.",
};

const REQUOTE_PHASES = ["quoted", "waiting_settlement", "waiting_funds", "reverted"];

const ZKAPI_TIERS = [
  { deposit: "$5+", hold: "$4.50", tier: "Tier 25", models: "Claude Fable 5.2, GPT-5.6 Terra Pro, GPT-5.6 Sol Pro" },
  { deposit: "$3+", hold: "$3.00", tier: "Tier 5", models: "Claude Opus 5.5, GPT-5.6 Sol, Qwen 3.8 Max Prime" },
  { deposit: "$2+", hold: "$2.00", tier: "Tier 3", models: "Claude Sonnet 5.5 (default), GPT-5.6 Terra, Grok 4.7" },
  { deposit: "$1+", hold: "$1.00", tier: "Tier 1", models: "Claude Haiku 5.5, GPT-5.6 Luna, Gemini 3.8 Flash, DeepSeek V4.1 Flash" },
];

const ETH_ADDRESS = /^0x[0-9a-fA-F]{40}$/;
const digits = (text: string | null | undefined) => (text && /^\d+$/.test(text) ? BigInt(text) : null);
const countdown = (ms: number) => {
  const s = Math.max(0, Math.ceil(ms / 1000));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
};
const sentNote = (route: ZkApiRoute, tx: string | null) => {
  const what = route === "funding" ? "Deposit" : route === "withdrawal" ? "Withdrawal" : "ETH";
  return tx ? `${what} sent. Transaction ${shortHash(tx)}` : `${what} sent.`;
};

const ZK_STATE_PILL: Record<string, { tone: "green" | "amber" | "red" | "neutral"; label: string }> = {
  ready: { tone: "green", label: "Ready" },
  settling: { tone: "amber", label: "Settling" },
  depositing: { tone: "amber", label: "Depositing" },
  withdrawing: { tone: "amber", label: "Withdrawing" },
  taken: { tone: "neutral", label: "Closed" },
  failed: { tone: "red", label: "Stopped" },
  none: { tone: "neutral", label: "None" },
};

const Kv = ({ label, value }: { label: string; value: ReactNode }) => (
  <div className="flex items-baseline justify-between gap-3 text-[12px]">
    <span className="text-sec">{label}</span>
    <span className="min-w-0 truncate text-right tabular-nums">{value}</span>
  </div>
);

export function ZkApiFundsSection({
  vmRunning, stop, starting, onStartAgain, autoWithdraw, onStateUpdated, onBalancesChanged, onShowQr, onAnnounce,
}: {
  vmRunning: boolean; stop: Stop | null; starting: boolean; onStartAgain: () => void; autoWithdraw: boolean;
  onStateUpdated: (next: AppStateSnapshot) => void; onBalancesChanged: () => Promise<unknown>;
  onShowQr: (title: string, address: string, assetHint: string) => void; onAnnounce: (msg: string) => void;
}) {
  const [status, setStatus] = useState<ZkApiWalletStatusDto | null>(null);
  const [readStop, setReadStop] = useState<string | null>(null);
  const [reading, setReading] = useState(false);
  const [review, setReview] = useState<ZkApiReview | null>(null);
  const [preview, setPreview] = useState<ZkApiWithdrawalFee | null>(null);
  const [asking, setAsking] = useState<"quote" | "preview" | "approve" | null>(null);
  const [depositNote, setDepositNote] = useState<Note | null>(null);
  const [walletNote, setWalletNote] = useState<Note | null>(null);
  const [depositText, setDepositText] = useState("");
  const [depositWrong, setDepositWrong] = useState(false);
  const [sendOpen, setSendOpen] = useState(false);
  const [sendTo, setSendTo] = useState("");
  const [sendAmount, setSendAmount] = useState("");
  const [sendWrong, setSendWrong] = useState<string | null>(null);
  const [tiersOpen, setTiersOpen] = useState(false);
  const [now, setNow] = useState(() => Date.now());
  const mountedRef = useRef(true);
  const askingRef = useRef(false);
  const refreshingRef = useRef(false);
  const readStopRef = useRef<string | null>(null);
  readStopRef.current = readStop;

  useEffect(() => {
    mountedRef.current = true;
    return () => { mountedRef.current = false; };
  }, []);

  const prune = (next: ZkApiWalletStatusDto) => {
    const kind = next.state.kind;
    if (kind !== "ready" && kind !== "settling") setPreview(null);
    setReview((cur) => {
      if (!cur) return cur;
      if (cur.route === "funding") return kind === "depositing" || kind === "ready" || kind === "settling" ? null : cur;
      if (cur.route === "withdrawal") {
        const moved = next.state.kind === "withdrawing" && !["quoted", "reverted"].includes(next.state.phase);
        return moved || kind === "none" || kind === "taken" ? null : cur;
      }
      return next.wallet.returning.phase === "return_pending" ? null : cur;
    });
  };

  const refresh = async (retry = false) => {
    if (refreshingRef.current && !retry) return;
    refreshingRef.current = true;
    if (mountedRef.current) setReading(true);
    try {
      const next = await cloakIpc.getZkapiWalletStatus(retry);
      if (!mountedRef.current) return;
      setStatus(next);
      setReadStop(null);
      prune(next);
    } catch (err) {
      if (mountedRef.current) setReadStop(fundsErrorText(err));
    } finally {
      refreshingRef.current = false;
      if (mountedRef.current) setReading(false);
    }
  };

  useEffect(() => {
    if (vmRunning) void refresh();
    else { setStatus(null); setReview(null); setPreview(null); setReadStop(null); }
  }, [vmRunning]);

  const moving = status !== null && (["depositing", "withdrawing", "settling"].includes(status.state.kind) || status.wallet.returning.phase === "return_pending");
  const reviewLive = review !== null && review.quote.expiresAt > now && readStop === null;
  // Chained setTimeout loop so repeated identical errors never stall polling.
  useEffect(() => {
    if (!vmRunning || (!moving && !reviewLive)) return;
    let active = true;
    let id: number | undefined;
    const schedule = () => {
      id = window.setTimeout(async () => {
        if (!active) return;
        await refresh();
        if (active) schedule();
      }, readStopRef.current ? 15_000 : 10_000);
    };
    schedule();
    return () => { active = false; if (id !== undefined) window.clearTimeout(id); };
  }, [vmRunning, moving, reviewLive]);

  const ticking = review !== null && review.route !== "return";
  useEffect(() => {
    const id = window.setInterval(() => setNow(Date.now()), ticking ? 1000 : 60_000);
    return () => window.clearInterval(id);
  }, [ticking]);

  const noteFor = (route: ZkApiRoute) => (route === "return" ? setWalletNote : setDepositNote);

  const ask = async (route: ZkApiRoute, make: () => Promise<ZkApiReview>) => {
    if (askingRef.current) return;
    askingRef.current = true;
    const setNote = noteFor(route);
    setAsking("quote"); setNote(null); setPreview(null);
    try {
      const next = await make();
      if (mountedRef.current) { setReview(next); setNow(Date.now()); }
    } catch (err) {
      if (mountedRef.current) setNote({ tone: "error", text: fundsErrorText(err) });
    } finally {
      askingRef.current = false;
      if (mountedRef.current) setAsking(null);
    }
  };

  const quoteDeposit = (microUsd: number) => ask("funding", async () => ({ route: "funding", quote: await cloakIpc.quoteZkapiDeposit(microUsd), microUsd }));
  const quoteWithdrawal = () => ask("withdrawal", async () => ({ route: "withdrawal", quote: await cloakIpc.quoteZkapiWithdrawal() }));
  const quoteTransfer = (to: string, wei: string) => ask("return", async () => ({ route: "return", quote: await cloakIpc.quoteZkapiSendEth(to, wei), to, wei }));

  const previewWithdrawal = async () => {
    if (askingRef.current) return;
    askingRef.current = true;
    setAsking("preview"); setDepositNote(null); setPreview(null);
    try {
      const est = await cloakIpc.estimateZkapiWithdrawalFee();
      if (mountedRef.current) setPreview(est);
    } catch (err) {
      if (mountedRef.current) setDepositNote({ tone: "error", text: fundsErrorText(err) });
    } finally {
      askingRef.current = false;
      if (mountedRef.current) setAsking(null);
    }
  };

  const confirm = async (shown: ZkApiReview) => {
    if (askingRef.current) return;
    if (shown.quote.expiresAt <= Date.now()) {
      if (shown.route === "funding") await quoteDeposit(shown.microUsd);
      else if (shown.route === "withdrawal") await quoteWithdrawal();
      else await quoteTransfer(shown.to, shown.wei);
      return;
    }
    askingRef.current = true;
    const setNote = noteFor(shown.route);
    setAsking("approve"); setNote(null);
    try {
      const outcome = await cloakIpc.approveZkapiQuote(shown.route, shown.quote.id);
      if (!mountedRef.current) return;
      if (outcome.outcome === "sent") {
        setReview((cur) => (cur?.quote.id === shown.quote.id ? null : cur));
        const text = sentNote(shown.route, outcome.transaction);
        setNote({ tone: "ok", text });
        onAnnounce(text);
        await refresh();
        void onBalancesChanged().catch(() => undefined);
      } else {
        if (outcome.stale) setReview((cur) => (cur?.quote.id === shown.quote.id ? { ...cur, quote: { ...cur.quote, expiresAt: 0 } } : cur));
        setNote({ tone: "error", text: outcome.message });
      }
    } catch (err) {
      if (mountedRef.current) setNote({ tone: "error", text: fundsErrorText(err) });
    } finally {
      askingRef.current = false;
      if (mountedRef.current) setAsking(null);
    }
  };

  const cancelReview = () => { setReview(null); setPreview(null); };

  const setAutoWithdraw = async (on: boolean) => {
    setDepositNote(null);
    try { onStateUpdated(await cloakIpc.updateSettings({ autoWithdrawBeforeExpiry: on })); }
    catch (err) { setDepositNote({ tone: "error", text: fundsErrorText(err) }); }
  };

  const pressDeposit = () => {
    const { micros } = parseDepositDollars(depositText);
    if (micros === null) return setDepositWrong(true);
    setDepositWrong(false);
    void quoteDeposit(micros);
  };

  const reviewSend = () => {
    const to = sendTo.trim();
    if (!ETH_ADDRESS.test(to)) return setSendWrong("Enter an Ethereum address: 0x and 40 characters.");
    const wei = weiFromEth(sendAmount);
    if (wei === null) return setSendWrong("Enter an amount in ETH, such as 0.005.");
    const balance = status?.wallet.funding.ethBalance ?? "";
    const held = digits(balance);
    if (held !== null && BigInt(wei) > held) return setSendWrong("That's more than the balance.");
    setSendWrong(null);
    setSendOpen(false);
    void quoteTransfer(to, wei === balance ? "" : wei);
  };

  const wallet = status?.wallet ?? null;
  const chain = wallet?.view.chain ?? null;
  const chainBalance = digits(chain?.balanceWei);
  const chainNote = chain?.note?.status ?? null;
  const depositBlock = chain ? (chain.paused ? "Paused by operator" : chainNote === "active" ? "One deposit at a time" : null) : null;
  const withdrawBlock = chain ? (chain.paused ? "Paused by operator" : chainNote !== "active" ? "Nothing to withdraw" : null) : null;
  const sendBlock = chain ? (chainNote === "active" ? "Withdraw active deposit first" : chainBalance === 0n ? "Nothing to send" : null) : null;
  const expiryTs = wallet?.view.wallet.note?.expiryTs ?? null;
  const band = expiryTs !== null ? zkapiBand(expiryTs, now) : null;

  const pillSpec = status ? (status.state.kind === "ready" && band === "due" ? { tone: "red" as const, label: "Expired" } : ZK_STATE_PILL[status.state.kind]) : null;

  const reviewBlock = (shown: ZkApiReview) => {
    const { quote } = shown;
    const timed = shown.route !== "return";
    const expired = quote.expiresAt <= now;
    const block = status ? zkapiConfirmBlock(status, shown.route, quote) : null;
    const cost = (wei: string) => {
      const eth = ethText(wei);
      if (!eth) return "Not read";
      const dollars = zkapiQuoteDollars(quote, wei);
      return dollars === null ? eth : `${eth}, about ${dollarsToCents(dollars)}`;
    };
    const title = shown.route === "funding" ? "Confirm Deposit" : shown.route === "withdrawal" ? "Confirm Withdrawal" : "Confirm Send";
    const balance = digits(chain?.balanceWei);
    const total = digits(quote.requiredTotalWei);
    const fee = digits(quote.requiredFeeWei);
    const lowGas = shown.route === "funding" && balance !== null && total !== null && fee !== null && balance >= total && balance - total < fee;
    const busyText = asking === "quote" ? "Getting a new quote over Tor…" : asking === "approve" ? "Sending on Ethereum over Tor…" : null;
    return (
      <div className="space-y-1.5 rounded-[7px] bg-card border border-strong p-2.5">
        {shown.route === "funding" && (
          <>
            <Kv label="Amount" value={dollarsToCents((quote.inputMicroUsd ?? shown.microUsd) / 1_000_000)} />
            <Kv label="Deposit" value={ethText(quote.principalWei) ?? "Not read"} />
          </>
        )}
        {shown.route === "withdrawal" && <Kv label="Amount" value={ethTextGwei(quote.amount)} />}
        {shown.route === "return" && <Kv label="Amount" value={ethText(quote.principalWei) ?? "Not read"} />}
        {quote.destination && <Kv label="To" value={<span className="font-mono-cloak" title={quote.destination}>{quote.destination}</span>} />}
        <Kv label="Fee" value={ethText(quote.requiredFeeWei) ? `Up to ${cost(quote.requiredFeeWei)}` : "Not read"} />
        <Kv label="Total" value={cost(quote.requiredTotalWei)} />
        <p className={`min-h-8 text-[11.5px] leading-4 ${timed && expired ? "text-warn" : "text-sec"}`}>
          {timed
            ? expired
              ? "This 30-second quote expired before you confirmed. Press New Quote for a fresh ETH rate and fee."
              : `Press ${title} before the timer runs out to sign and send on Ethereum Mainnet.`
            : null}
        </p>
        {lowGas && (
          <p className="text-[11.5px] leading-4 text-warn">
            Leaves less than one transaction&apos;s gas in your wallet. Keep a small ETH buffer so you can withdraw unused funds before day 30.
          </p>
        )}
        <p className="text-[11.5px] leading-4 text-sec">
          {shown.route === "funding"
            ? "Beta: Ethereum Mainnet deposits can't be undone. Untouched zkAPI deposits expire after 30 days, so withdraw unused ETH before day 30."
            : shown.route === "return"
              ? "Beta: Ethereum Mainnet sends can't be undone. Check the address and fee before confirming."
              : "This withdrawal is reserved and zkAPI chats are paused until it completes. Press Confirm Withdrawal to sign and send on Ethereum Mainnet, or Close to finish it later."}
        </p>
        <div className="flex flex-wrap items-center gap-2 pt-1">
          <span className="text-[12px] tabular-nums text-sec">
            {busyText ?? (timed ? (expired ? "Quote expired" : `Quote valid for ${countdown(quote.expiresAt - now)}`) : null)}
          </span>
          <span className="ml-auto text-[12px] text-sec">{!expired && block}</span>
          <button type="button" disabled={asking === "approve"} onClick={cancelReview} className="cloak-btn-secondary">{shown.route === "withdrawal" ? "Close" : "Cancel"}</button>
          <button type="button" disabled={asking !== null || (!expired && block !== null)} onClick={() => void confirm(shown)} className="cloak-btn-primary">
            {expired ? (timed ? "New Quote" : "Update Fee") : title}
          </button>
        </div>
      </div>
    );
  };

  const previewBlock = (estimate: ZkApiWithdrawalFee) => {
    const shortfall = digits(estimate.shortfallWei);
    const block = chain?.paused ? "Paused by operator"
      : shortfall !== null && shortfall > 0n ? `Your wallet needs at least ${ethText(estimate.shortfallWei, true)} more for gas before a withdrawal can start.`
      : null;
    return (
      <div className="space-y-1.5 rounded-[7px] bg-card border border-strong p-2.5">
        {wallet && <Kv label="Amount" value={ethTextGwei(wallet.withdrawal.privateBalance)} />}
        {wallet && <Kv label="To" value={<span className="font-mono-cloak" title={wallet.funding.address}>{wallet.funding.address}</span>} />}
        <Kv label="Estimated Fee" value={ethText(estimate.feeReserveWei) ? `Up to ${ethText(estimate.feeReserveWei)}` : "Not read"} />
        <p className={`min-h-8 text-[11.5px] leading-4 ${block ? "text-warn" : "text-sec"}`}>
          {block ? `${block} Your deposit still pays for chats.` : "Starting a withdrawal reserves this deposit and pauses zkAPI chats until it completes. Cancel now to keep your deposit active."}
        </p>
        <div className="flex items-center justify-end gap-2">
          <span className="mr-auto text-[12px] text-sec">{asking === "quote" ? "Preparing the withdrawal over Tor…" : null}</span>
          <button type="button" disabled={asking !== null} onClick={cancelReview} className="cloak-btn-secondary">Cancel</button>
          <button type="button" disabled={asking !== null || block !== null} onClick={() => void quoteWithdrawal()} className="cloak-btn-primary">Start Withdrawal</button>
        </div>
      </div>
    );
  };

  const withdrawRow = (prominent: boolean, previewFirst: boolean) => {
    if (review?.route === "withdrawal") return reviewBlock(review);
    if (previewFirst && preview) return previewBlock(preview);
    return (
      <div className="flex flex-wrap items-center justify-end gap-2">
        <span className="mr-auto text-[12px] text-sec">
          {asking === "preview" ? "Checking the Ethereum gas fee over Tor…" : asking === "quote" ? "Preparing the withdrawal over Tor…" : null}
        </span>
        {withdrawBlock && <span className="text-[12px] text-sec">{withdrawBlock}</span>}
        <button type="button" disabled={asking !== null || withdrawBlock !== null}
          onClick={() => void (previewFirst ? previewWithdrawal() : quoteWithdrawal())}
          title="Checks the Ethereum gas fee before a withdrawal starts."
          className={prominent ? "cloak-btn-primary" : "cloak-btn-secondary"}>
          Withdraw
        </button>
      </div>
    );
  };

  const depositBody = (() => {
    if (!status || !wallet) return null;
    const state = status.state;
    switch (state.kind) {
      case "none": {
        const { over50 } = parseDepositDollars(depositText);
        return (
          <div className="space-y-2">
            <Kv label="Active Deposit" value="$0.00 · None yet" />
            <p className="text-[11.5px] leading-4 text-sec">
              {chainBalance === 0n
                ? "Send ETH to your wallet above first, then deposit ETH here to unlock unlinkable one-time keys."
                : "Moves ETH from your wallet above into the zkAPI vault. Chats spend from this deposit using fresh one-time keys, and unused ETH can be withdrawn back to your wallet anytime within 30 days."}
            </p>
            {review?.route === "funding" ? reviewBlock(review) : (
              <>
                <div className="flex flex-wrap items-center gap-1.5">
                  {["5", "10", "20"].map((amount) => (
                    <button key={amount} type="button" onClick={() => { setDepositText(amount); setDepositWrong(false); }}
                      className={`cloak-btn-secondary px-2.5 py-1 text-[12px] ${depositText === amount ? "!border-cta" : ""}`}>
                      ${amount}
                    </button>
                  ))}
                  <span className="pl-1 text-[12px] text-sec">$</span>
                  <input type="text" inputMode="decimal" value={depositText}
                    onChange={(e) => { setDepositText(e.target.value); setDepositWrong(false); }}
                    onKeyDown={(e) => { if (e.key === "Enter") pressDeposit(); }}
                    aria-label="Deposit amount in US dollars" placeholder="10" className="cloak-input font-mono-cloak w-[80px]" />
                </div>
                <p className="text-[11.5px] leading-4 text-sec">
                  Start with $5 to $10: $5 unlocks models up to Tier 25, and $10 or more leaves room for several flagship turns. Keep a little ETH in your wallet for withdrawal gas. Beta: untouched deposits expire after 30 days and can then be claimed by the operator, so withdraw unused ETH before day 30.
                </p>
                <p className={`min-h-4 text-[12px] leading-4 ${depositWrong ? "text-err" : "text-warn"}`}>
                  {depositWrong ? "Enter an amount in dollars, like 10." : over50 ? "Over $50. Deposit only what you'll spend." : null}
                </p>
                <div className="flex flex-wrap items-center justify-end gap-2">
                  <span className="mr-auto text-[12px] text-sec">{asking === "quote" ? "Getting an ETH quote over Tor…" : null}</span>
                  {depositBlock && <span className="text-[12px] text-sec">{depositBlock}</span>}
                  <button type="button" disabled={asking !== null || depositBlock !== null} onClick={pressDeposit}
                    title="Shows what the deposit and Ethereum fee cost in ETH before anything is sent." className="cloak-btn-primary">
                    Get Deposit Quote
                  </button>
                </div>
              </>
            )}
          </div>
        );
      }
      case "depositing":
        return (
          <div className="space-y-1.5">
            <Kv label="Depositing" value={wallet.funding.transactionHash ? shortHash(wallet.funding.transactionHash) : ""} />
            <p className="text-[11.5px] text-sec">{ZKAPI_STAGE[state.stage] ?? "Sent. Waiting for confirmation."}</p>
          </div>
        );
      case "ready":
      case "settling":
        return (
          <div className="space-y-1.5">
            <Kv label="Balance" value={`${ethTextGwei(wallet.withdrawal.privateBalance)} · ${state.kind === "settling" ? "Settling the last request" : "Ready"}`} />
            {expiryTs !== null && <Kv label="Expires" value={new Date(expiryTs * 1000).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" })} />}
            {expiryTs !== null && (
              <div className="flex items-center justify-between gap-3">
                <div>
                  <p className="text-[12.5px] font-medium">Auto-withdraw</p>
                  <p className="text-[11.5px] leading-4 text-sec">Automatically withdraws unspent ETH back to your wallet 3 days before expiry while Cloak is open and running.</p>
                </div>
                <Switch label="Auto-withdraw" checked={autoWithdraw} onChange={(on) => void setAutoWithdraw(on)} />
              </div>
            )}
            <p className={`min-h-4 text-[12px] leading-4 ${band === "due" ? "text-err" : "text-warn"}`}>
              {expiryTs !== null && band === "near"
                ? `Expires ${new Date(expiryTs * 1000).toLocaleDateString(undefined, { day: "numeric", month: "short" })}. Withdraw before then.`
                : band === "due" ? "Expired. Withdraw now." : null}
            </p>
            <p className="text-[11.5px] leading-4 text-sec">
              After the expiry the service&apos;s operator can claim the deposit, spent or not. Chats spend from this deposit using fresh one-time keys. To add more ETH, withdraw first and make a new deposit.
            </p>
            {withdrawRow(band === "near" || band === "due", true)}
          </div>
        );
      case "withdrawing":
        return (
          <div className="space-y-1.5">
            <Kv label="Withdrawing" value={wallet.withdrawal.transactionHash ? shortHash(wallet.withdrawal.transactionHash) : ""} />
            <p className="text-[11.5px] text-sec">{ZKAPI_PHASE[state.phase] ?? "Quoted. Review it to withdraw."}</p>
            {wallet.withdrawal.destination && <Kv label="To" value={<span className="font-mono-cloak" title={wallet.withdrawal.destination}>{wallet.withdrawal.destination}</span>} />}
            {REQUOTE_PHASES.includes(state.phase) && withdrawRow(true, false)}
          </div>
        );
      case "taken":
        return <p className="text-[12px] text-sec">This deposit was closed on Ethereum. Any ETH still in the wallet above can still be sent out.</p>;
      case "failed":
        return (
          <div className="flex items-center justify-between gap-2">
            <p className="text-[12px] text-err" title={state.phase}>The deposit stopped at a step Cloak can&apos;t continue from.</p>
            <button type="button" onClick={() => void refresh(true)} className="cloak-btn-secondary">Try Again</button>
          </div>
        );
    }
  })();

  return (
    <SubtlePanel className="space-y-3 p-3.5">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <p className="text-[13px] font-semibold">zkAPI Deposit</p>
          {pillSpec && <StatusPill tone={pillSpec.tone}>{pillSpec.label}</StatusPill>}
        </div>
        <button type="button" disabled={!vmRunning} onClick={() => void refresh()} className="cloak-btn-secondary inline-flex items-center gap-1">
          <RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${reading ? "animate-spin" : ""}`} />
          Refresh
        </button>
      </div>

      {!vmRunning && (
        <div className="flex h-9 items-center justify-between gap-3">
          <p className="min-w-0 text-[12px] leading-4 line-clamp-2 text-sec">
            {stop ? (stop.startAgain ? stop.title : `${stop.title} ${stop.remedy}`) : "Start Tor and the Sealed VM to see this wallet."}
          </p>
          {stop?.startAgain && (
            <button type="button" disabled={starting} onClick={onStartAgain} className="cloak-btn-secondary shrink-0">
              {starting ? "Starting…" : "Start Again"}
            </button>
          )}
        </div>
      )}

      <NoteLine note={readStop ? { tone: "error", text: readStop } : status?.stop ? { tone: "error", text: status.stop } : null} lines={2} />

      {wallet && (
        <div className="space-y-2">
          <p className="text-[12.5px] font-medium">ETH Wallet</p>
          <div className="flex items-center gap-2">
            <p className="min-w-0 flex-1 truncate font-mono-cloak text-[11.5px]" title={wallet.funding.address}>{wallet.funding.address}</p>
            <button type="button" onClick={() => onShowQr("ETH Wallet", wallet.funding.address, "ETH on Ethereum Mainnet")}
              className="cloak-btn-secondary inline-flex items-center gap-1">
              <QrCode aria-hidden="true" className="h-3.5 w-3.5" />
              QR
            </button>
          </div>
          <Kv label="Asset" value="ETH · Ethereum Mainnet" />
          <Kv label="Wallet Balance" value={ethText(wallet.funding.ethBalance) ?? "Not read"} />
          <p className="text-[11.5px] leading-4 text-sec">Send only ETH on Ethereum Mainnet here, then move it into your zkAPI deposit below.</p>
          {wallet.returning.phase === "return_pending" && <Kv label="Send Pending" value={wallet.returning.transactionHash ? shortHash(wallet.returning.transactionHash) : ""} />}
          {wallet.returning.phase === "reverted" && (
            <p className="text-[11.5px] leading-4 text-warn">The last ETH send failed on Ethereum. Your balance, less gas, stays in this wallet.</p>
          )}
          {review?.route === "return" ? reviewBlock(review) : (
            <div className="flex flex-wrap items-center justify-end gap-2">
              {sendBlock && <span className="mr-auto text-[12px] text-sec">{sendBlock}</span>}
              <button type="button" disabled={asking !== null || sendBlock !== null} onClick={() => { setSendWrong(null); setSendOpen(true); }}
                title="Sends ETH from this wallet to an address you type." className="cloak-btn-secondary">
                Send ETH
              </button>
            </div>
          )}
          <NoteLine note={walletNote} lines={2} />
        </div>
      )}

      {depositBody && (
        <div className="space-y-2 pt-2.5 border-t border-hairline">
          {depositBody}
          <NoteLine note={depositNote} lines={3} />
        </div>
      )}

      <Disclosure title="Tiers" subtitle="What each deposit holds per turn" open={tiersOpen} onToggle={() => setTiersOpen((v) => !v)}>
        <div className="overflow-x-auto">
          <table className="w-full text-left text-[11.5px] tabular-nums">
            <thead>
              <tr className="text-muted">
                <th className="py-1 pr-3 font-medium">Deposit</th>
                <th className="py-1 pr-3 font-medium">Hold</th>
                <th className="py-1 pr-3 font-medium">Tier</th>
                <th className="py-1 font-medium">Models</th>
              </tr>
            </thead>
            <tbody>
              {ZKAPI_TIERS.map((t) => (
                <tr key={t.tier} className="border-t border-hairline">
                  <td className="py-1.5 pr-3 font-medium">{t.deposit}</td>
                  <td className="py-1.5 pr-3">{t.hold}</td>
                  <td className="py-1.5 pr-3">{t.tier}</td>
                  <td className="py-1.5 text-sec">{t.models}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </Disclosure>

      <Modal open={sendOpen} title="Send ETH" onClose={() => setSendOpen(false)} maxWidth="max-w-md">
        <form className="space-y-3 pt-3" onSubmit={(e) => { e.preventDefault(); reviewSend(); }}>
          <label className="block space-y-1">
            <span className="block text-[12.5px] font-medium">To</span>
            <input type="text" value={sendTo} onChange={(e) => setSendTo(e.target.value)} placeholder="0x…"
              aria-label="Recipient Ethereum address" className="cloak-input font-mono-cloak w-full" />
          </label>
          <label className="block space-y-1">
            <span className="block text-[12.5px] font-medium">Amount</span>
            <span className="flex items-center gap-2">
              <input type="text" inputMode="decimal" value={sendAmount} onChange={(e) => setSendAmount(e.target.value)}
                placeholder="0.0" aria-label="Amount in ETH" className="cloak-input font-mono-cloak w-[160px]" />
              <span className="text-[12px] text-sec">ETH</span>
              <button type="button" onClick={() => setSendAmount(ethExact(wallet?.funding.ethBalance ?? "") ?? "")}
                title="All of the balance, less the fee." className="cloak-btn-secondary">Max</button>
            </span>
          </label>
          <p className="min-h-4 text-[12px] leading-4 text-err">{sendWrong}</p>
          <p className="text-[11.5px] leading-4 text-sec">Beta: Ethereum Mainnet sends can&apos;t be undone. Check the address before confirming.</p>
          <div className="flex justify-end gap-2">
            <button type="button" onClick={() => setSendOpen(false)} className="cloak-btn-secondary">Cancel</button>
            <button type="submit" className="cloak-btn-primary">Review</button>
          </div>
        </form>
      </Modal>
    </SubtlePanel>
  );
}

interface Confirmation { title: string; message: string; confirmLabel: string; onConfirm: () => void }

function ConfirmModal({ request, onClose }: { request: Confirmation | null; onClose: () => void }) {
  const confirmedRef = useRef(false);
  useEffect(() => { confirmedRef.current = false; }, [request]);
  return (
    <Modal open={request !== null} title={request?.title ?? ""} onClose={onClose} maxWidth="max-w-sm">
      {request && (
        <div className="space-y-4">
          <p className="whitespace-pre-line text-[12.5px] text-sec [overflow-wrap:anywhere]">{request.message}</p>
          <div className="flex justify-end gap-2">
            <button type="button" data-autofocus onClick={onClose} className="cloak-btn-secondary">Cancel</button>
            <button type="button" onClick={() => {
              if (confirmedRef.current) return;
              confirmedRef.current = true;
              onClose();
              request.onConfirm();
            }} className="cloak-btn-primary">{request.confirmLabel}</button>
          </div>
        </div>
      )}
    </Modal>
  );
}

type Note = { tone: "error" | "ok" | "warn" | "muted"; text: string };
const NOTE_CLASS: Record<Note["tone"], string> = { error: "text-err", ok: "text-ok", warn: "text-warn", muted: "text-sec" };

function NoteLine({ note, lines }: { note: Note | null; lines: 2 | 3 }) {
  return (
    <p role="status" aria-live="polite"
      className={`text-[12px] leading-4 [overflow-wrap:anywhere] ${lines === 3 ? "min-h-12" : "min-h-8"} ${note ? NOTE_CLASS[note.tone] : ""}`}>
      {note?.text}
    </p>
  );
}

export function fundsErrorText(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

interface SentTopUp { amountMicroUsd: number; beforeUsdcMicro: number | null; beforeCreditUsd: number | null }

function topUpSettled(sent: SentTopUp, usdcMicro: number, creditUsd: number): boolean {
  const usdcDropped = sent.beforeUsdcMicro !== null && sent.beforeUsdcMicro - usdcMicro >= sent.amountMicroUsd;
  const creditRose = sent.beforeCreditUsd !== null && Math.round((creditUsd - sent.beforeCreditUsd) * 1_000_000) >= sent.amountMicroUsd;
  return usdcDropped || creditRose;
}

export function VeniceTopUpModal({
  open, credit, uncertainTopUp = null, onStateUpdated, onRefresh, onAnnounce, onClose,
}: {
  open: boolean; credit: VeniceCreditBalanceDto | null; uncertainTopUp?: VeniceTopUpGuard | null;
  onStateUpdated?: (next: AppStateSnapshot) => void; onRefresh: () => Promise<VeniceCreditBalanceDto | null>;
  onAnnounce: (msg: string) => void; onClose: () => void;
}) {
  const [amountUsd, setAmountUsd] = useState("5");
  const [note, setNote] = useState<Note | null>(null);
  const [confirming, setConfirming] = useState<Confirmation | null>(null);
  const [sent, setSent] = useState<SentTopUp | null>(null);
  const [busy, setBusy] = useState(false);
  const busyRef = useRef(false);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => { mountedRef.current = false; };
  }, []);

  useEffect(() => {
    if (!open) { setNote(null); setConfirming(null); setSent(null); }
  }, [open]);

  const least = credit?.topUpLeastMicroUsd ?? null;
  const funds = credit?.walletBaseUsdcMicro ?? null;
  const persistedGuard: SentTopUp | null = uncertainTopUp
    ? {
        amountMicroUsd: uncertainTopUp.amountMicroUsd,
        beforeUsdcMicro: uncertainTopUp.beforeUsdcMicroUsd,
        beforeCreditUsd: uncertainTopUp.beforeCreditMicroUsd !== null ? uncertainTopUp.beforeCreditMicroUsd / 1_000_000 : null,
      }
    : null;
  const activeUncertain = sent ?? persistedGuard;

  const topUp = async (micros: number) => {
    if (busyRef.current) return;
    busyRef.current = true;
    const before: SentTopUp = { amountMicroUsd: micros, beforeUsdcMicro: funds, beforeCreditUsd: credit?.walletCreditUsd ?? null };
    setBusy(true); setSent(null); setNote({ tone: "muted", text: "Topping up…" });
    try {
      const outcome = await cloakIpc.topUpVeniceCredit(micros);
      if (!mountedRef.current) return;
      if (outcome.outcome === "added") {
        const text = `Added ${dollarsToCents(outcome.credited)} credit.`;
        setNote({ tone: "ok", text });
        onAnnounce(text);
      } else if (outcome.uncertain) {
        setSent(before);
        setNote({ tone: "warn", text: outcome.message });
      } else {
        setNote({ tone: "error", text: outcome.message });
      }
      await onRefresh();
    } catch (err) {
      if (mountedRef.current) setNote({ tone: "error", text: fundsErrorText(err) });
    } finally {
      busyRef.current = false;
      if (mountedRef.current) setBusy(false);
    }
  };

  const clearUncertainGuard = async () => {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy(true);
    try {
      const next = await cloakIpc.updateSettings({ clearVeniceUncertainTopUp: true });
      if (!mountedRef.current) return;
      onStateUpdated?.(next);
      setSent(null);
      setNote({ tone: "ok", text: "Cleared uncertain top-up alert. You can try again if balances stayed unchanged." });
      onAnnounce("Cleared Venice uncertain top-up alert");
    } catch (err) {
      if (mountedRef.current) setNote({ tone: "error", text: fundsErrorText(err) });
    } finally {
      busyRef.current = false;
      if (mountedRef.current) setBusy(false);
    }
  };

  const prepareTopUp = () => {
    if (busyRef.current || activeUncertain) return;
    const micros = parseTopUpUsd(amountUsd);
    if (micros === null) return setNote({ tone: "error", text: "Enter a valid dollar amount (e.g. 5)." });
    if (least !== null && micros < least) return setNote({ tone: "error", text: `Minimum top-up is ${dollarsToCents(least / 1_000_000)} USDC on Base.` });
    if (funds !== null && micros > funds) return setNote({ tone: "error", text: `Not enough Base USDC in this wallet (${dollarsToCents(funds / 1_000_000)} available).` });
    const amount = dollarsToCents(micros / 1_000_000);
    setNote(null);
    setConfirming({
      title: "Top Up",
      message: `Move ${amount} from your Base USDC wallet to Venice credit?\n\nThis signs a Base USDC transfer to Venice with no network fee. Top-ups can't be undone or refunded.`,
      confirmLabel: `Top Up ${amount}`,
      onConfirm: () => void topUp(micros),
    });
  };

  const verifyBalances = async () => {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy(true);
    try {
      const next = await onRefresh();
      if (!mountedRef.current || !activeUncertain || next?.walletBaseUsdcMicro == null || next.walletCreditUsd === null) return;
      if (topUpSettled(activeUncertain, next.walletBaseUsdcMicro, next.walletCreditUsd)) {
        const cleared = await cloakIpc.updateSettings({ clearVeniceUncertainTopUp: true }).catch(() => null);
        if (!mountedRef.current) return;
        if (cleared) onStateUpdated?.(cleared);
        setSent(null);
        setNote({ tone: "ok", text: `Earlier ${dollarsToCents(activeUncertain.amountMicroUsd / 1_000_000)} top-up settled. Balances updated.` });
      } else {
        setNote({ tone: "warn", text: "Balances haven't changed yet. Your signed transfer may still settle on Base. Check again before clearing the alert." });
      }
    } finally {
      busyRef.current = false;
      if (mountedRef.current) setBusy(false);
    }
  };

  const creditText = credit?.walletCreditUsd != null ? dollarsToCents(credit.walletCreditUsd) : (credit?.walletCreditStop ?? "Not read");

  return (
    <>
      <Modal open={open} title="Venice Credit" subtitle="Pays from your Base USDC wallet. No Base ETH needed." onClose={onClose} maxWidth="max-w-md">
        <div className="space-y-4 pt-3">
          <MetricStrip cols="grid-cols-1 sm:grid-cols-2" items={[
            { label: "Credit", value: creditText },
            { label: "Base USDC", value: funds !== null ? dollarsToCents(funds / 1_000_000) : "Not read" },
          ]} />
          <div className="flex flex-wrap items-center gap-2">
            {["5", "10", "20"].map((preset) => (
              <button key={preset} type="button" onClick={() => { setAmountUsd(preset); setNote(null); }}
                className={`cloak-btn-secondary ${amountUsd === preset ? "!border-cta" : ""}`}>
                ${preset}
              </button>
            ))}
            <input type="text" inputMode="decimal" value={amountUsd} placeholder="5"
              onChange={(e) => { setAmountUsd(e.target.value); setNote(null); }}
              aria-label="Top-up amount in US dollars" className="cloak-input font-mono-cloak w-[120px]" />
          </div>
          <div className="space-y-1 text-[11.5px] text-sec">
            {least !== null && <p>Minimum top-up: {dollarsToCents(least / 1_000_000)} USDC on Base.</p>}
            <p>Beta: top-ups are Base USDC transfers that can't be undone. Move only what you expect to spend.</p>
          </div>
          {activeUncertain && (
            <AlertBanner tone="warn" role="alert">
              <p className="[overflow-wrap:anywhere]">
                A {dollarsToCents(activeUncertain.amountMicroUsd / 1_000_000)} Venice top-up is unconfirmed on Base. New top-ups are paused to prevent double-signing until you verify balances or clear this alert.
              </p>
              <div className="flex flex-wrap justify-end gap-2 pt-1">
                <button type="button" disabled={busy} onClick={() => void verifyBalances()} className="cloak-btn-secondary">Verify Balances</button>
                <button type="button" disabled={busy} onClick={() => void clearUncertainGuard()} className="cloak-btn-secondary">Clear Alert</button>
              </div>
            </AlertBanner>
          )}
          <NoteLine note={note} lines={3} />
          <div className="flex justify-end gap-2">
            <button type="button" onClick={onClose} className="cloak-btn-secondary">Close</button>
            <button type="button" disabled={busy || Boolean(activeUncertain)} onClick={prepareTopUp} className="cloak-btn-primary">
              {busy ? "Working…" : "Top Up"}
            </button>
          </div>
        </div>
      </Modal>
      <ConfirmModal request={confirming} onClose={() => setConfirming(null)} />
    </>
  );
}

const isArcAddress = (text: string) => {
  const body = /^0x([0-9a-fA-F]{40})$/.exec(text.trim())?.[1];
  return body !== undefined && /[^0]/.test(body);
};
const shortHash = (h: string) => (h.length > 14 ? `${h.slice(0, 10)}…${h.slice(-4)}` : h);
const gatewayTone = (status: string): "green" | "amber" | "red" => {
  const w = status.toLowerCase();
  return w === "complete" || w === "completed" ? "green" : w === "failed" || w === "expired" ? "red" : "amber";
};
const BAD_AMOUNT = "Enter an amount above $0.00.";
const BAD_ADDRESS = "That address does not read. Check it, then try again.";

export function ArcTransfersModal({
  open, veniceAddress, onBalancesChanged, onAnnounce, onClose,
}: {
  open: boolean; veniceAddress: string | null; onBalancesChanged: () => Promise<unknown>;
  onAnnounce: (msg: string) => void; onClose: () => void;
}) {
  const [tab, setTab] = useState<"send" | "bridge">("send");
  const [route, setRoute] = useState<"gateway" | "cctp">("gateway");
  const [sendRecipient, setSendRecipient] = useState("");
  const [sendAmount, setSendAmount] = useState("1");
  const [depositAmount, setDepositAmount] = useState("5");
  const [bridgeRecipient, setBridgeRecipient] = useState("");
  const [bridgeAmount, setBridgeAmount] = useState("5");
  const [resumeHash, setResumeHash] = useState("");
  const [gasWallet, setGasWallet] = useState<"venice" | "surplus" | "arc">(veniceAddress ? "venice" : "arc");
  const [kept, setKept] = useState<ArcBridges>({ cctpBurns: [], gatewayTransfers: [] });
  const [note, setNote] = useState<Note | null>(null);
  const [confirming, setConfirming] = useState<Confirmation | null>(null);
  const [busy, setBusy] = useState(false);
  const busyRef = useRef(false);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => { mountedRef.current = false; };
  }, []);

  useEffect(() => {
    if (open && veniceAddress && bridgeRecipient === "") setBridgeRecipient(veniceAddress);
  }, [open, veniceAddress, bridgeRecipient]);

  const loadKept = async () => {
    try {
      const next = await cloakIpc.listArcBridges();
      if (mountedRef.current) setKept(next);
    } catch (err) {
      if (mountedRef.current) setNote({ tone: "error", text: fundsErrorText(err) });
    }
  };

  useEffect(() => {
    if (open) void loadKept();
    else { setNote(null); setConfirming(null); }
  }, [open]);

  const run = async (working: string, action: () => Promise<string>) => {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy(true); setNote({ tone: "muted", text: working });
    try {
      const text = await action();
      if (!mountedRef.current) return;
      setNote({ tone: "ok", text });
      onAnnounce(text);
      await onBalancesChanged();
    } catch (err) {
      if (mountedRef.current) setNote({ tone: "error", text: fundsErrorText(err) });
    } finally {
      try { await loadKept(); } finally {
        busyRef.current = false;
        if (mountedRef.current) setBusy(false);
      }
    }
  };

  const prepareSend = () => {
    if (busyRef.current) return;
    const micros = parseArcUsd(sendAmount);
    if (!micros) return setNote({ tone: "error", text: BAD_AMOUNT });
    const to = sendRecipient.trim();
    if (!isArcAddress(to)) return setNote({ tone: "error", text: BAD_ADDRESS });
    const amount = exactUsd(micros);
    setNote(null);
    setConfirming({
      title: "Send",
      message: `Send ${amount} USDC on Arc to ${to}?\n\nAnyone can see this on Arc's public ledger, and it can't be undone once sent.`,
      confirmLabel: "Confirm & Sign",
      onConfirm: () => void run("Sending…", async () => {
        const r = await cloakIpc.sendArcUsdc(to, micros);
        return `Sent ${amount} USDC on Arc. Transaction ${shortHash(r.txHash)}.`;
      }),
    });
  };

  const prepareDeposit = () => {
    if (busyRef.current) return;
    const micros = parseArcUsd(depositAmount);
    if (!micros) return setNote({ tone: "error", text: BAD_AMOUNT });
    const amount = exactUsd(micros);
    setNote(null);
    setConfirming({
      title: "Deposit",
      message: `Deposit ${amount} USDC into Circle Gateway?\n\nThis approves and deposits it into your Circle Gateway balance on Arc, which only this wallet can spend. The network fee is paid in Arc USDC.`,
      confirmLabel: "Confirm & Sign",
      onConfirm: () => void run("Depositing…", async () => {
        const r = await cloakIpc.circleGatewayDeposit(micros);
        return `Deposited ${amount} USDC into Circle Gateway. Transaction ${shortHash(r.depositTxHash)}.`;
      }),
    });
  };

  const bridge = async (recipient: string, micros: number, maxFeeMicros: number) => {
    const amount = exactUsd(micros);
    await run("Signing…", async () => {
      const { transferId, mintTxHash, totalFeeUSDC } = await cloakIpc.circleGatewayTransfer(recipient, micros, maxFeeMicros);
      const ref = mintTxHash ? `Base transaction ${shortHash(mintTxHash)}` : transferId ? `transfer ${shortHash(transferId)}` : "signed";
      return `Circle Gateway is sending ${amount} USDC from Arc to Base (${ref}${totalFeeUSDC ? `, fee ${totalFeeUSDC} USDC` : ""}).`;
    });
  };

  const prepareBurn = (recipient: string, micros: number) => {
    if (busyRef.current) return;
    const amount = exactUsd(micros);
    setNote(null);
    setConfirming({
      title: "Burn",
      message: `Burn ${amount} USDC on Arc for ${recipient} on Base?\n\nCircle takes a small dynamic fast-transfer fee from the burn. When Circle is ready, choose a Base ETH wallet and press Mint to receive it on Base.\n\nCloak keeps the burn after it closes, so you can mint later.`,
      confirmLabel: "Confirm & Sign",
      onConfirm: () => void run("Signing…", async () => {
        const r = await cloakIpc.circleCctpBurn(recipient, micros);
        return r.confirmed === false
          ? `Broadcast ${amount} USDC burn on Arc (${shortHash(r.burnTxHash)}; confirmation timed out and was saved to journal). Check Status once Circle attests it.`
          : `Burned ${amount} USDC on Arc. Transaction ${shortHash(r.burnTxHash)}. Press Mint once Circle has finished it.`;
      }),
    });
  };

  const prepareBridge = async () => {
    if (busyRef.current) return;
    const micros = parseArcUsd(bridgeAmount);
    if (!micros) return setNote({ tone: "error", text: BAD_AMOUNT });
    const recipient = bridgeRecipient.trim();
    if (!isArcAddress(recipient)) return setNote({ tone: "error", text: BAD_ADDRESS });
    if (route === "cctp") return prepareBurn(recipient, micros);
    busyRef.current = true;
    setBusy(true); setNote({ tone: "muted", text: "Getting Circle's fee…" });
    try {
      const quote = await cloakIpc.circleGatewayEstimate(recipient, micros);
      if (!mountedRef.current) return;
      const forwarding = quote.forwardingFeeUSDC ? ` + forwarding ${quote.forwardingFeeUSDC}` : "";
      setNote(null);
      setConfirming({
        title: "Bridge",
        message: `Bridge ${exactUsd(micros)} USDC from Arc to Base?\n\nThis signs a transfer from your Circle Gateway balance on Arc to ${recipient} on Base.\n\nCircle's fee now: ${quote.totalFeeUSDC} USDC (base ${quote.baseFeeUSDC}${forwarding} USDC). The most it can take is ${exactUsd(quote.maxFeeMicros)}.`,
        confirmLabel: "Confirm & Sign",
        onConfirm: () => void bridge(recipient, micros, quote.maxFeeMicros),
      });
    } catch (err) {
      if (mountedRef.current) setNote({ tone: "error", text: fundsErrorText(err) });
    } finally {
      busyRef.current = false;
      if (mountedRef.current) setBusy(false);
    }
  };

  const checkStatus = (id: string) => void run("Checking…", async () => {
    const live = await cloakIpc.circleGatewayStatus(id);
    return `Circle Gateway transfer ${shortHash(id)}: ${live.status}${live.mintTxHash ? `. Base transaction ${shortHash(live.mintTxHash)}` : ""}.`;
  });

  const checkBurn = (hash: string) => void run("Checking…", async () => {
    const check = await cloakIpc.checkCctpBurn(hash);
    if (check.alreadyMinted) return `Burn ${shortHash(hash.trim())} was already minted on Base — cleared from pending queue.`;
    return check.ready ? "Circle is ready. Choose a Base ETH gas wallet and press Mint to receive it on Base." : `Circle hasn't finished burn ${shortHash(hash.trim())} yet. Check again in a few seconds.`;
  });

  const mintBurn = (hash: string, amountMicroUnits: number) => void run("Signing…", async () => {
    const r = await cloakIpc.circleCctpMint(hash, gasWallet);
    if (r.alreadyMinted) return `Burn ${shortHash(hash.trim())} was already minted on Base — cleared from pending queue.`;
    return `Minted ${amountMicroUnits > 0 ? `${exactUsd(amountMicroUnits)} ` : ""}USDC on Base. Transaction ${shortHash(r.mintTxHash)}.`;
  });

  const clearBurn = (hash: string) => void run("Clearing…", async () => {
    await cloakIpc.clearCctpBurn(hash);
    return `Cleared. To finish it later, use Resume with ${hash}.`;
  });

  const amountField = (id: string, label: string, value: string, onChange: (next: string) => void) => (
    <div className="flex items-center gap-2">
      <label htmlFor={id} className="text-[12.5px] font-medium w-[72px] shrink-0">{label}</label>
      <span className="text-muted">$</span>
      <input id={id} type="text" inputMode="decimal" value={value}
        onChange={(e) => { onChange(e.target.value); setNote(null); }} className="cloak-input font-mono-cloak w-[110px]" />
    </div>
  );

  return (
    <>
      <Modal open={open} title="Arc USDC" subtitle="Arc is a public ledger. Anyone can see these transfers." onClose={onClose} maxWidth="max-w-lg">
        <div className="space-y-4 pt-3">
          <SegmentedControl<"send" | "bridge">
            ariaLabel="Arc action" value={tab} onChange={(next) => { setTab(next); setNote(null); }}
            options={[{ value: "send", label: "Send" }, { value: "bridge", label: "Bridge" }]}
          />
          <div className="grid grid-cols-1">
            <div className={`space-y-3 [grid-area:1/1] ${tab === "send" ? "" : "invisible"}`} inert={tab !== "send"}>
              <div className="flex items-center gap-2">
                <label htmlFor="arc-recipient" className="text-[12.5px] font-medium w-[72px] shrink-0">Recipient</label>
                <input id="arc-recipient" type="text" value={sendRecipient} onChange={(e) => { setSendRecipient(e.target.value); setNote(null); }}
                  placeholder="0x… Arc address" className="cloak-input font-mono-cloak min-w-0 flex-1" />
              </div>
              <div className="flex items-center justify-between gap-2">
                {amountField("arc-amount", "Amount", sendAmount, setSendAmount)}
                <button type="button" disabled={busy} onClick={prepareSend} className="cloak-btn-primary">Send</button>
              </div>
            </div>
            <div className={`space-y-3 [grid-area:1/1] ${tab === "bridge" ? "" : "invisible"}`} inert={tab !== "bridge"}>
              <SegmentedControl<"gateway" | "cctp">
                ariaLabel="Bridge route" value={route} onChange={(next) => { setRoute(next); setNote(null); }}
                options={[{ value: "gateway", label: "Gateway" }, { value: "cctp", label: "CCTP V2" }]}
              />
              <div className="grid grid-cols-1">
                <div className={`flex items-center justify-between gap-2 [grid-area:1/1] ${route === "gateway" ? "" : "invisible"}`} inert={route !== "gateway"}>
                  {amountField("gw-deposit", "Deposit", depositAmount, setDepositAmount)}
                  <button type="button" disabled={busy} onClick={prepareDeposit} className="cloak-btn-secondary">Deposit</button>
                </div>
                <div className={`flex items-center gap-2 [grid-area:1/1] ${route === "cctp" ? "" : "invisible"}`} inert={route !== "cctp"}>
                  <label htmlFor="cctp-resume" className="text-[12.5px] font-medium w-[72px] shrink-0">Resume</label>
                  <input id="cctp-resume" type="text" value={resumeHash} onChange={(e) => { setResumeHash(e.target.value); setNote(null); }}
                    placeholder="0x… burn transaction" className="cloak-input font-mono-cloak min-w-0 flex-1" />
                  <button type="button" disabled={busy} onClick={() => checkBurn(resumeHash)} className="cloak-btn-secondary shrink-0">Check</button>
                </div>
              </div>
              <div className="flex items-center gap-2">
                <label htmlFor="gw-recipient" className="text-[12.5px] font-medium w-[72px] shrink-0">Recipient</label>
                <input id="gw-recipient" type="text" value={bridgeRecipient} onChange={(e) => { setBridgeRecipient(e.target.value); setNote(null); }}
                  placeholder="0x… Base address" className="cloak-input font-mono-cloak min-w-0 flex-1" />
                {veniceAddress && bridgeRecipient.trim().toLowerCase() !== veniceAddress.toLowerCase() && (
                  <button type="button" onClick={() => setBridgeRecipient(veniceAddress)} className="cloak-btn-secondary">Use Venice Wallet</button>
                )}
              </div>
              <div className="flex items-center justify-between gap-2">
                {amountField("gw-amount", route === "gateway" ? "Bridge" : "Burn", bridgeAmount, setBridgeAmount)}
                <button type="button" disabled={busy} onClick={() => void prepareBridge()} className="cloak-btn-primary">
                  {route === "gateway" ? "Bridge" : "Burn"}
                </button>
              </div>
              {kept.cctpBurns.length > 0 && (
                <div className="space-y-2.5 pt-1 text-[12px]">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <label htmlFor="cctp-mint-gas-wallet" className="text-[11.5px] font-medium text-sec">Base ETH gas wallet for Mint</label>
                    <select id="cctp-mint-gas-wallet" value={gasWallet} disabled={busy}
                      onChange={(e) => setGasWallet(e.target.value as "venice" | "surplus" | "arc")} className="cloak-input py-1 text-[11.5px]">
                      <option value="venice">Venice Base Wallet</option>
                      <option value="surplus">Surplus Base Wallet</option>
                      <option value="arc">Arc Wallet</option>
                    </select>
                  </div>
                  {kept.cctpBurns.map((burn) => (
                    <div key={burn.burnTxHash} className="space-y-1">
                      <p className="flex items-center gap-2 font-medium tabular-nums">
                        {burn.amountMicroUnits > 0 ? `Burn ${exactUsd(burn.amountMicroUnits)} USDC to Base` : "Burn to Base"}
                        {burn.ready ? <StatusPill tone="green">Ready</StatusPill> : <StatusPill tone="amber">Waiting</StatusPill>}
                      </p>
                      <div className="flex items-center justify-between gap-2">
                        <p className="font-mono-cloak min-w-0 truncate text-[11px] text-muted">{burn.burnTxHash}</p>
                        <div className="flex shrink-0 gap-2">
                          <button type="button" disabled={busy} onClick={() => checkBurn(burn.burnTxHash)} className="cloak-btn-secondary">Check Status</button>
                          <button type="button" disabled={busy} onClick={() => mintBurn(burn.burnTxHash, burn.amountMicroUnits)} className="cloak-btn-primary">Mint</button>
                          <button type="button" disabled={busy} onClick={() => clearBurn(burn.burnTxHash)} className="cloak-btn-secondary">Clear</button>
                        </div>
                      </div>
                    </div>
                  ))}
                </div>
              )}
              {kept.gatewayTransfers.slice(0, 3).map((rec) => (
                <div key={rec.transferId} className="flex items-center justify-between gap-2 text-[12px]">
                  <div className="min-w-0">
                    <p className="flex items-center gap-2 font-medium tabular-nums">
                      Gateway {exactUsd(rec.amountMicroUnits)} USDC to Base
                      <StatusPill tone={gatewayTone(rec.status)}>{rec.status.charAt(0).toUpperCase() + rec.status.slice(1)}</StatusPill>
                    </p>
                    <p className="font-mono-cloak truncate text-[11px] text-muted">{rec.mintTxHash ?? rec.transferId}</p>
                  </div>
                  <button type="button" disabled={busy} onClick={() => checkStatus(rec.transferId)} className="cloak-btn-secondary shrink-0">Check Status</button>
                </div>
              ))}
            </div>
          </div>
          <NoteLine note={note} lines={3} />
          <div className="flex justify-end">
            <button type="button" onClick={onClose} className="cloak-btn-secondary">Close</button>
          </div>
        </div>
      </Modal>
      <ConfirmModal request={confirming} onClose={() => setConfirming(null)} />
    </>
  );
}
