import { useEffect, useMemo, useRef, useState } from "react";
import { AlertTriangle, Check, Copy, Eye, EyeOff, QrCode, RefreshCw } from "lucide-react";
import {
  VAULT_WALLET_KIND_META,
  formatMicroUsd,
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
  onBalancesChanged: () => Promise<void>;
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

export function VeniceTopUpModal({
  open,
  credit,
  onRefresh,
  onAnnounce,
  onClose,
}: {
  open: boolean;
  credit: VeniceCreditBalanceDto | null;
  onRefresh: () => Promise<void>;
  onAnnounce: (msg: string) => void;
  onClose: () => void;
}) {
  const [amountUsd, setAmountUsd] = useState("5");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const handleTopUp = async () => {
    const micros = parseUsdToMicro(amountUsd);
    if (!micros || micros <= 0) {
      setError("Enter a valid USD amount.");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const receipt = await cloakIpc.topUpVeniceCredit(micros);
      await onRefresh();
      onAnnounce(
        `Topped up Venice by ${formatMicroUsd(receipt.amountMicroUsd)}${
          receipt.newBalanceUsd !== null ? ` · New credit $${receipt.newBalanceUsd.toFixed(2)}` : ""
        }`
      );
      onClose();
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal
      open={open}
      title="Top Up Venice"
      subtitle="Pays from your Base USDC wallet using a gasless x402 permit ($0 Base ETH)."
      onClose={onClose}
      maxWidth="max-w-md"
    >
      <div className="space-y-4 pt-3">
        {credit && (
          <div
            className="grid gap-2 sm:grid-cols-2 rounded-[8px] p-3 text-[12px] tabular-nums"
            style={{ background: "var(--bg-card-subtle)", border: "1px solid var(--border-hairline)" }}
          >
            <div>
              <p style={{ color: "var(--text-muted)" }}>Venice Credit</p>
              <p className="font-semibold">
                {credit.walletCreditUsd !== null ? `$${credit.walletCreditUsd.toFixed(2)}` : "—"}
              </p>
            </div>
            <div>
              <p style={{ color: "var(--text-muted)" }}>Base Wallet USDC</p>
              <p className="font-semibold">
                {credit.walletBaseUsdcMicro !== null ? formatMicroUsd(credit.walletBaseUsdcMicro) : "—"}
              </p>
            </div>
          </div>
        )}

        <div className="flex flex-wrap items-center gap-2">
          {["5", "10", "20"].map((amt) => (
            <button
              key={amt}
              type="button"
              onClick={() => setAmountUsd(amt)}
              className="cloak-btn-secondary"
              style={amountUsd === amt ? { borderColor: "var(--cta-bg)" } : undefined}
            >
              ${amt}
            </button>
          ))}
          <input
            type="text"
            inputMode="decimal"
            value={amountUsd}
            onChange={(e) => setAmountUsd(e.target.value)}
            aria-label="Venice top-up amount in USD"
            className="cloak-input font-mono-cloak w-[120px]"
          />
        </div>

        {error && (
          <p role="alert" className="text-[12px]" style={{ color: "var(--status-red)" }}>
            {error}
          </p>
        )}

        <div className="flex justify-end gap-2">
          <button type="button" disabled={busy} onClick={onClose} className="cloak-btn-secondary">
            Cancel
          </button>
          <button type="button" disabled={busy} onClick={() => void handleTopUp()} className="cloak-btn-primary">
            {busy ? "Signing…" : `Top Up $${amountUsd || "0"}`}
          </button>
        </div>
      </div>
    </Modal>
  );
}

// ---------------------------------------------------------------------------
// Rows 81 & 82: Arc Send USDC & Circle Gateway Modal
// ---------------------------------------------------------------------------

export function ArcTransfersModal({
  open,
  onBalancesChanged,
  onAnnounce,
  onClose,
}: {
  open: boolean;
  onBalancesChanged: () => Promise<void>;
  onAnnounce: (msg: string) => void;
  onClose: () => void;
}) {
  const [tab, setTab] = useState<"send" | "gateway">("send");
  const [recipient, setRecipient] = useState("");
  const [amountUsd, setAmountUsd] = useState("5");
  const [sourceDomain, setSourceDomain] = useState("6"); // Base
  const [destDomain, setDestDomain] = useState("26"); // Arc
  const [estimateText, setEstimateText] = useState<string | null>(null);
  const [transferId, setTransferId] = useState<string | null>(null);
  const [statusText, setStatusText] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const handleSendArc = async () => {
    const micros = parseUsdToMicro(amountUsd);
    if (!micros || micros <= 0) {
      setError("Enter a valid USDC amount.");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const res = await cloakIpc.sendArcUsdc(recipient.trim(), micros);
      await onBalancesChanged();
      onAnnounce(`Sent ${formatMicroUsd(res.amountMicroUsd)} Arc USDC (tx ${res.txHash.slice(0, 10)}…)`);
      onClose();
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleGatewayEstimate = async () => {
    const micros = parseUsdToMicro(amountUsd);
    if (!micros || micros <= 0) {
      setError("Enter a valid USDC amount.");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const est = await cloakIpc.circleGatewayEstimate({
        sourceDomain: Number(sourceDomain),
        destinationDomain: Number(destDomain),
        recipient: recipient.trim(),
        amountMicroUsd: micros,
        maxFeeMicroUsd: 500_000,
        enableForwarder: true,
      });
      setEstimateText(
        est.feeMicroUsd !== null
          ? `Estimated fee: ${formatMicroUsd(est.feeMicroUsd)}`
          : "Estimate received from Circle Gateway."
      );
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleGatewayTransfer = async () => {
    const micros = parseUsdToMicro(amountUsd);
    if (!micros || micros <= 0) {
      setError("Enter a valid USDC amount.");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const res = await cloakIpc.circleGatewayTransfer({
        sourceDomain: Number(sourceDomain),
        destinationDomain: Number(destDomain),
        recipient: recipient.trim(),
        amountMicroUsd: micros,
        maxFeeMicroUsd: 500_000,
        enableForwarder: true,
        executeMint: true,
      });
      setTransferId(res.transferId);
      setStatusText(`Status: ${res.status}${res.mintTxHash ? ` · tx ${res.mintTxHash.slice(0, 10)}…` : ""}`);
      await onBalancesChanged();
      onAnnounce(`Circle Gateway transfer ${res.status}`);
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleCheckStatus = async () => {
    if (!transferId) return;
    setBusy(true);
    try {
      const res = await cloakIpc.circleGatewayStatus(transferId);
      setStatusText(`Status: ${res.status}`);
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal
      open={open}
      title="Arc USDC & Circle Gateway"
      subtitle="Arc is a public ledger — transfers are visible on-chain."
      onClose={onClose}
      maxWidth="max-w-lg"
    >
      <div className="space-y-4 pt-3">
        <SegmentedControl<"send" | "gateway">
          ariaLabel="Arc transfer mode"
          value={tab}
          onChange={(next) => {
            setTab(next);
            setError(null);
          }}
          options={[
            { value: "send", label: "Send Arc USDC" },
            { value: "gateway", label: "Circle Gateway" },
          ]}
        />

        <div className="space-y-3">
          <div className="space-y-1">
            <label htmlFor="arc-recipient" className="text-[12.5px] font-medium block">
              Recipient (0x…)
            </label>
            <input
              id="arc-recipient"
              type="text"
              value={recipient}
              onChange={(e) => setRecipient(e.target.value)}
              placeholder="0x…"
              className="cloak-input font-mono-cloak w-full"
            />
          </div>
          <div className="space-y-1">
            <label htmlFor="arc-amount" className="text-[12.5px] font-medium block">
              Amount (USDC)
            </label>
            <input
              id="arc-amount"
              type="text"
              inputMode="decimal"
              value={amountUsd}
              onChange={(e) => setAmountUsd(e.target.value)}
              className="cloak-input font-mono-cloak w-full"
            />
          </div>

          {tab === "gateway" && (
            <div className="grid gap-2.5 sm:grid-cols-2">
              <div className="space-y-1">
                <label htmlFor="gw-src" className="text-[12px] font-medium block">
                  Source Domain
                </label>
                <select
                  id="gw-src"
                  value={sourceDomain}
                  onChange={(e) => setSourceDomain(e.target.value)}
                  className="cloak-input w-full"
                >
                  <option value="0">Ethereum (0)</option>
                  <option value="6">Base (6)</option>
                  <option value="26">Arc (26)</option>
                </select>
              </div>
              <div className="space-y-1">
                <label htmlFor="gw-dst" className="text-[12px] font-medium block">
                  Destination Domain
                </label>
                <select
                  id="gw-dst"
                  value={destDomain}
                  onChange={(e) => setDestDomain(e.target.value)}
                  className="cloak-input w-full"
                >
                  <option value="26">Arc (26)</option>
                  <option value="6">Base (6)</option>
                  <option value="0">Ethereum (0)</option>
                </select>
              </div>
            </div>
          )}

          {estimateText && (
            <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
              {estimateText}
            </p>
          )}
          {statusText && (
            <div className="flex items-center justify-between gap-2 text-[12px]">
              <span style={{ color: "var(--status-green)" }}>{statusText}</span>
              {transferId && (
                <button type="button" disabled={busy} onClick={() => void handleCheckStatus()} className="cloak-btn-secondary">
                  Refresh Status
                </button>
              )}
            </div>
          )}
          {error && (
            <p role="alert" className="text-[12px]" style={{ color: "var(--status-red)" }}>
              {error}
            </p>
          )}
        </div>

        <div className="flex justify-end gap-2">
          <button type="button" disabled={busy} onClick={onClose} className="cloak-btn-secondary">
            Cancel
          </button>
          {tab === "send" ? (
            <button
              type="button"
              disabled={busy || !recipient.trim()}
              onClick={() => void handleSendArc()}
              className="cloak-btn-primary"
            >
              {busy ? "Sending…" : "Send USDC"}
            </button>
          ) : (
            <>
              <button
                type="button"
                disabled={busy || !recipient.trim()}
                onClick={() => void handleGatewayEstimate()}
                className="cloak-btn-secondary"
              >
                Estimate
              </button>
              <button
                type="button"
                disabled={busy || !recipient.trim()}
                onClick={() => void handleGatewayTransfer()}
                className="cloak-btn-primary"
              >
                {busy ? "Transferring…" : "Transfer"}
              </button>
            </>
          )}
        </div>
      </div>
    </Modal>
  );
}
