import { useEffect, useMemo, useState, type ReactNode } from "react";
import { AlertTriangle, Check, Copy, Eye, EyeOff, QrCode, RefreshCw } from "lucide-react";
import {
  VAULT_WALLET_KIND_META,
  dollarsToCents,
  ethExact,
  ethText,
  ethTextGwei,
  exactUsd,
  parseArcUsd,
  parseDepositDollars,
  parseTopUpUsd,
  weiFromEth,
  zkapiBand,
  zkapiConfirmBlock,
  zkapiQuoteDollars,
  type AppStateSnapshot,
  type ArcBridges,
  type Stop,
  type VaultWalletDto,
  type VeniceCreditBalanceDto,
  type VeniceTopUpGuard,
  type ZkApiQuote,
  type ZkApiRoute,
  type ZkApiWalletStatusDto,
  type ZkApiWithdrawalFee,
} from "../types/cloak";
import { cloakIpc } from "../lib/ipc";
import { generateQrMatrix } from "../lib/qr";
import { Disclosure, HoldToConfirmButton, Modal, SegmentedControl, StatusPill, Switch } from "./Controls";

// ---------------------------------------------------------------------------
// Row 70: Wallet QR Code Modal (sharp SVG with 4-module white quiet zone)
// ---------------------------------------------------------------------------

export function WalletQrModal({
  open,
  title,
  address,
  assetHint,
  onAnnounce,
  onClose,
}: {
  open: boolean;
  title: string;
  address: string;
  assetHint: string;
  onAnnounce: (msg: string) => void;
  onClose: () => void;
}) {
  const [copied, setCopied] = useState(false);
  // A wallet address is 42 bytes, well inside the 106 bytes a QR here can hold.
  const qr = useMemo(() => (open && address ? generateQrMatrix(address) : null), [open, address]);

  const copy = async () => {
    try {
      await navigator.clipboard.writeText(address);
      setCopied(true);
      onAnnounce("Copied wallet address");
      window.setTimeout(() => setCopied(false), 1500);
    } catch {
      onAnnounce("Select address to copy");
    }
  };

  const quiet = 4;
  const viewSize = qr ? qr.size + quiet * 2 : 0;

  return (
    <Modal open={open} title={title} subtitle={assetHint} onClose={onClose} maxWidth="max-w-sm">
      <div className="space-y-4 pt-3 text-center">
        {qr && (
          <div className="mx-auto inline-block rounded-[10px] bg-white p-3 shadow-sm" style={{ border: "1px solid var(--border-hairline)" }}>
            <svg
              role="img"
              aria-label={`QR code for ${address}`}
              width={200}
              height={200}
              viewBox={`0 0 ${viewSize} ${viewSize}`}
              shapeRendering="crispEdges"
            >
              <rect width={viewSize} height={viewSize} fill="#ffffff" />
              {qr.modules.map((dark, idx) => {
                if (!dark) return null;
                const r = Math.floor(idx / qr.size);
                const c = idx % qr.size;
                return <rect key={idx} x={c + quiet} y={r + quiet} width={1} height={1} fill="#000000" />;
              })}
            </svg>
          </div>
        )}

        <div
          className="rounded-[8px] px-3 py-2 text-left"
          style={{ background: "var(--bg-card-subtle)", border: "1px solid var(--border-hairline)" }}
        >
          <p className="font-mono-cloak select-all break-all text-[11.5px]">{address}</p>
        </div>

        <p className="text-[11.5px]" style={{ color: "var(--status-amber)" }}>
          Send only {assetHint} to this address. Other assets can't be recovered.
        </p>

        <div className="flex justify-end gap-2">
          <button type="button" onClick={() => void copy()} className="cloak-btn-secondary inline-flex items-center gap-1.5">
            {copied ? <Check aria-hidden="true" className="h-3.5 w-3.5" style={{ color: "var(--status-green)" }} /> : <Copy aria-hidden="true" className="h-3.5 w-3.5" />}
            {copied ? "Copied" : "Copy"}
          </button>
          <button type="button" onClick={onClose} className="cloak-btn-primary">
            Done
          </button>
        </div>
      </div>
    </Modal>
  );
}

// ---------------------------------------------------------------------------
// Row 71: Private Key Reveal & Export Modal (60s auto-clear clipboard)
// ---------------------------------------------------------------------------

export function PrivateKeyRevealModal({
  wallet,
  onAnnounce,
  onClose,
}: {
  wallet: VaultWalletDto | null;
  onAnnounce: (msg: string) => void;
  onClose: () => void;
}) {
  const [revealedKey, setRevealedKey] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);

  useEffect(() => {
    setRevealedKey(null);
    setError(null);
    setCopied(false);
  }, [wallet?.id]);

  const handleClose = () => {
    setRevealedKey(null);
    setError(null);
    setCopied(false);
    onClose();
  };

  // Windows Hello confirms the person before the key is read; a cancel shows
  // nothing (`ExportPrivateKeyButton`).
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

  // Cloak clears the copy after 60 seconds if the clipboard still holds it.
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
    <Modal
      open={wallet !== null}
      title="Private Key"
      subtitle={wallet ? `${wallet.label} (${VAULT_WALLET_KIND_META[wallet.kind].label})` : undefined}
      onClose={handleClose}
      maxWidth="max-w-md"
    >
      <div className="space-y-4 pt-3">
        <div
          className="flex items-start gap-2 rounded-[8px] p-3 text-[12px]"
          style={{ background: "var(--status-amber-bg)", border: "1px solid var(--status-amber-border)" }}
        >
          <AlertTriangle aria-hidden="true" className="mt-0.5 h-4 w-4 shrink-0" style={{ color: "var(--status-amber)" }} />
          <p>
            Anyone with this key controls every asset in this wallet. Keep it off screenshots, cloud notes, and chat logs.
          </p>
        </div>

        {revealedKey === null ? (
          <div className="flex justify-end gap-2">
            <button type="button" onClick={handleClose} className="cloak-btn-secondary">
              Cancel
            </button>
            <HoldToConfirmButton
              disabled={busy}
              onConfirm={handleReveal}
              holdingLabel={
                <>
                  <Eye aria-hidden="true" className="h-3.5 w-3.5" />
                  Keep holding…
                </>
              }
              className="cloak-btn-danger inline-flex items-center gap-1.5"
            >
              <Eye aria-hidden="true" className="h-3.5 w-3.5" />
              {busy ? "Confirming…" : "Hold to Reveal Key"}
            </HoldToConfirmButton>
          </div>
        ) : (
          <div className="space-y-3">
            <div
              className="rounded-[8px] p-3"
              style={{ background: "var(--bg-card-subtle)", border: "1px solid var(--border-strong)" }}
            >
              <p className="font-mono-cloak select-all break-all text-[12px]">{revealedKey}</p>
            </div>
            <p className="text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
              A copied key is cleared from the clipboard after 60 seconds.
            </p>
            <div className="flex justify-end gap-2">
              <button type="button" onClick={() => void handleCopy()} className="cloak-btn-secondary inline-flex items-center gap-1.5">
                {copied ? (
                  <Check aria-hidden="true" className="h-3.5 w-3.5" style={{ color: "var(--status-green)" }} />
                ) : (
                  <Copy aria-hidden="true" className="h-3.5 w-3.5" />
                )}
                {copied ? "Copied" : "Copy Key"}
              </button>
              <button type="button" onClick={handleClose} className="cloak-btn-primary inline-flex items-center gap-1.5">
                <EyeOff aria-hidden="true" className="h-3.5 w-3.5" />
                Hide
              </button>
            </div>
          </div>
        )}

        <p role="alert" className="min-h-[36px] text-[12px]" style={{ color: "var(--status-red)" }}>
          {error}
        </p>
      </div>
    </Modal>
  );
}

// ---------------------------------------------------------------------------
// Rows 72, 74, 78 & 79: zkAPI wallet, deposit, expiry, withdrawal and Send ETH
// ---------------------------------------------------------------------------

/** A zkAPI quote under review, with what it was asked from (`Payer.Review`). */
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

/** Phases in which a withdrawal is signed again only from a new quote. */
const REQUOTE_PHASES = ["quoted", "waiting_settlement", "waiting_funds", "reverted"];

const ZKAPI_TIERS = [
  { deposit: "$5+", hold: "$4.50", tier: "Tier 25", models: "Claude Fable 5.2, GPT-5.6 Terra Pro, GPT-5.6 Sol Pro" },
  { deposit: "$3+", hold: "$3.00", tier: "Tier 5", models: "Claude Opus 5.5, GPT-5.6 Sol, Qwen 3.8 Max Prime" },
  { deposit: "$2+", hold: "$2.00", tier: "Tier 3", models: "Claude Sonnet 5.5 (default), GPT-5.6 Terra, Grok 4.7" },
  { deposit: "$1+", hold: "$1.00", tier: "Tier 1", models: "Claude Haiku 5.5, GPT-5.6 Luna, Gemini 3.8 Flash, DeepSeek V4.1 Flash" },
];

const ETH_ADDRESS = /^0x[0-9a-fA-F]{40}$/;

function digits(text: string | null | undefined): bigint | null {
  return text && /^\d+$/.test(text) ? BigInt(text) : null;
}

function countdown(ms: number): string {
  const seconds = Math.max(0, Math.ceil(ms / 1000));
  return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
}

function sentNote(route: ZkApiRoute, transaction: string | null): string {
  const what = route === "funding" ? "Deposit" : route === "withdrawal" ? "Withdrawal" : "ETH";
  return transaction ? `${what} sent. Transaction ${shortHash(transaction)}` : `${what} sent.`;
}

export function ZkApiFundsSection({
  vmRunning,
  stop,
  starting,
  onStartAgain,
  autoWithdraw,
  onStateUpdated,
  onBalancesChanged,
  onShowQr,
  onAnnounce,
}: {
  vmRunning: boolean;
  /** Why Tor or the Sealed VM stopped, named first; its fix sits beside it (the Mac's `StartRow`). */
  stop: Stop | null;
  starting: boolean;
  onStartAgain: () => void;
  /** The automatic withdrawal 3 days before expiry is on (`autoWithdrawBeforeExpiry`, row 130). */
  autoWithdraw: boolean;
  onStateUpdated: (next: AppStateSnapshot) => void;
  onBalancesChanged: () => Promise<unknown>;
  onShowQr: (title: string, address: string, assetHint: string) => void;
  onAnnounce: (msg: string) => void;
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

  /** Drops a review or preview the read shows is already past (`Payer.pruneStaleReview`). */
  const prune = (next: ZkApiWalletStatusDto) => {
    const kind = next.state.kind;
    if (kind !== "ready" && kind !== "settling") setPreview(null);
    setReview((current) => {
      if (!current) return current;
      if (current.route === "funding") {
        return kind === "depositing" || kind === "ready" || kind === "settling" ? null : current;
      }
      if (current.route === "withdrawal") {
        const moved = next.state.kind === "withdrawing" && !["quoted", "reverted"].includes(next.state.phase);
        return moved || kind === "none" || kind === "taken" ? null : current;
      }
      return next.wallet.returning.phase === "return_pending" ? null : current;
    });
  };

  const refresh = async (retry = false) => {
    setReading(true);
    try {
      const next = await cloakIpc.getZkapiWalletStatus(retry);
      setStatus(next);
      setReadStop(null);
      prune(next);
    } catch (err) {
      setReadStop(fundsErrorText(err));
    } finally {
      setReading(false);
    }
  };

  useEffect(() => {
    if (vmRunning) {
      void refresh();
    } else {
      setStatus(null);
      setReview(null);
      setPreview(null);
      setReadStop(null);
    }
  }, [vmRunning]);

  // Reads again every 10 seconds while money is moving or a quote is under
  // review, 15 after a read that stopped (`Payer.loop`).
  const moving =
    status !== null &&
    (["depositing", "withdrawing", "settling"].includes(status.state.kind) ||
      status.wallet.returning.phase === "return_pending");
  const reviewLive = review !== null && review.quote.expiresAt > now && readStop === null;
  useEffect(() => {
    if (!vmRunning || (!moving && !reviewLive)) return;
    const id = window.setTimeout(() => void refresh(), readStop ? 15_000 : 10_000);
    return () => window.clearTimeout(id);
  }, [vmRunning, status, readStop, moving, reviewLive]);

  // The clock: every second while a timed quote counts down, else every minute for the expiry band.
  const ticking = review !== null && review.route !== "return";
  useEffect(() => {
    const id = window.setInterval(() => setNow(Date.now()), ticking ? 1000 : 60_000);
    return () => window.clearInterval(id);
  }, [ticking]);

  const noteFor = (route: ZkApiRoute) => (route === "return" ? setWalletNote : setDepositNote);

  const ask = async (route: ZkApiRoute, make: () => Promise<ZkApiReview>) => {
    const setNote = noteFor(route);
    setAsking("quote");
    setNote(null);
    setPreview(null);
    try {
      setReview(await make());
      setNow(Date.now());
    } catch (err) {
      setNote({ tone: "error", text: fundsErrorText(err) });
    } finally {
      setAsking(null);
    }
  };

  const quoteDeposit = (microUsd: number) =>
    ask("funding", async () => ({ route: "funding", quote: await cloakIpc.quoteZkapiDeposit(microUsd), microUsd }));
  const quoteWithdrawal = () =>
    ask("withdrawal", async () => ({ route: "withdrawal", quote: await cloakIpc.quoteZkapiWithdrawal() }));
  const quoteTransfer = (to: string, wei: string) =>
    ask("return", async () => ({ route: "return", quote: await cloakIpc.quoteZkapiSendEth(to, wei), to, wei }));

  const previewWithdrawal = async () => {
    setAsking("preview");
    setDepositNote(null);
    setPreview(null);
    try {
      setPreview(await cloakIpc.estimateZkapiWithdrawalFee());
    } catch (err) {
      setDepositNote({ tone: "error", text: fundsErrorText(err) });
    } finally {
      setAsking(null);
    }
  };

  /** The review's button: approves the quote shown, or once it has expired, asks for a new one (`Payer.confirm`). */
  const confirm = async (shown: ZkApiReview) => {
    if (shown.quote.expiresAt <= Date.now()) {
      if (shown.route === "funding") await quoteDeposit(shown.microUsd);
      else if (shown.route === "withdrawal") await quoteWithdrawal();
      else await quoteTransfer(shown.to, shown.wei);
      return;
    }
    const setNote = noteFor(shown.route);
    setAsking("approve");
    setNote(null);
    try {
      const outcome = await cloakIpc.approveZkapiQuote(shown.route, shown.quote.id);
      if (outcome.outcome === "sent") {
        setReview((current) => (current?.quote.id === shown.quote.id ? null : current));
        const text = sentNote(shown.route, outcome.transaction);
        setNote({ tone: "ok", text });
        onAnnounce(text);
        await refresh();
        void onBalancesChanged().catch(() => undefined);
      } else {
        if (outcome.stale) {
          setReview((current) =>
            current?.quote.id === shown.quote.id ? { ...current, quote: { ...current.quote, expiresAt: 0 } } : current
          );
        }
        setNote({ tone: "error", text: outcome.message });
      }
    } catch (err) {
      setNote({ tone: "error", text: fundsErrorText(err) });
    } finally {
      setAsking(null);
    }
  };

  const cancelReview = () => {
    setReview(null);
    setPreview(null);
  };

  const setAutoWithdraw = async (on: boolean) => {
    setDepositNote(null);
    try {
      onStateUpdated(await cloakIpc.setAutoWithdrawBeforeExpiry(on));
    } catch (err) {
      setDepositNote({ tone: "error", text: fundsErrorText(err) });
    }
  };

  const pressDeposit = () => {
    const { micros } = parseDepositDollars(depositText);
    if (micros === null) {
      setDepositWrong(true);
      return;
    }
    setDepositWrong(false);
    void quoteDeposit(micros);
  };

  const reviewSend = () => {
    const to = sendTo.trim();
    if (!ETH_ADDRESS.test(to)) {
      setSendWrong("Enter an Ethereum address: 0x and 40 characters.");
      return;
    }
    const wei = weiFromEth(sendAmount);
    if (wei === null) {
      setSendWrong("Enter an amount in ETH, such as 0.005.");
      return;
    }
    const balance = status?.wallet.funding.ethBalance ?? "";
    const held = digits(balance);
    if (held !== null && BigInt(wei) > held) {
      setSendWrong("That's more than the balance.");
      return;
    }
    setSendWrong(null);
    setSendOpen(false);
    void quoteTransfer(to, wei === balance ? "" : wei);
  };

  const wallet = status?.wallet ?? null;
  const chain = wallet?.view.chain ?? null;
  const chainBalance = digits(chain?.balanceWei);
  const chainNote = chain?.note?.status ?? null;
  // Blocks only from the chain at the latest block read: certain to fail now.
  const depositBlock = chain ? (chain.paused ? "Paused by operator" : chainNote === "active" ? "One deposit at a time" : null) : null;
  const withdrawBlock = chain ? (chain.paused ? "Paused by operator" : chainNote !== "active" ? "Nothing to withdraw" : null) : null;
  const sendBlock = chain
    ? chainNote === "active"
      ? "Withdraw active deposit first"
      : chainBalance === 0n
        ? "Nothing to send"
        : null
    : null;
  const expiryTs = wallet?.view.wallet.note?.expiryTs ?? null;
  const band = expiryTs !== null ? zkapiBand(expiryTs, now) : null;

  const pill = (() => {
    if (!status) return null;
    switch (status.state.kind) {
      case "ready":
        return band === "due" ? <StatusPill tone="red">Expired</StatusPill> : <StatusPill tone="green">Ready</StatusPill>;
      case "settling":
        return <StatusPill tone="amber">Settling</StatusPill>;
      case "depositing":
        return <StatusPill tone="amber">Depositing</StatusPill>;
      case "withdrawing":
        return <StatusPill tone="amber">Withdrawing</StatusPill>;
      case "taken":
        return <StatusPill tone="neutral">Closed</StatusPill>;
      case "failed":
        return <StatusPill tone="red">Stopped</StatusPill>;
      case "none":
        return <StatusPill tone="neutral">None</StatusPill>;
    }
  })();

  const row = (label: string, value: ReactNode) => (
    <div className="flex items-baseline justify-between gap-3 text-[12px]">
      <span style={{ color: "var(--text-secondary)" }}>{label}</span>
      <span className="min-w-0 truncate text-right tabular-nums">{value}</span>
    </div>
  );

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
    const title =
      shown.route === "funding" ? "Confirm Deposit" : shown.route === "withdrawal" ? "Confirm Withdrawal" : "Confirm Send";
    const balance = digits(chain?.balanceWei);
    const total = digits(quote.requiredTotalWei);
    const fee = digits(quote.requiredFeeWei);
    const lowGas =
      shown.route === "funding" && balance !== null && total !== null && fee !== null && balance >= total && balance - total < fee;
    const busy = asking === "quote" ? "Getting a new quote over Tor…" : asking === "approve" ? "Sending on Ethereum over Tor…" : null;
    return (
      <div
        className="space-y-1.5 rounded-[7px] p-2.5"
        style={{ background: "var(--bg-card)", border: "1px solid var(--border-strong)" }}
      >
        {shown.route === "funding" && (
          <>
            {row("Amount", dollarsToCents((quote.inputMicroUsd ?? shown.microUsd) / 1_000_000))}
            {row("Deposit", ethText(quote.principalWei) ?? "Not read")}
          </>
        )}
        {shown.route === "withdrawal" && row("Amount", ethTextGwei(quote.amount))}
        {shown.route === "return" && row("Amount", ethText(quote.principalWei) ?? "Not read")}
        {quote.destination && row("To", <span className="font-mono-cloak" title={quote.destination}>{quote.destination}</span>)}
        {row("Fee", ethText(quote.requiredFeeWei) ? `Up to ${cost(quote.requiredFeeWei)}` : "Not read")}
        {row("Total", cost(quote.requiredTotalWei))}
        <p className="min-h-8 text-[11.5px] leading-4" style={{ color: timed && expired ? "var(--status-amber)" : "var(--text-secondary)" }}>
          {timed
            ? expired
              ? "This 30-second quote expired before you confirmed. Press New Quote for a fresh ETH rate and fee."
              : `Press ${title} before the timer runs out to sign and send on Ethereum Mainnet.`
            : null}
        </p>
        {lowGas && (
          <p className="text-[11.5px] leading-4" style={{ color: "var(--status-amber)" }}>
            Leaves less than one transaction&apos;s gas in your wallet. Keep a small ETH buffer so you can withdraw unused funds before day 30.
          </p>
        )}
        <p className="text-[11.5px] leading-4" style={{ color: "var(--text-secondary)" }}>
          {shown.route === "funding"
            ? "Beta: Ethereum Mainnet deposits can't be undone. Untouched zkAPI deposits expire after 30 days, so withdraw unused ETH before day 30."
            : shown.route === "return"
              ? "Beta: Ethereum Mainnet sends can't be undone. Check the address and fee before confirming."
              : "This withdrawal is reserved and zkAPI chats are paused until it completes. Press Confirm Withdrawal to sign and send on Ethereum Mainnet, or Close to finish it later."}
        </p>
        <div className="flex flex-wrap items-center gap-2 pt-1">
          <span className="text-[12px] tabular-nums" style={{ color: "var(--text-secondary)" }}>
            {busy ?? (timed ? (expired ? "Quote expired" : `Quote valid for ${countdown(quote.expiresAt - now)}`) : null)}
          </span>
          <span className="ml-auto text-[12px]" style={{ color: "var(--text-secondary)" }}>
            {!expired && block}
          </span>
          <button type="button" onClick={cancelReview} className="cloak-btn-secondary">
            {shown.route === "withdrawal" ? "Close" : "Cancel"}
          </button>
          <button
            type="button"
            disabled={!expired && block !== null}
            onClick={() => void confirm(shown)}
            className="cloak-btn-primary"
          >
            {expired ? (timed ? "New Quote" : "Update Fee") : title}
          </button>
        </div>
      </div>
    );
  };

  const previewBlock = (estimate: ZkApiWithdrawalFee) => {
    const shortfall = digits(estimate.shortfallWei);
    const block = chain?.paused
      ? "Paused by operator"
      : shortfall !== null && shortfall > 0n
        ? `Your wallet needs at least ${ethText(estimate.shortfallWei, true)} more for gas before a withdrawal can start.`
        : null;
    return (
      <div
        className="space-y-1.5 rounded-[7px] p-2.5"
        style={{ background: "var(--bg-card)", border: "1px solid var(--border-strong)" }}
      >
        {wallet && row("Amount", ethTextGwei(wallet.withdrawal.privateBalance))}
        {wallet && row("To", <span className="font-mono-cloak" title={wallet.funding.address}>{wallet.funding.address}</span>)}
        {row("Estimated Fee", ethText(estimate.feeReserveWei) ? `Up to ${ethText(estimate.feeReserveWei)}` : "Not read")}
        <p className="min-h-8 text-[11.5px] leading-4" style={{ color: block ? "var(--status-amber)" : "var(--text-secondary)" }}>
          {block
            ? `${block} Your deposit still pays for chats.`
            : "Starting a withdrawal reserves this deposit and pauses zkAPI chats until it completes. Cancel now to keep your deposit active."}
        </p>
        <div className="flex items-center justify-end gap-2">
          <span className="mr-auto text-[12px]" style={{ color: "var(--text-secondary)" }}>
            {asking === "quote" ? "Preparing the withdrawal over Tor…" : null}
          </span>
          <button type="button" onClick={cancelReview} className="cloak-btn-secondary">
            Cancel
          </button>
          <button type="button" disabled={block !== null} onClick={() => void quoteWithdrawal()} className="cloak-btn-primary">
            Start Withdrawal
          </button>
        </div>
      </div>
    );
  };

  const withdrawRow = (prominent: boolean, previewFirst: boolean) => {
    if (review?.route === "withdrawal") return reviewBlock(review);
    if (previewFirst && preview) return previewBlock(preview);
    return (
      <div className="flex flex-wrap items-center justify-end gap-2">
        <span className="mr-auto text-[12px]" style={{ color: "var(--text-secondary)" }}>
          {asking === "preview" ? "Checking the Ethereum gas fee over Tor…" : asking === "quote" ? "Preparing the withdrawal over Tor…" : null}
        </span>
        {withdrawBlock && (
          <span className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
            {withdrawBlock}
          </span>
        )}
        <button
          type="button"
          disabled={withdrawBlock !== null}
          onClick={() => void (previewFirst ? previewWithdrawal() : quoteWithdrawal())}
          title="Checks the Ethereum gas fee before a withdrawal starts."
          className={prominent ? "cloak-btn-primary" : "cloak-btn-secondary"}
        >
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
            {row("Active Deposit", "$0.00 · None yet")}
            <p className="text-[11.5px] leading-4" style={{ color: "var(--text-secondary)" }}>
              {chainBalance === 0n
                ? "Send ETH to your wallet above first, then deposit ETH here to unlock unlinkable one-time keys."
                : "Moves ETH from your wallet above into the zkAPI vault. Chats spend from this deposit using fresh one-time keys, and unused ETH can be withdrawn back to your wallet anytime within 30 days."}
            </p>
            {review?.route === "funding" ? (
              reviewBlock(review)
            ) : (
              <>
                <div className="flex flex-wrap items-center gap-1.5">
                  {["5", "10", "20"].map((amount) => (
                    <button
                      key={amount}
                      type="button"
                      onClick={() => {
                        setDepositText(amount);
                        setDepositWrong(false);
                      }}
                      className="cloak-btn-secondary px-2.5 py-1 text-[12px]"
                      style={depositText === amount ? { borderColor: "var(--cta-bg)" } : undefined}
                    >
                      ${amount}
                    </button>
                  ))}
                  <span className="pl-1 text-[12px]" style={{ color: "var(--text-secondary)" }}>
                    $
                  </span>
                  <input
                    type="text"
                    inputMode="decimal"
                    value={depositText}
                    onChange={(e) => {
                      setDepositText(e.target.value);
                      setDepositWrong(false);
                    }}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") pressDeposit();
                    }}
                    aria-label="Deposit amount in US dollars"
                    placeholder="10"
                    className="cloak-input font-mono-cloak w-[80px]"
                  />
                </div>
                <p className="text-[11.5px] leading-4" style={{ color: "var(--text-secondary)" }}>
                  Start with $5 to $10: $5 unlocks models up to Tier 25, and $10 or more leaves room for several flagship turns. Keep a little ETH in your wallet for withdrawal gas. Beta: untouched deposits expire after 30 days and can then be claimed by the operator, so withdraw unused ETH before day 30.
                </p>
                <p
                  className="min-h-4 text-[12px] leading-4"
                  style={{ color: depositWrong ? "var(--status-red)" : "var(--status-amber)" }}
                >
                  {depositWrong ? "Enter an amount in dollars, like 10." : over50 ? "Over $50. Deposit only what you'll spend." : null}
                </p>
                <div className="flex flex-wrap items-center justify-end gap-2">
                  <span className="mr-auto text-[12px]" style={{ color: "var(--text-secondary)" }}>
                    {asking === "quote" ? "Getting an ETH quote over Tor…" : null}
                  </span>
                  {depositBlock && (
                    <span className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                      {depositBlock}
                    </span>
                  )}
                  <button
                    type="button"
                    disabled={depositBlock !== null}
                    onClick={pressDeposit}
                    title="Shows what the deposit and Ethereum fee cost in ETH before anything is sent."
                    className="cloak-btn-primary"
                  >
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
            {row("Depositing", wallet.funding.transactionHash ? shortHash(wallet.funding.transactionHash) : "")}
            <p className="text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
              {ZKAPI_STAGE[state.stage] ?? "Sent. Waiting for confirmation."}
            </p>
          </div>
        );
      case "ready":
      case "settling":
        return (
          <div className="space-y-1.5">
            {row(
              "Balance",
              `${ethTextGwei(wallet.withdrawal.privateBalance)} · ${state.kind === "settling" ? "Settling the last request" : "Ready"}`
            )}
            {expiryTs !== null &&
              row(
                "Expires",
                new Date(expiryTs * 1000).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" })
              )}
            {expiryTs !== null && (
              <div className="flex items-center justify-between gap-3">
                <div>
                  <p className="text-[12.5px] font-medium">Auto-withdraw</p>
                  <p className="text-[11.5px] leading-4" style={{ color: "var(--text-secondary)" }}>
                    Automatically withdraws unspent ETH back to your wallet 3 days before expiry while Cloak is open and running.
                  </p>
                </div>
                <Switch label="Auto-withdraw" checked={autoWithdraw} onChange={(on) => void setAutoWithdraw(on)} />
              </div>
            )}
            <p
              className="min-h-4 text-[12px] leading-4"
              style={{ color: band === "due" ? "var(--status-red)" : "var(--status-amber)" }}
            >
              {expiryTs !== null && band === "near"
                ? `Expires ${new Date(expiryTs * 1000).toLocaleDateString(undefined, { day: "numeric", month: "short" })}. Withdraw before then.`
                : band === "due"
                  ? "Expired. Withdraw now."
                  : null}
            </p>
            <p className="text-[11.5px] leading-4" style={{ color: "var(--text-secondary)" }}>
              After the expiry the service&apos;s operator can claim the deposit, spent or not. Chats spend from this deposit using fresh one-time keys. To add more ETH, withdraw first and make a new deposit.
            </p>
            {withdrawRow(band === "near" || band === "due", true)}
          </div>
        );
      case "withdrawing":
        return (
          <div className="space-y-1.5">
            {row("Withdrawing", wallet.withdrawal.transactionHash ? shortHash(wallet.withdrawal.transactionHash) : "")}
            <p className="text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
              {ZKAPI_PHASE[state.phase] ?? "Quoted. Review it to withdraw."}
            </p>
            {wallet.withdrawal.destination &&
              row("To", <span className="font-mono-cloak" title={wallet.withdrawal.destination}>{wallet.withdrawal.destination}</span>)}
            {REQUOTE_PHASES.includes(state.phase) && withdrawRow(true, false)}
          </div>
        );
      case "taken":
        return (
          <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
            This deposit was closed on Ethereum. Any ETH still in the wallet above can still be sent out.
          </p>
        );
      case "failed":
        return (
          <div className="flex items-center justify-between gap-2">
            <p className="text-[12px]" style={{ color: "var(--status-red)" }} title={state.phase}>
              The deposit stopped at a step Cloak can&apos;t continue from.
            </p>
            <button type="button" onClick={() => void refresh(true)} className="cloak-btn-secondary">
              Try Again
            </button>
          </div>
        );
    }
  })();

  return (
    <div
      className="space-y-3 rounded-[8px] p-3.5"
      style={{ background: "var(--bg-card-subtle)", border: "1px solid var(--border-hairline)" }}
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <p className="text-[13px] font-semibold">zkAPI Deposit</p>
          {pill}
        </div>
        <button
          type="button"
          disabled={!vmRunning}
          onClick={() => void refresh()}
          className="cloak-btn-secondary inline-flex items-center gap-1"
        >
          <RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${reading ? "animate-spin" : ""}`} />
          Refresh
        </button>
      </div>

      {/* Two lines kept free beside the fix, so the section keeps its height whatever it says. */}
      {!vmRunning && (
        <div className="flex h-9 items-center justify-between gap-3">
          <p className="min-w-0 text-[12px] leading-4 line-clamp-2" style={{ color: "var(--text-secondary)" }}>
            {stop
              ? stop.startAgain
                ? stop.title
                : `${stop.title} ${stop.remedy}`
              : "Start Tor and the Sealed VM to see this wallet."}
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
            <p className="min-w-0 flex-1 truncate font-mono-cloak text-[11.5px]" title={wallet.funding.address}>
              {wallet.funding.address}
            </p>
            <button
              type="button"
              onClick={() => onShowQr("ETH Wallet", wallet.funding.address, "ETH on Ethereum Mainnet")}
              className="cloak-btn-secondary inline-flex items-center gap-1"
            >
              <QrCode aria-hidden="true" className="h-3.5 w-3.5" />
              QR
            </button>
          </div>
          {row("Asset", "ETH · Ethereum Mainnet")}
          {row("Wallet Balance", ethText(wallet.funding.ethBalance) ?? "Not read")}
          <p className="text-[11.5px] leading-4" style={{ color: "var(--text-secondary)" }}>
            Send only ETH on Ethereum Mainnet here, then move it into your zkAPI deposit below.
          </p>
          {wallet.returning.phase === "return_pending" &&
            row("Send Pending", wallet.returning.transactionHash ? shortHash(wallet.returning.transactionHash) : "")}
          {wallet.returning.phase === "reverted" && (
            <p className="text-[11.5px] leading-4" style={{ color: "var(--status-amber)" }}>
              The last ETH send failed on Ethereum. Your balance, less gas, stays in this wallet.
            </p>
          )}
          {review?.route === "return" ? (
            reviewBlock(review)
          ) : (
            <div className="flex flex-wrap items-center justify-end gap-2">
              {sendBlock && (
                <span className="mr-auto text-[12px]" style={{ color: "var(--text-secondary)" }}>
                  {sendBlock}
                </span>
              )}
              <button
                type="button"
                disabled={sendBlock !== null}
                onClick={() => {
                  setSendWrong(null);
                  setSendOpen(true);
                }}
                title="Sends ETH from this wallet to an address you type."
                className="cloak-btn-secondary"
              >
                Send ETH
              </button>
            </div>
          )}
          <NoteLine note={walletNote} lines={2} />
        </div>
      )}

      {depositBody && (
        <div className="space-y-2 pt-2.5" style={{ borderTop: "1px solid var(--border-hairline)" }}>
          {depositBody}
          <NoteLine note={depositNote} lines={3} />
        </div>
      )}

      <Disclosure title="Tiers" subtitle="What each deposit holds per turn" open={tiersOpen} onToggle={() => setTiersOpen((v) => !v)}>
        <div className="overflow-x-auto">
          <table className="w-full text-left text-[11.5px] tabular-nums">
            <thead>
              <tr style={{ color: "var(--text-muted)" }}>
                <th className="py-1 pr-3 font-medium">Deposit</th>
                <th className="py-1 pr-3 font-medium">Hold</th>
                <th className="py-1 pr-3 font-medium">Tier</th>
                <th className="py-1 font-medium">Models</th>
              </tr>
            </thead>
            <tbody>
              {ZKAPI_TIERS.map((tier) => (
                <tr key={tier.tier} style={{ borderTop: "1px solid var(--border-hairline)" }}>
                  <td className="py-1.5 pr-3 font-medium">{tier.deposit}</td>
                  <td className="py-1.5 pr-3">{tier.hold}</td>
                  <td className="py-1.5 pr-3">{tier.tier}</td>
                  <td className="py-1.5" style={{ color: "var(--text-secondary)" }}>{tier.models}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </Disclosure>

      <Modal open={sendOpen} title="Send ETH" onClose={() => setSendOpen(false)} maxWidth="max-w-md">
        <form
          className="space-y-3 pt-3"
          onSubmit={(e) => {
            e.preventDefault();
            reviewSend();
          }}
        >
          <label className="block space-y-1">
            <span className="block text-[12.5px] font-medium">To</span>
            <input
              type="text"
              value={sendTo}
              onChange={(e) => setSendTo(e.target.value)}
              placeholder="0x…"
              aria-label="Recipient Ethereum address"
              className="cloak-input font-mono-cloak w-full"
            />
          </label>
          <label className="block space-y-1">
            <span className="block text-[12.5px] font-medium">Amount</span>
            <span className="flex items-center gap-2">
              <input
                type="text"
                inputMode="decimal"
                value={sendAmount}
                onChange={(e) => setSendAmount(e.target.value)}
                placeholder="0.0"
                aria-label="Amount in ETH"
                className="cloak-input font-mono-cloak w-[160px]"
              />
              <span className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                ETH
              </span>
              <button
                type="button"
                onClick={() => setSendAmount(ethExact(wallet?.funding.ethBalance ?? "") ?? "")}
                title="All of the balance, less the fee."
                className="cloak-btn-secondary"
              >
                Max
              </button>
            </span>
          </label>
          <p className="min-h-4 text-[12px] leading-4" style={{ color: "var(--status-red)" }}>
            {sendWrong}
          </p>
          <p className="text-[11.5px] leading-4" style={{ color: "var(--text-secondary)" }}>
            Beta: Ethereum Mainnet sends can&apos;t be undone. Check the address before confirming.
          </p>
          <div className="flex justify-end gap-2">
            <button type="button" onClick={() => setSendOpen(false)} className="cloak-btn-secondary">
              Cancel
            </button>
            <button type="submit" className="cloak-btn-primary">
              Review
            </button>
          </div>
        </form>
      </Modal>
    </div>
  );
}

// ---------------------------------------------------------------------------
// Rows 73 & 77: Venice Credit Balance & Top-Up Modal
// ---------------------------------------------------------------------------

/** A money action waiting for its second press, as the Mac's confirmation dialogs ask. */
interface Confirmation {
  title: string;
  message: string;
  confirmLabel: string;
  onConfirm: () => void;
}

function ConfirmModal({ request, onClose }: { request: Confirmation | null; onClose: () => void }) {
  return (
    <Modal open={request !== null} title={request?.title ?? ""} onClose={onClose} maxWidth="max-w-sm">
      {request && (
        <div className="space-y-4">
          <p className="whitespace-pre-line text-[12.5px] [overflow-wrap:anywhere]" style={{ color: "var(--text-secondary)" }}>
            {request.message}
          </p>
          <div className="flex justify-end gap-2">
            <button type="button" data-autofocus onClick={onClose} className="cloak-btn-secondary">
              Cancel
            </button>
            <button
              type="button"
              onClick={() => {
                onClose();
                request.onConfirm();
              }}
              className="cloak-btn-primary"
            >
              {request.confirmLabel}
            </button>
          </div>
        </div>
      )}
    </Modal>
  );
}

type Note = { tone: "error" | "ok" | "warn" | "muted"; text: string };

const NOTE_COLOR: Record<Note["tone"], string> = {
  error: "var(--status-red)",
  ok: "var(--status-green)",
  warn: "var(--status-amber)",
  muted: "var(--text-secondary)",
};

/** One line of outcome under a money form, with room kept for it so nothing below moves. */
function NoteLine({ note, lines }: { note: Note | null; lines: 2 | 3 }) {
  return (
    <p
      role="status"
      aria-live="polite"
      className={`text-[12px] leading-4 [overflow-wrap:anywhere] ${lines === 3 ? "min-h-12" : "min-h-8"}`}
      style={{ color: note ? NOTE_COLOR[note.tone] : undefined }}
    >
      {note?.text}
    </p>
  );
}

/** What a failed wallet action says. */
export function fundsErrorText(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

/** A top-up that may still settle on Base, with the balances it left (`VeniceTopUpGuard`). */
interface SentTopUp {
  amountMicroUsd: number;
  beforeUsdcMicro: number | null;
  beforeCreditUsd: number | null;
}

/** Base USDC fell, or Venice credit rose, by the whole top-up (`VeniceTopUpGuard.evaluate`). */
function topUpSettled(sent: SentTopUp, usdcMicro: number, creditUsd: number): boolean {
  const usdcDropped = sent.beforeUsdcMicro !== null && sent.beforeUsdcMicro - usdcMicro >= sent.amountMicroUsd;
  const creditRose =
    sent.beforeCreditUsd !== null &&
    Math.round((creditUsd - sent.beforeCreditUsd) * 1_000_000) >= sent.amountMicroUsd;
  return usdcDropped || creditRose;
}

export function VeniceTopUpModal({
  open,
  credit,
  uncertainTopUp = null,
  onStateUpdated,
  onRefresh,
  onAnnounce,
  onClose,
}: {
  open: boolean;
  credit: VeniceCreditBalanceDto | null;
  uncertainTopUp?: VeniceTopUpGuard | null;
  onStateUpdated?: (next: AppStateSnapshot) => void;
  onRefresh: () => Promise<VeniceCreditBalanceDto | null>;
  onAnnounce: (msg: string) => void;
  onClose: () => void;
}) {
  const [amountUsd, setAmountUsd] = useState("5");
  const [note, setNote] = useState<Note | null>(null);
  const [confirming, setConfirming] = useState<Confirmation | null>(null);
  const [sent, setSent] = useState<SentTopUp | null>(null);
  const [busy, setBusy] = useState(false);

  const least = credit?.topUpLeastMicroUsd ?? null;
  const funds = credit?.walletBaseUsdcMicro ?? null;
  const persistedGuard: SentTopUp | null = uncertainTopUp
    ? {
        amountMicroUsd: uncertainTopUp.amountMicroUsd,
        beforeUsdcMicro: uncertainTopUp.beforeUsdcMicroUsd,
        beforeCreditUsd:
          uncertainTopUp.beforeCreditMicroUsd !== null
            ? uncertainTopUp.beforeCreditMicroUsd / 1_000_000
            : null,
      }
    : null;
  const activeUncertain = sent ?? persistedGuard;

  const topUp = async (micros: number) => {
    if (busy) return;
    const before: SentTopUp = {
      amountMicroUsd: micros,
      beforeUsdcMicro: funds,
      beforeCreditUsd: credit?.walletCreditUsd ?? null,
    };
    setBusy(true);
    setSent(null);
    setNote({ tone: "muted", text: "Topping up…" });
    try {
      const outcome = await cloakIpc.topUpVeniceCredit(micros);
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
      setNote({ tone: "error", text: fundsErrorText(err) });
    } finally {
      setBusy(false);
    }
  };

  const clearUncertainGuard = async () => {
    if (busy) return;
    setBusy(true);
    try {
      const next = await cloakIpc.clearVeniceUncertainTopUp();
      onStateUpdated?.(next);
      setSent(null);
      setNote({ tone: "ok", text: "Cleared uncertain top-up alert. You can try again if balances stayed unchanged." });
      onAnnounce("Cleared Venice uncertain top-up alert");
    } catch (err) {
      setNote({ tone: "error", text: fundsErrorText(err) });
    } finally {
      setBusy(false);
    }
  };

  const prepareTopUp = () => {
    if (busy || activeUncertain) return;
    const micros = parseTopUpUsd(amountUsd);
    if (micros === null) {
      setNote({ tone: "error", text: "Enter a valid dollar amount (e.g. 5)." });
      return;
    }
    if (least !== null && micros < least) {
      setNote({ tone: "error", text: `Minimum top-up is ${dollarsToCents(least / 1_000_000)} USDC on Base.` });
      return;
    }
    if (funds !== null && micros > funds) {
      setNote({
        tone: "error",
        text: `Not enough Base USDC in this wallet (${dollarsToCents(funds / 1_000_000)} available).`,
      });
      return;
    }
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
    if (busy) return;
    setBusy(true);
    try {
      const next = await onRefresh();
      if (!activeUncertain || next?.walletBaseUsdcMicro == null || next.walletCreditUsd === null) return;
      if (topUpSettled(activeUncertain, next.walletBaseUsdcMicro, next.walletCreditUsd)) {
        const cleared = await cloakIpc.clearVeniceUncertainTopUp().catch(() => null);
        if (cleared) onStateUpdated?.(cleared);
        setSent(null);
        setNote({
          tone: "ok",
          text: `Earlier ${dollarsToCents(activeUncertain.amountMicroUsd / 1_000_000)} top-up settled. Balances updated.`,
        });
      } else {
        setNote({
          tone: "warn",
          text: "Balances haven't changed yet. Your signed transfer may still settle on Base. Check again before clearing the alert.",
        });
      }
    } finally {
      setBusy(false);
    }
  };

  const creditText =
    credit?.walletCreditUsd != null
      ? dollarsToCents(credit.walletCreditUsd)
      : (credit?.walletCreditStop ?? "Not read");

  return (
    <>
      <Modal
        open={open}
        title="Venice Credit"
        subtitle="Pays from your Base USDC wallet. No Base ETH needed."
        onClose={onClose}
        maxWidth="max-w-md"
      >
        <div className="space-y-4 pt-3">
          <div
            className="grid gap-2 sm:grid-cols-2 rounded-[8px] p-3 text-[12px] tabular-nums"
            style={{ background: "var(--bg-card-subtle)", border: "1px solid var(--border-hairline)" }}
          >
            <div>
              <p style={{ color: "var(--text-muted)" }}>Credit</p>
              <p className="font-semibold">{creditText}</p>
            </div>
            <div>
              <p style={{ color: "var(--text-muted)" }}>Base USDC</p>
              <p className="font-semibold">{funds !== null ? dollarsToCents(funds / 1_000_000) : "Not read"}</p>
            </div>
          </div>

          <div className="flex flex-wrap items-center gap-2">
            {["5", "10", "20"].map((preset) => (
              <button
                key={preset}
                type="button"
                onClick={() => {
                  setAmountUsd(preset);
                  setNote(null);
                }}
                className="cloak-btn-secondary"
                style={amountUsd === preset ? { borderColor: "var(--cta-bg)" } : undefined}
              >
                ${preset}
              </button>
            ))}
            <input
              type="text"
              inputMode="decimal"
              value={amountUsd}
              placeholder="5"
              onChange={(e) => {
                setAmountUsd(e.target.value);
                setNote(null);
              }}
              aria-label="Top-up amount in US dollars"
              className="cloak-input font-mono-cloak w-[120px]"
            />
          </div>

          <div className="space-y-1 text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
            {least !== null && <p>Minimum top-up: {dollarsToCents(least / 1_000_000)} USDC on Base.</p>}
            <p>Beta: top-ups are Base USDC transfers that can't be undone. Move only what you expect to spend.</p>
          </div>

          {activeUncertain && (
            <div
              role="alert"
              className="space-y-2 rounded-[8px] p-3 text-[12px]"
              style={{
                background: "var(--status-amber-bg)",
                border: "1px solid var(--status-amber-border)",
              }}
            >
              <div className="flex items-start gap-2">
                <AlertTriangle
                  aria-hidden="true"
                  className="mt-0.5 h-4 w-4 shrink-0"
                  style={{ color: "var(--status-amber)" }}
                />
                <p className="min-w-0 flex-1 [overflow-wrap:anywhere]">
                  A {dollarsToCents(activeUncertain.amountMicroUsd / 1_000_000)} Venice top-up is
                  unconfirmed on Base. New top-ups are paused to prevent double-signing until you
                  verify balances or clear this alert.
                </p>
              </div>
              <div className="flex flex-wrap justify-end gap-2">
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => void verifyBalances()}
                  className="cloak-btn-secondary"
                >
                  Verify Balances
                </button>
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => void clearUncertainGuard()}
                  className="cloak-btn-secondary"
                >
                  Clear Alert
                </button>
              </div>
            </div>
          )}

          <NoteLine note={note} lines={3} />

          <div className="flex justify-end gap-2">
            <button type="button" onClick={onClose} className="cloak-btn-secondary">
              Close
            </button>
            <button
              type="button"
              disabled={busy || Boolean(activeUncertain)}
              onClick={prepareTopUp}
              className="cloak-btn-primary"
            >
              {busy ? "Working…" : "Top Up"}
            </button>
          </div>
        </div>
      </Modal>
      <ConfirmModal request={confirming} onClose={() => setConfirming(null)} />
    </>
  );
}

// ---------------------------------------------------------------------------
// Rows 81 & 82: Arc Send USDC & Circle Gateway Modal
// ---------------------------------------------------------------------------

/** A recipient Arc or Circle Gateway takes (`ArcClient.isValidEVMAddress`). */
function isArcAddress(text: string): boolean {
  const body = /^0x([0-9a-fA-F]{40})$/.exec(text.trim())?.[1];
  return body !== undefined && /[^0]/.test(body);
}

/** A hash cut to its ends (`ArcMode.shortHash`). */
function shortHash(hash: string): string {
  return hash.length > 14 ? `${hash.slice(0, 10)}…${hash.slice(-4)}` : hash;
}

/** The colour of a Gateway bridge's status word as Circle writes it. */
function gatewayTone(status: string): "green" | "amber" | "red" {
  const word = status.toLowerCase();
  if (word === "complete" || word === "completed") return "green";
  if (word === "failed" || word === "expired") return "red";
  return "amber";
}

const BAD_AMOUNT = "Enter an amount above $0.00.";
const BAD_ADDRESS = "That address does not read. Check it, then try again.";

export function ArcTransfersModal({
  open,
  veniceAddress,
  onBalancesChanged,
  onAnnounce,
  onClose,
}: {
  open: boolean;
  veniceAddress: string | null;
  onBalancesChanged: () => Promise<unknown>;
  onAnnounce: (msg: string) => void;
  onClose: () => void;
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

  useEffect(() => {
    if (open && veniceAddress && bridgeRecipient === "") setBridgeRecipient(veniceAddress);
  }, [open, veniceAddress, bridgeRecipient]);

  /** Reads the bridges Cloak keeps, which last after it closes. */
  const loadKept = async () => {
    try {
      setKept(await cloakIpc.listArcBridges());
    } catch (err) {
      setNote({ tone: "error", text: fundsErrorText(err) });
    }
  };

  useEffect(() => {
    if (open) void loadKept();
  }, [open]);

  /** Runs one wallet action, says how it ended, and reads balances and kept bridges again. */
  const run = async (working: string, action: () => Promise<string>) => {
    if (busy) return;
    setBusy(true);
    setNote({ tone: "muted", text: working });
    try {
      const text = await action();
      setNote({ tone: "ok", text });
      onAnnounce(text);
      await onBalancesChanged();
    } catch (err) {
      setNote({ tone: "error", text: fundsErrorText(err) });
    } finally {
      setBusy(false);
    }
    await loadKept();
  };

  const prepareSend = () => {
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
      onConfirm: () =>
        void run("Sending…", async () => {
          const receipt = await cloakIpc.sendArcUsdc(to, micros);
          return `Sent ${amount} USDC on Arc. Transaction ${shortHash(receipt.txHash)}.`;
        }),
    });
  };

  const prepareDeposit = () => {
    const micros = parseArcUsd(depositAmount);
    if (!micros) return setNote({ tone: "error", text: BAD_AMOUNT });
    const amount = exactUsd(micros);
    setNote(null);
    setConfirming({
      title: "Deposit",
      message: `Deposit ${amount} USDC into Circle Gateway?\n\nThis approves and deposits it into your Circle Gateway balance on Arc, which only this wallet can spend. The network fee is paid in Arc USDC.`,
      confirmLabel: "Confirm & Sign",
      onConfirm: () =>
        void run("Depositing…", async () => {
          const receipt = await cloakIpc.circleGatewayDeposit(micros);
          return `Deposited ${amount} USDC into Circle Gateway. Transaction ${shortHash(receipt.depositTxHash)}.`;
        }),
    });
  };

  const bridge = async (recipient: string, micros: number, maxFeeMicros: number) => {
    const amount = exactUsd(micros);
    await run("Signing…", async () => {
      const { transferId, mintTxHash, totalFeeUSDC } = await cloakIpc.circleGatewayTransfer(recipient, micros, maxFeeMicros);
      const ref = mintTxHash ? `Base transaction ${shortHash(mintTxHash)}` : transferId ? `transfer ${shortHash(transferId)}` : "signed";
      const fee = totalFeeUSDC ? `, fee ${totalFeeUSDC} USDC` : "";
      return `Circle Gateway is sending ${amount} USDC from Arc to Base (${ref}${fee}).`;
    });
  };

  const prepareBridge = async () => {
    if (busy) return;
    const micros = parseArcUsd(bridgeAmount);
    if (!micros) return setNote({ tone: "error", text: BAD_AMOUNT });
    const recipient = bridgeRecipient.trim();
    if (!isArcAddress(recipient)) return setNote({ tone: "error", text: BAD_ADDRESS });
    if (route === "cctp") return prepareBurn(recipient, micros);
    setBusy(true);
    setNote({ tone: "muted", text: "Getting Circle's fee…" });
    try {
      const quote = await cloakIpc.circleGatewayEstimate(recipient, micros);
      const forwarding = quote.forwardingFeeUSDC ? ` + forwarding ${quote.forwardingFeeUSDC}` : "";
      setNote(null);
      setConfirming({
        title: "Bridge",
        message: `Bridge ${exactUsd(micros)} USDC from Arc to Base?\n\nThis signs a transfer from your Circle Gateway balance on Arc to ${recipient} on Base.\n\nCircle's fee now: ${quote.totalFeeUSDC} USDC (base ${quote.baseFeeUSDC}${forwarding} USDC). The most it can take is ${exactUsd(quote.maxFeeMicros)}.`,
        confirmLabel: "Confirm & Sign",
        onConfirm: () => void bridge(recipient, micros, quote.maxFeeMicros),
      });
    } catch (err) {
      setNote({ tone: "error", text: fundsErrorText(err) });
    } finally {
      setBusy(false);
    }
  };

  const checkStatus = (transferId: string) =>
    void run("Checking…", async () => {
      const live = await cloakIpc.circleGatewayStatus(transferId);
      const mint = live.mintTxHash ? `. Base transaction ${shortHash(live.mintTxHash)}` : "";
      return `Circle Gateway transfer ${shortHash(transferId)}: ${live.status}${mint}.`;
    });

  const prepareBurn = (recipient: string, micros: number) => {
    const amount = exactUsd(micros);
    setNote(null);
    setConfirming({
      title: "Burn",
      message: `Burn ${amount} USDC on Arc for ${recipient} on Base?\n\nCircle takes a small dynamic fast-transfer fee from the burn. When Circle is ready, choose a Base ETH wallet and press Mint to receive it on Base.\n\nCloak keeps the burn after it closes, so you can mint later.`,
      confirmLabel: "Confirm & Sign",
      onConfirm: () =>
        void run("Signing…", async () => {
          const receipt = await cloakIpc.circleCctpBurn(recipient, micros);
          if (receipt.confirmed === false) {
            return `Broadcast ${amount} USDC burn on Arc (${shortHash(receipt.burnTxHash)}; confirmation timed out and was saved to journal). Check Status once Circle attests it.`;
          }
          return `Burned ${amount} USDC on Arc. Transaction ${shortHash(receipt.burnTxHash)}. Press Mint once Circle has finished it.`;
        }),
    });
  };

  const checkBurn = (burnTxHash: string) =>
    void run("Checking…", async () => {
      const check = await cloakIpc.checkCctpBurn(burnTxHash);
      if (check.alreadyMinted) {
        return `Burn ${shortHash(burnTxHash.trim())} was already minted on Base — cleared from pending queue.`;
      }
      return check.ready
        ? `Circle is ready. Choose a Base ETH gas wallet and press Mint to receive it on Base.`
        : `Circle hasn't finished burn ${shortHash(burnTxHash.trim())} yet. Check again in a few seconds.`;
    });

  const mintBurn = (burnTxHash: string, amountMicroUnits: number) =>
    void run("Signing…", async () => {
      const receipt = await cloakIpc.circleCctpMint(burnTxHash, gasWallet);
      if (receipt.alreadyMinted) {
        return `Burn ${shortHash(burnTxHash.trim())} was already minted on Base — cleared from pending queue.`;
      }
      const amount = amountMicroUnits > 0 ? `${exactUsd(amountMicroUnits)} ` : "";
      return `Minted ${amount}USDC on Base. Transaction ${shortHash(receipt.mintTxHash)}.`;
    });

  const clearBurn = (burnTxHash: string) =>
    void run("Clearing…", async () => {
      await cloakIpc.clearCctpBurn(burnTxHash);
      return `Cleared. To finish it later, use Resume with ${burnTxHash}.`;
    });

  const pendingBurns = kept.cctpBurns;

  const amountField = (id: string, label: string, value: string, onChange: (next: string) => void) => (
    <div className="flex items-center gap-2">
      <label htmlFor={id} className="text-[12.5px] font-medium w-[72px] shrink-0">
        {label}
      </label>
      <span style={{ color: "var(--text-muted)" }}>$</span>
      <input
        id={id}
        type="text"
        inputMode="decimal"
        value={value}
        onChange={(e) => {
          onChange(e.target.value);
          setNote(null);
        }}
        className="cloak-input font-mono-cloak w-[110px]"
      />
    </div>
  );

  return (
    <>
      <Modal
        open={open}
        title="Arc USDC"
        subtitle="Arc is a public ledger. Anyone can see these transfers."
        onClose={onClose}
        maxWidth="max-w-lg"
      >
        <div className="space-y-4 pt-3">
          <SegmentedControl<"send" | "bridge">
            ariaLabel="Arc action"
            value={tab}
            onChange={(next) => {
              setTab(next);
              setNote(null);
            }}
            options={[
              { value: "send", label: "Send" },
              { value: "bridge", label: "Bridge" },
            ]}
          />

          {/* Both panels share one cell, so switching never changes the height. */}
          <div className="grid grid-cols-1">
            <div className={`space-y-3 [grid-area:1/1] ${tab === "send" ? "" : "invisible"}`} inert={tab !== "send"}>
              <div className="flex items-center gap-2">
                <label htmlFor="arc-recipient" className="text-[12.5px] font-medium w-[72px] shrink-0">
                  Recipient
                </label>
                <input
                  id="arc-recipient"
                  type="text"
                  value={sendRecipient}
                  onChange={(e) => {
                    setSendRecipient(e.target.value);
                    setNote(null);
                  }}
                  placeholder="0x… Arc address"
                  className="cloak-input font-mono-cloak min-w-0 flex-1"
                />
              </div>
              <div className="flex items-center justify-between gap-2">
                {amountField("arc-amount", "Amount", sendAmount, setSendAmount)}
                <button type="button" disabled={busy} onClick={prepareSend} className="cloak-btn-primary">
                  Send
                </button>
              </div>
            </div>
            <div className={`space-y-3 [grid-area:1/1] ${tab === "bridge" ? "" : "invisible"}`} inert={tab !== "bridge"}>
              <SegmentedControl<"gateway" | "cctp">
                ariaLabel="Bridge route"
                value={route}
                onChange={(next) => {
                  setRoute(next);
                  setNote(null);
                }}
                options={[
                  { value: "gateway", label: "Gateway" },
                  { value: "cctp", label: "CCTP V2" },
                ]}
              />
              {/* Deposit and Resume share one cell, so switching routes never changes the height. */}
              <div className="grid grid-cols-1">
                <div
                  className={`flex items-center justify-between gap-2 [grid-area:1/1] ${route === "gateway" ? "" : "invisible"}`}
                  inert={route !== "gateway"}
                >
                  {amountField("gw-deposit", "Deposit", depositAmount, setDepositAmount)}
                  <button type="button" disabled={busy} onClick={prepareDeposit} className="cloak-btn-secondary">
                    Deposit
                  </button>
                </div>
                <div
                  className={`flex items-center gap-2 [grid-area:1/1] ${route === "cctp" ? "" : "invisible"}`}
                  inert={route !== "cctp"}
                >
                  <label htmlFor="cctp-resume" className="text-[12.5px] font-medium w-[72px] shrink-0">
                    Resume
                  </label>
                  <input
                    id="cctp-resume"
                    type="text"
                    value={resumeHash}
                    onChange={(e) => {
                      setResumeHash(e.target.value);
                      setNote(null);
                    }}
                    placeholder="0x… burn transaction"
                    className="cloak-input font-mono-cloak min-w-0 flex-1"
                  />
                  <button type="button" disabled={busy} onClick={() => checkBurn(resumeHash)} className="cloak-btn-secondary shrink-0">
                    Check
                  </button>
                </div>
              </div>
              <div className="flex items-center gap-2">
                <label htmlFor="gw-recipient" className="text-[12.5px] font-medium w-[72px] shrink-0">
                  Recipient
                </label>
                <input
                  id="gw-recipient"
                  type="text"
                  value={bridgeRecipient}
                  onChange={(e) => {
                    setBridgeRecipient(e.target.value);
                    setNote(null);
                  }}
                  placeholder="0x… Base address"
                  className="cloak-input font-mono-cloak min-w-0 flex-1"
                />
                {veniceAddress && bridgeRecipient.trim().toLowerCase() !== veniceAddress.toLowerCase() && (
                  <button type="button" onClick={() => setBridgeRecipient(veniceAddress)} className="cloak-btn-secondary">
                    Use Venice Wallet
                  </button>
                )}
              </div>
              <div className="flex items-center justify-between gap-2">
                {amountField("gw-amount", route === "gateway" ? "Bridge" : "Burn", bridgeAmount, setBridgeAmount)}
                <button type="button" disabled={busy} onClick={() => void prepareBridge()} className="cloak-btn-primary">
                  {route === "gateway" ? "Bridge" : "Burn"}
                </button>
              </div>
              {pendingBurns.length > 0 && (
                <div className="space-y-2.5 pt-1 text-[12px]">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <label htmlFor="cctp-mint-gas-wallet" className="text-[11.5px] font-medium" style={{ color: "var(--text-secondary)" }}>
                      Base ETH gas wallet for Mint
                    </label>
                    <select
                      id="cctp-mint-gas-wallet"
                      value={gasWallet}
                      disabled={busy}
                      onChange={(e) => setGasWallet(e.target.value as "venice" | "surplus" | "arc")}
                      className="cloak-input py-1 text-[11.5px]"
                    >
                      <option value="venice">Venice Base Wallet</option>
                      <option value="surplus">Surplus Base Wallet</option>
                      <option value="arc">Arc Wallet</option>
                    </select>
                  </div>
                  {pendingBurns.map((burn) => (
                    <div key={burn.burnTxHash} className="space-y-1">
                      <p className="flex items-center gap-2 font-medium tabular-nums">
                        {burn.amountMicroUnits > 0 ? `Burn ${exactUsd(burn.amountMicroUnits)} USDC to Base` : "Burn to Base"}
                        {burn.ready ? <StatusPill tone="green">Ready</StatusPill> : <StatusPill tone="amber">Waiting</StatusPill>}
                      </p>
                      <div className="flex items-center justify-between gap-2">
                        <p className="font-mono-cloak min-w-0 truncate text-[11px]" style={{ color: "var(--text-muted)" }}>
                          {burn.burnTxHash}
                        </p>
                        <div className="flex shrink-0 gap-2">
                          <button type="button" disabled={busy} onClick={() => checkBurn(burn.burnTxHash)} className="cloak-btn-secondary">
                            Check Status
                          </button>
                          <button
                            type="button"
                            disabled={busy}
                            onClick={() => mintBurn(burn.burnTxHash, burn.amountMicroUnits)}
                            className="cloak-btn-primary"
                          >
                            Mint
                          </button>
                          <button type="button" disabled={busy} onClick={() => clearBurn(burn.burnTxHash)} className="cloak-btn-secondary">
                            Clear
                          </button>
                        </div>
                      </div>
                    </div>
                  ))}
                </div>
              )}
              {kept.gatewayTransfers.slice(0, 3).map((record) => (
                <div key={record.transferId} className="flex items-center justify-between gap-2 text-[12px]">
                  <div className="min-w-0">
                    <p className="flex items-center gap-2 font-medium tabular-nums">
                      Gateway {exactUsd(record.amountMicroUnits)} USDC to Base
                      <StatusPill tone={gatewayTone(record.status)}>
                        {record.status.charAt(0).toUpperCase() + record.status.slice(1)}
                      </StatusPill>
                    </p>
                    <p className="font-mono-cloak truncate text-[11px]" style={{ color: "var(--text-muted)" }}>
                      {record.mintTxHash ?? record.transferId}
                    </p>
                  </div>
                  <button type="button" disabled={busy} onClick={() => checkStatus(record.transferId)} className="cloak-btn-secondary shrink-0">
                    Check Status
                  </button>
                </div>
              ))}
            </div>
          </div>

          <NoteLine note={note} lines={3} />

          <div className="flex justify-end">
            <button type="button" onClick={onClose} className="cloak-btn-secondary">
              Close
            </button>
          </div>
        </div>
      </Modal>
      <ConfirmModal request={confirming} onClose={() => setConfirming(null)} />
    </>
  );
}
