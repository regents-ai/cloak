import { useState } from "react";
import { ShieldCheck } from "lucide-react";
import type { AppStateSnapshot } from "../types/cloak";
import { errText } from "../lib/format";
import { cloakIpc } from "../lib/ipc";
import { Modal } from "./Controls";

/** The Mac's `WalletTermsGateView` terms, with this PC in place of this Mac. */
const TERMS: [string, string][] = [
  [
    "Beta software (\"as is\"):",
    "Regents Cloak is open-source beta software offered by Regents Labs without warranties or guarantees of any kind.",
  ],
  [
    "Funds are not guaranteed:",
    "Regents Labs never custodies your keys, cannot recover lost keys or deposits, and does not guarantee the safety or availability of any funds you transfer.",
  ],
  [
    "Blockchains are not always safe:",
    "Public blockchains, smart contracts, payment channels, RPC nodes, and bridges carry inherent technical and financial risks, including bugs, exploits, failed transactions, or permanent loss of funds.",
  ],
  [
    "Unaudited contracts & bridging:",
    "Neither Cloak's wallet integrations nor the underlying third-party smart contracts and bridges (Tempo / MPP, Base / x402 / USDC, Ethereum L1 / zkAPI, Arc / Circle Gateway & CCTP V2) have been audited by Regents Labs.",
  ],
  [
    "Self-custody & limits:",
    "Keys stay strictly on this PC. Keep balances small ($5–$20), withdraw or back up before wiping or switching PCs, and note the 30-day protocol limit on untouched zkAPI deposits.",
  ],
];

const PRIVACY: [string, string][] = [
  [
    "Zero data sent to Regents Labs (local storage only):",
    "Regents Labs has no servers in your chat or payment path and never collects, logs, stores, or sells your prompts, chats, wallet addresses, private keys, IP address, or telemetry. Cloak stores your saved chats (encrypted), settings, local spend receipts, and self-custodial wallet keys (encrypted for your Windows account) exclusively on this PC.",
  ],
  [
    "Third-party integrations:",
    "External services Cloak connects to (Boundless, Venice AI, NEAR AI Cloud, zkAPI, Tempo, Base, Ethereum, and Arc RPCs, Circle Gateway/IRIS, and Hugging Face model hosts) are chosen to avoid storing or sharing data where possible, but they are independent third parties outside Regents Labs' control and governed by their own terms and privacy policies.",
  ],
  [
    "Tor vs. direct connections:",
    "When Tor is enabled, your IP is masked through Tor relays. When you turn Tor off (direct NEAR or direct Token Inference), the selected provider and RPC see your PC's IP address.",
  ],
  [
    "Opt-in NEAR AI Traces:",
    "Trace export is off by default. If you enable Share NEAR traces and upload exported chats to NEAR AI Gateway / Trace Commons, those chats are shared with that entity under its terms.",
  ],
];

function TermsSection({ title, items }: { title: string; items: [string, string][] }) {
  return (
    <div
      className="space-y-2.5 rounded-[8px] p-3.5 text-[12.5px] leading-relaxed"
      style={{
        background: "var(--bg-card-subtle)",
        border: "1px solid var(--border-hairline)",
        color: "var(--text-secondary)",
      }}
    >
      <p className="font-semibold" style={{ color: "var(--text-primary)" }}>
        {title}
      </p>
      <ul className="list-disc space-y-1.5 pl-4">
        {items.map(([lead, text]) => (
          <li key={lead}>
            <strong className="font-semibold" style={{ color: "var(--text-primary)" }}>
              {lead}
            </strong>{" "}
            {text}
          </li>
        ))}
      </ul>
    </div>
  );
}

interface WalletTermsBodyProps {
  readOnly?: boolean;
  acceptedAt?: string | null;
  busy?: boolean;
  error?: string | null;
  onAccept?: () => void;
  onCancel?: () => void;
}

function WalletTermsBody({
  readOnly = false,
  acceptedAt,
  busy = false,
  error = null,
  onAccept,
  onCancel,
}: WalletTermsBodyProps) {
  const [tosChecked, setTosChecked] = useState(readOnly);
  const [privacyChecked, setPrivacyChecked] = useState(readOnly);

  return (
    <div className="space-y-4">
      <TermsSection title="Terms" items={TERMS} />
      <TermsSection title="Privacy" items={PRIVACY} />

      {readOnly ? (
        <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
          {acceptedAt
            ? `Signed on this PC on ${new Date(acceptedAt).toLocaleString()}. Never sent anywhere.`
            : "Signed on this PC only. Never sent anywhere."}
        </p>
      ) : (
        <div className="space-y-2.5">
          <label className="flex items-start gap-2.5 text-[12.5px] cursor-pointer">
            <input
              type="checkbox"
              checked={tosChecked}
              onChange={(e) => setTosChecked(e.target.checked)}
              className="mt-0.5"
            />
            <span>
              I accept the Beta Terms of Service and understand that funds are not guaranteed and smart contracts/bridges have not been audited by Regents Labs.
            </span>
          </label>
          <label className="flex items-start gap-2.5 text-[12.5px] cursor-pointer">
            <input
              type="checkbox"
              checked={privacyChecked}
              onChange={(e) => setPrivacyChecked(e.target.checked)}
              className="mt-0.5"
            />
            <span>
              I have read the Privacy Policy, including third-party integration boundaries and opt-in NEAR AI Traces sharing.
            </span>
          </label>
          <p className="text-[11.5px]" style={{ color: "var(--text-muted)" }}>
            Signed on this PC only. Never sent anywhere.
          </p>
        </div>
      )}

      <p role="alert" className="min-h-[18px] text-[12px]" style={{ color: "var(--status-red)" }}>
        {error}
      </p>

      <div className="flex justify-end gap-2 pt-1">
        {readOnly ? (
          <button type="button" onClick={onCancel} className="cloak-btn-primary">
            Done
          </button>
        ) : (
          <>
            {onCancel && (
              <button type="button" disabled={busy} onClick={onCancel} className="cloak-btn-secondary">
                Cancel
              </button>
            )}
            <button
              type="button"
              disabled={busy || !tosChecked || !privacyChecked}
              onClick={onAccept}
              className="cloak-btn-primary"
            >
              {busy ? "Saving…" : "Sign & Continue"}
            </button>
          </>
        )}
      </div>
    </div>
  );
}

/** Inline gate card blocking balances, wallets, and funding until local Wallet Terms are accepted (`WalletTermsGate.swift`, row 69). */
export function WalletTermsGateCard({
  onAccepted,
  onAnnounce,
}: {
  onAccepted: (next: AppStateSnapshot) => void;
  onAnnounce: (msg: string) => void;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const handleAccept = async () => {
    setBusy(true);
    setError(null);
    try {
      const next = await cloakIpc.updateSettings({ acceptWalletTerms: true });
      onAccepted(next);
      onAnnounce("Wallet terms saved locally");
    } catch (err) {
      setError(errText(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <section aria-labelledby="wallet-terms-heading" className="cloak-card p-5 space-y-3">
      <div className="flex items-center gap-2">
        <ShieldCheck aria-hidden="true" className="h-4 w-4" style={{ color: "var(--status-green)" }} />
        <h2 id="wallet-terms-heading" className="text-[15px] font-semibold tracking-tight">
          Wallet Terms
        </h2>
      </div>
      <WalletTermsBody busy={busy} error={error} onAccept={() => void handleAccept()} />
    </section>
  );
}

/** Read-only Terms & Privacy dialog opened from Private Cloud after acceptance. */
export function WalletTermsModal({
  open,
  acceptedAt,
  onClose,
}: {
  open: boolean;
  acceptedAt: string | null;
  onClose: () => void;
}) {
  return (
    <Modal
      open={open}
      title="Terms & Privacy"
      subtitle="Self-custody wallet terms, kept on this PC."
      onClose={onClose}
      maxWidth="max-w-lg"
    >
      <div className="pt-3">
        <WalletTermsBody readOnly acceptedAt={acceptedAt} onCancel={onClose} />
      </div>
    </Modal>
  );
}
