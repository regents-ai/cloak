import { useEffect, useMemo, useRef, useState } from "react";
import { AlertTriangle, Check, Copy, Eye, EyeOff, QrCode, RefreshCw } from "lucide-react";
import {
  VAULT_WALLET_KIND_META,
  dollarsToCents,
  exactUsd,
  parseArcUsd,
  parseTopUpUsd,
  parseUsdToMicro,
  type AppStateSnapshot,
  type VaultWalletDto,
  type VeniceCreditBalanceDto,
  type ZkApiWalletStatusDto,
} from "../types/cloak";
import { cloakIpc } from "../lib/ipc";
import { generateQrMatrix } from "../lib/qr";
import { Disclosure, Modal, SegmentedControl, StatusPill, Switch } from "./Controls";

const DEPOSIT_TIERS = [
  { deposit: "$5", estimate: "~300 prompts", models: "Fast & everyday models", note: "Recommended starter" },
  { deposit: "$10", estimate: "~700 prompts", models: "Everyday + reasoning models", note: "Good weekly balance" },
  { deposit: "$20", estimate: "~1,500 prompts", models: "All models including frontier", note: "Recommended beta cap" },
  { deposit: "$50+", estimate: "High volume", models: "All models", note: "Keep balances modest in beta" },
];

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
  const qr = useMemo(() => {
    if (!open || !address) return null;
    try {
      return generateQrMatrix(address);
    } catch {
      return null;
    }
  }, [open, address]);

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
          Send only {assetHint} to this address. Sending assets on another network may lose funds.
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
  const [clearCountdown, setClearCountdown] = useState<number | null>(null);
  const timerRef = useRef<number | null>(null);

  const stopTimer = () => {
    if (timerRef.current !== null) {
      window.clearInterval(timerRef.current);
      timerRef.current = null;
    }
  };

  useEffect(() => {
    setRevealedKey(null);
    setError(null);
    setClearCountdown(null);
    stopTimer();
    return stopTimer;
  }, [wallet?.id]);

  const handleClose = () => {
    setRevealedKey(null);
    setError(null);
    onClose();
  };

  const handleReveal = async () => {
    if (!wallet) return;
    setBusy(true);
    setError(null);
    try {
      const res = await cloakIpc.revealWalletPrivateKey(wallet.id);
      setRevealedKey(res.privateKeyHex);
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleCopy = async () => {
    if (!revealedKey) return;
    try {
      await navigator.clipboard.writeText(revealedKey);
      onAnnounce("Private key copied — clipboard will clear in 60s");
      stopTimer();
      let left = 60;
      setClearCountdown(left);
      timerRef.current = window.setInterval(() => {
        left -= 1;
        if (left <= 0) {
          stopTimer();
          setClearCountdown(null);
          void cloakIpc.clearClipboard().catch(() => {
            void navigator.clipboard.writeText("").catch(() => undefined);
          });
        } else {
          setClearCountdown(left);
        }
      }, 1000);
    } catch {
      setError("Could not copy to clipboard.");
    }
  };

  return (
    <Modal
      open={wallet !== null}
      title="Export Private Key"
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
            <button
              type="button"
              disabled={busy}
              onClick={() => void handleReveal()}
              className="cloak-btn-danger inline-flex items-center gap-1.5"
            >
              <Eye aria-hidden="true" className="h-3.5 w-3.5" />
              {busy ? "Unlocking…" : "Reveal Key"}
            </button>
          </div>
        ) : (
          <div className="space-y-3">
            <div
              className="rounded-[8px] p-3"
              style={{ background: "var(--bg-card-subtle)", border: "1px solid var(--border-strong)" }}
            >
              <p className="font-mono-cloak select-all break-all text-[12px]">{revealedKey}</p>
            </div>
            {clearCountdown !== null && (
              <p className="text-[11.5px] tabular-nums" style={{ color: "var(--status-amber)" }}>
                Clipboard auto-clears in {clearCountdown}s.
              </p>
            )}
            <div className="flex justify-end gap-2">
              <button type="button" onClick={() => void handleCopy()} className="cloak-btn-secondary inline-flex items-center gap-1.5">
                <Copy aria-hidden="true" className="h-3.5 w-3.5" />
                Copy Key
              </button>
              <button type="button" onClick={handleClose} className="cloak-btn-primary inline-flex items-center gap-1.5">
                <EyeOff aria-hidden="true" className="h-3.5 w-3.5" />
                Hide
              </button>
            </div>
          </div>
        )}

        {error && (
          <p role="alert" className="text-[12px]" style={{ color: "var(--status-red)" }}>
            {error}
          </p>
        )}
      </div>
    </Modal>
  );
}

// ---------------------------------------------------------------------------
// Rows 72 & 74: zkAPI Deposit, Expiry, Tiers, Withdraw & Send ETH Controls
// ---------------------------------------------------------------------------

export function ZkApiFundsSection({
  ethAddress,
  vmRunning,
  autoWithdraw,
  onStateUpdated,
  onBalancesChanged,
  onShowQr,
  onAnnounce,
}: {
  ethAddress: string | null;
  vmRunning: boolean;
  autoWithdraw: boolean;
  onStateUpdated: (next: AppStateSnapshot) => void;
  onBalancesChanged: () => Promise<unknown>;
  onShowQr: (title: string, address: string, assetHint: string) => void;
  onAnnounce: (msg: string) => void;
}) {
  const [status, setStatus] = useState<ZkApiWalletStatusDto | null>(null);
  const [loading, setLoading] = useState(false);
  const [tiersOpen, setTiersOpen] = useState(false);
  const [depositUsd, setDepositUsd] = useState("10");
  const [depositQuote, setDepositQuote] = useState<Record<string, unknown> | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // Withdraw & Send ETH modals
  const [showWithdraw, setShowWithdraw] = useState(false);
  const [withdrawDest, setWithdrawDest] = useState("");
  const [withdrawFee, setWithdrawFee] = useState<Record<string, unknown> | null>(null);
  const [withdrawQuote, setWithdrawQuote] = useState<Record<string, unknown> | null>(null);

  const [showSendEth, setShowSendEth] = useState(false);
  const [sendDest, setSendDest] = useState("");
  const [sendWei, setSendWei] = useState("");
  const [sendQuote, setSendQuote] = useState<Record<string, unknown> | null>(null);

  const refresh = async () => {
    setLoading(true);
    setError(null);
    try {
      setStatus(await cloakIpc.getZkapiWalletStatus());
    } catch (err) {
      setError(String(err));
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    if (vmRunning) void refresh();
  }, [vmRunning]);

  const parsedMicros = parseUsdToMicro(depositUsd);
  const highDeposit = parsedMicros !== null && parsedMicros > 50_000_000;

  const handleQuoteDeposit = async () => {
    if (!parsedMicros || parsedMicros <= 0) {
      setError("Enter a valid USD amount.");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      setDepositQuote(await cloakIpc.quoteZkapiDeposit(parsedMicros));
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleApproveDeposit = async () => {
    const quoteId = String(depositQuote?.quote_id ?? depositQuote?.quoteId ?? "");
    if (!quoteId) return;
    setBusy(true);
    setError(null);
    try {
      await cloakIpc.approveZkapiDeposit(quoteId);
      setDepositQuote(null);
      await refresh();
      await onBalancesChanged();
      onAnnounce("zkAPI deposit submitted");
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };

  const openWithdraw = async () => {
    setShowWithdraw(true);
    setWithdrawQuote(null);
    setError(null);
    try {
      setWithdrawFee(await cloakIpc.estimateZkapiWithdrawalFee());
    } catch {
      setWithdrawFee(null);
    }
  };

  const handleQuoteWithdraw = async () => {
    if (!status?.noteId) {
      setError("No active zkAPI note to withdraw.");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      setWithdrawQuote(await cloakIpc.quoteZkapiWithdrawal(withdrawDest.trim(), status.noteId));
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleApproveWithdraw = async () => {
    const quoteId = String(withdrawQuote?.quote_id ?? withdrawQuote?.quoteId ?? "");
    if (!quoteId) return;
    setBusy(true);
    setError(null);
    try {
      await cloakIpc.approveZkapiWithdrawal(quoteId);
      setShowWithdraw(false);
      setWithdrawQuote(null);
      await refresh();
      await onBalancesChanged();
      onAnnounce("zkAPI withdrawal submitted");
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleQuoteSendEth = async () => {
    setBusy(true);
    setError(null);
    try {
      setSendQuote(await cloakIpc.quoteZkapiSendEth(sendDest.trim(), sendWei.trim()));
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleApproveSendEth = async () => {
    const quoteId = String(sendQuote?.quote_id ?? sendQuote?.quoteId ?? "");
    if (!quoteId) return;
    setBusy(true);
    setError(null);
    try {
      await cloakIpc.approveZkapiSendEth(quoteId);
      setShowSendEth(false);
      setSendQuote(null);
      await refresh();
      await onBalancesChanged();
      onAnnounce("zkAPI ETH transfer submitted");
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };

  const toggleAutoWithdraw = async (next: boolean) => {
    try {
      const snap = await cloakIpc.setZkapiAutoWithdraw(next);
      onStateUpdated(snap);
      onAnnounce(next ? "Auto-withdraw enabled (3 days before expiry)" : "Auto-withdraw turned off");
    } catch (err) {
      setError(String(err));
    }
  };

  return (
    <div
      className="rounded-[8px] p-3.5 space-y-3"
      style={{ background: "var(--bg-card-subtle)", border: "1px solid var(--border-hairline)" }}
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <p className="text-[13px] font-semibold">zkAPI Deposit &amp; Expiry</p>
          {status?.hasNote && (
            <StatusPill tone={status.expiryBand === "due" ? "red" : status.expiryBand === "near" ? "amber" : "green"}>
              {status.daysUntilExpiry !== null
                ? status.daysUntilExpiry <= 0
                  ? "Expired"
                  : `${status.daysUntilExpiry}d left`
                : "Active note"}
            </StatusPill>
          )}
        </div>
        <div className="flex items-center gap-1.5">
          {ethAddress && (
            <button
              type="button"
              onClick={() => onShowQr("zkAPI Ethereum Address", ethAddress, "Ethereum Mainnet ETH")}
              className="cloak-btn-secondary inline-flex items-center gap-1"
            >
              <QrCode aria-hidden="true" className="h-3.5 w-3.5" />
              QR
            </button>
          )}
          <button
            type="button"
            disabled={loading || !vmRunning}
            onClick={() => void refresh()}
            className="cloak-btn-secondary inline-flex items-center gap-1"
          >
            <RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${loading ? "animate-spin" : ""}`} />
            Refresh
          </button>
        </div>
      </div>

      {ethAddress && (
        <div className="space-y-1">
          <p className="text-[11.5px] font-medium" style={{ color: "var(--text-secondary)" }}>
            Step 1 — Funding address (Ethereum Mainnet ETH)
          </p>
          <p className="font-mono-cloak text-[11.5px] break-all" style={{ color: "var(--text-primary)" }}>
            {ethAddress}
          </p>
        </div>
      )}

      {/* Step 2: Deposit presets + custom */}
      <div className="space-y-2">
        <p className="text-[11.5px] font-medium" style={{ color: "var(--text-secondary)" }}>
          Step 2 — Convert ETH into a private zkAPI deposit
        </p>
        <div className="flex flex-wrap items-center gap-1.5">
          {["5", "10", "20"].map((amt) => (
            <button
              key={amt}
              type="button"
              onClick={() => {
                setDepositUsd(amt);
                setDepositQuote(null);
              }}
              className="cloak-btn-secondary px-2.5 py-1 text-[12px]"
              style={depositUsd === amt ? { borderColor: "var(--cta-bg)" } : undefined}
            >
              ${amt}
            </button>
          ))}
          <input
            type="text"
            inputMode="decimal"
            value={depositUsd}
            onChange={(e) => {
              setDepositUsd(e.target.value);
              setDepositQuote(null);
            }}
            aria-label="zkAPI deposit amount in USD"
            placeholder="Custom USD"
            className="cloak-input font-mono-cloak w-[110px]"
          />
          <button
            type="button"
            disabled={busy || !vmRunning}
            onClick={() => void handleQuoteDeposit()}
            className="cloak-btn-primary"
          >
            {busy ? "Quoting…" : "Get Quote"}
          </button>
        </div>
        {highDeposit && (
          <p className="text-[11.5px]" style={{ color: "var(--status-amber)" }}>
            Beta guidance: keep single deposits at $50 or less.
          </p>
        )}
        {depositQuote && (
          <div
            className="rounded-[7px] p-2.5 space-y-2 text-[12px]"
            style={{ background: "var(--bg-card)", border: "1px solid var(--border-strong)" }}
          >
            <p className="font-medium">
              Quote ready (valid ~30s): {String(depositQuote.amount_eth ?? depositQuote.amountEth ?? "ETH")} · Fee {String(depositQuote.fee_eth ?? depositQuote.feeEth ?? "estimated")}
            </p>
            <div className="flex gap-2">
              <button type="button" disabled={busy} onClick={() => void handleApproveDeposit()} className="cloak-btn-primary">
                Approve Deposit
              </button>
              <button type="button" disabled={busy} onClick={() => setDepositQuote(null)} className="cloak-btn-secondary">
                Cancel
              </button>
            </div>
          </div>
        )}
      </div>

      {/* Expiry + Auto-withdraw + Withdraw / Send ETH actions */}
      <div
        className="flex flex-wrap items-center justify-between gap-2 pt-2.5"
        style={{ borderTop: "1px solid var(--border-hairline)" }}
      >
        <div>
          <p className="text-[12.5px] font-medium">Auto-withdraw 3 days before expiry</p>
          <p className="text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
            {status?.activeReminders.length
              ? `Reminders active: ${status.activeReminders.join(", ")}`
              : "Protects unspent deposit before a note expires."}
          </p>
        </div>
        <Switch
          label="Auto-withdraw 3 days before expiry"
          checked={autoWithdraw}
          onChange={(v) => void toggleAutoWithdraw(v)}
        />
      </div>

      <div className="flex flex-wrap items-center gap-2">
        <button
          type="button"
          disabled={!vmRunning || !status?.hasNote}
          onClick={() => void openWithdraw()}
          className="cloak-btn-secondary"
        >
          Withdraw Deposit…
        </button>
        <button
          type="button"
          disabled={!vmRunning}
          onClick={() => {
            setSendQuote(null);
            setError(null);
            setShowSendEth(true);
          }}
          className="cloak-btn-secondary"
        >
          Send ETH…
        </button>
      </div>

      <Disclosure
        title="Deposit & Model Tiers"
        subtitle="Estimated prompts per tier"
        open={tiersOpen}
        onToggle={() => setTiersOpen((v) => !v)}
      >
        <div className="overflow-x-auto">
          <table className="w-full text-left text-[11.5px] tabular-nums">
            <thead>
              <tr style={{ color: "var(--text-muted)" }}>
                <th className="py-1 pr-3 font-medium">Deposit</th>
                <th className="py-1 pr-3 font-medium">Estimate</th>
                <th className="py-1 pr-3 font-medium">Models</th>
                <th className="py-1 font-medium">Notes</th>
              </tr>
            </thead>
            <tbody className="divide-y" style={{ borderColor: "var(--border-hairline)" }}>
              {DEPOSIT_TIERS.map((row) => (
                <tr key={row.deposit} style={{ borderColor: "var(--border-hairline)" }}>
                  <td className="py-1.5 pr-3 font-medium">{row.deposit}</td>
                  <td className="py-1.5 pr-3">{row.estimate}</td>
                  <td className="py-1.5 pr-3">{row.models}</td>
                  <td className="py-1.5" style={{ color: "var(--text-secondary)" }}>{row.note}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </Disclosure>

      {error && (
        <p role="alert" className="text-[12px]" style={{ color: "var(--status-red)" }}>
          {error}
        </p>
      )}

      {/* Withdraw Modal */}
      <Modal
        open={showWithdraw}
        title="Withdraw zkAPI Deposit"
        subtitle="Returns unspent ETH from your active zkAPI note to any 0x address."
        onClose={() => setShowWithdraw(false)}
        maxWidth="max-w-md"
      >
        <div className="space-y-3 pt-3">
          {withdrawFee && (
            <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
              Estimated network fee: {String(withdrawFee.fee_eth ?? withdrawFee.fee_wei ?? "calculated at quote")}
            </p>
          )}
          <div className="space-y-1">
            <label htmlFor="zkapi-wd-dest" className="text-[12.5px] font-medium block">
              Destination address (0x…)
            </label>
            <input
              id="zkapi-wd-dest"
              type="text"
              value={withdrawDest}
              onChange={(e) => {
                setWithdrawDest(e.target.value);
                setWithdrawQuote(null);
              }}
              placeholder="0x…"
              className="cloak-input font-mono-cloak w-full"
            />
          </div>
          {withdrawQuote && (
            <div
              className="rounded-[7px] p-2.5 text-[12px] space-y-2"
              style={{ background: "var(--bg-card-subtle)", border: "1px solid var(--border-strong)" }}
            >
              <p>Quote ready for note #{status?.noteId}. Confirm withdrawal to {withdrawDest.trim()}?</p>
              <button type="button" disabled={busy} onClick={() => void handleApproveWithdraw()} className="cloak-btn-primary">
                Approve Withdrawal
              </button>
            </div>
          )}
          <div className="flex justify-end gap-2">
            <button type="button" onClick={() => setShowWithdraw(false)} className="cloak-btn-secondary">
              Cancel
            </button>
            <button
              type="button"
              disabled={busy || !withdrawDest.trim()}
              onClick={() => void handleQuoteWithdraw()}
              className="cloak-btn-primary"
            >
              Get Quote
            </button>
          </div>
        </div>
      </Modal>

      {/* Send ETH Modal */}
      <Modal
        open={showSendEth}
        title="Send zkAPI Funding ETH"
        subtitle="Transfers un-deposited ETH out of your zkAPI funding wallet."
        onClose={() => setShowSendEth(false)}
        maxWidth="max-w-md"
      >
        <div className="space-y-3 pt-3">
          <div className="space-y-1">
            <label htmlFor="zkapi-send-dest" className="text-[12.5px] font-medium block">
              Recipient (0x…)
            </label>
            <input
              id="zkapi-send-dest"
              type="text"
              value={sendDest}
              onChange={(e) => {
                setSendDest(e.target.value);
                setSendQuote(null);
              }}
              placeholder="0x…"
              className="cloak-input font-mono-cloak w-full"
            />
          </div>
          <div className="space-y-1">
            <label htmlFor="zkapi-send-wei" className="text-[12.5px] font-medium block">
              Amount (wei)
            </label>
            <input
              id="zkapi-send-wei"
              type="text"
              value={sendWei}
              onChange={(e) => {
                setSendWei(e.target.value);
                setSendQuote(null);
              }}
              placeholder="e.g. 5000000000000000"
              className="cloak-input font-mono-cloak w-full"
            />
          </div>
          {sendQuote && (
            <div
              className="rounded-[7px] p-2.5 text-[12px] space-y-2"
              style={{ background: "var(--bg-card-subtle)", border: "1px solid var(--border-strong)" }}
            >
              <p>Quote ready. Confirm transfer?</p>
              <button type="button" disabled={busy} onClick={() => void handleApproveSendEth()} className="cloak-btn-primary">
                Approve Send
              </button>
            </div>
          )}
          <div className="flex justify-end gap-2">
            <button type="button" onClick={() => setShowSendEth(false)} className="cloak-btn-secondary">
              Cancel
            </button>
            <button
              type="button"
              disabled={busy || !sendDest.trim() || !sendWei.trim()}
              onClick={() => void handleQuoteSendEth()}
              className="cloak-btn-primary"
            >
              Get Quote
            </button>
          </div>
        </div>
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
      className={`text-[12px] leading-4 ${lines === 3 ? "min-h-12" : "min-h-8"}`}
      style={{ color: note ? NOTE_COLOR[note.tone] : undefined }}
    >
      {note?.text}
    </p>
  );
}

/** What a failed wallet action says, without the kind of error in front. */
export function fundsErrorText(err: unknown): string {
  return (err instanceof Error ? err.message : String(err)).replace(
    /^(Invalid input|Not found|Blocked by security profile|Runtime error|Vault \/ credential error): /,
    ""
  );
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
  onRefresh,
  onAnnounce,
  onClose,
}: {
  open: boolean;
  credit: VeniceCreditBalanceDto | null;
  onRefresh: () => Promise<VeniceCreditBalanceDto | null>;
  onAnnounce: (msg: string) => void;
  onClose: () => void;
}) {
  const [amountUsd, setAmountUsd] = useState("5");
  const [note, setNote] = useState<Note | null>(null);
  const [confirming, setConfirming] = useState<Confirmation | null>(null);
  const [sent, setSent] = useState<SentTopUp | null>(null);

  const least = credit?.topUpLeastMicroUsd ?? null;
  const funds = credit?.walletBaseUsdcMicro ?? null;

  const topUp = async (micros: number) => {
    const before: SentTopUp = {
      amountMicroUsd: micros,
      beforeUsdcMicro: funds,
      beforeCreditUsd: credit?.walletCreditUsd ?? null,
    };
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
    }
  };

  const prepareTopUp = () => {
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
    const next = await onRefresh();
    if (!sent || next?.walletBaseUsdcMicro == null || next.walletCreditUsd === null) return;
    if (topUpSettled(sent, next.walletBaseUsdcMicro, next.walletCreditUsd)) {
      setSent(null);
      setNote({
        tone: "ok",
        text: `Earlier ${dollarsToCents(sent.amountMicroUsd / 1_000_000)} top-up settled. Balances updated.`,
      });
    } else {
      setNote({
        tone: "warn",
        text: "Balances haven't changed yet. Your signed transfer may still settle on Base. Check again before trying again.",
      });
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

          <NoteLine note={note} lines={3} />

          <div className="flex justify-end gap-2">
            {sent && (
              <button type="button" onClick={() => void verifyBalances()} className="cloak-btn-secondary">
                Verify Balances
              </button>
            )}
            <button type="button" onClick={onClose} className="cloak-btn-secondary">
              Close
            </button>
            <button type="button" onClick={prepareTopUp} className="cloak-btn-primary">
              Top Up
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

/** A Circle Gateway bridge started in this session (the Mac keeps its last ten across restarts). */
interface GatewayBridge {
  transferId: string;
  amountMicroUsd: number;
  status: string;
  mintTxHash: string | null;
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
  const [sendRecipient, setSendRecipient] = useState("");
  const [sendAmount, setSendAmount] = useState("1");
  const [depositAmount, setDepositAmount] = useState("5");
  const [bridgeRecipient, setBridgeRecipient] = useState("");
  const [bridgeAmount, setBridgeAmount] = useState("5");
  const [bridges, setBridges] = useState<GatewayBridge[]>([]);
  const [note, setNote] = useState<Note | null>(null);
  const [confirming, setConfirming] = useState<Confirmation | null>(null);

  useEffect(() => {
    if (open && veniceAddress && bridgeRecipient === "") setBridgeRecipient(veniceAddress);
  }, [open, veniceAddress, bridgeRecipient]);

  /** Runs one wallet action, says how it ended, and reads balances again after it lands. */
  const run = async (working: string, action: () => Promise<string>) => {
    setNote({ tone: "muted", text: working });
    try {
      const text = await action();
      setNote({ tone: "ok", text });
      onAnnounce(text);
      await onBalancesChanged();
    } catch (err) {
      setNote({ tone: "error", text: fundsErrorText(err) });
    }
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
      const receipt = await cloakIpc.circleGatewayTransfer(recipient, micros, maxFeeMicros);
      const { transferId, mintTxHash, totalFeeUSDC } = receipt;
      if (transferId) {
        const record = { transferId, amountMicroUsd: micros, status: mintTxHash ? "completed" : "forwarding", mintTxHash };
        setBridges((prev) => [record, ...prev.filter((b) => b.transferId !== transferId)].slice(0, 10));
      }
      const ref = mintTxHash ? `Base transaction ${shortHash(mintTxHash)}` : transferId ? `transfer ${shortHash(transferId)}` : "signed";
      const fee = totalFeeUSDC ? `, fee ${totalFeeUSDC} USDC` : "";
      return `Circle Gateway is sending ${amount} USDC from Arc to Base (${ref}${fee}).`;
    });
  };

  const prepareBridge = async () => {
    const micros = parseArcUsd(bridgeAmount);
    if (!micros) return setNote({ tone: "error", text: BAD_AMOUNT });
    const recipient = bridgeRecipient.trim();
    if (!isArcAddress(recipient)) return setNote({ tone: "error", text: BAD_ADDRESS });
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
    }
  };

  const checkStatus = (transferId: string) =>
    void run("Checking…", async () => {
      const live = await cloakIpc.circleGatewayStatus(transferId);
      setBridges((prev) =>
        prev.map((b) =>
          b.transferId === transferId ? { ...b, status: live.status, mintTxHash: live.mintTxHash ?? b.mintTxHash } : b
        )
      );
      const mint = live.mintTxHash ? `. Base transaction ${shortHash(live.mintTxHash)}` : "";
      return `Circle Gateway transfer ${shortHash(transferId)}: ${live.status}${mint}.`;
    });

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
          <div className="grid">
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
                <button type="button" onClick={prepareSend} className="cloak-btn-primary">
                  Send
                </button>
              </div>
            </div>
            <div className={`space-y-3 [grid-area:1/1] ${tab === "bridge" ? "" : "invisible"}`} inert={tab !== "bridge"}>
              <div className="flex items-center justify-between gap-2">
                {amountField("gw-deposit", "Deposit", depositAmount, setDepositAmount)}
                <button type="button" onClick={prepareDeposit} className="cloak-btn-secondary">
                  Deposit
                </button>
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
                {amountField("gw-amount", "Bridge", bridgeAmount, setBridgeAmount)}
                <button type="button" onClick={() => void prepareBridge()} className="cloak-btn-primary">
                  Bridge
                </button>
              </div>
              {bridges.slice(0, 3).map((record) => (
                <div key={record.transferId} className="flex items-center justify-between gap-2 text-[12px]">
                  <div className="min-w-0">
                    <p className="font-medium tabular-nums">
                      Gateway {exactUsd(record.amountMicroUsd)} USDC to Base · {record.status}
                    </p>
                    <p className="font-mono-cloak truncate text-[11px]" style={{ color: "var(--text-muted)" }}>
                      {record.mintTxHash ?? record.transferId}
                    </p>
                  </div>
                  <button type="button" onClick={() => checkStatus(record.transferId)} className="cloak-btn-secondary shrink-0">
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
