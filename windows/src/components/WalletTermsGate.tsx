import { useState } from "react";
import { ShieldCheck } from "lucide-react";
import type { AppStateSnapshot } from "../types/cloak";
import { cloakIpc } from "../lib/ipc";
import { Modal } from "./Controls";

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
      <div
        className="space-y-2.5 rounded-[8px] p-3.5 text-[12.5px] leading-relaxed"
        style={{
          background: "var(--bg-card-subtle)",
          border: "1px solid var(--border-hairline)",
          color: "var(--text-secondary)",
        }}
      >
        <p className="font-semibold" style={{ color: "var(--text-primary)" }}>
          Self-custodial wallets &amp; cloud funds
        </p>
        <ul className="list-disc space-y-1.5 pl-4">
          <li>
            Your wallet keys are created and encrypted strictly on this PC. Regents cannot access, recover, or reverse any on-chain transfer.
          </li>
          <li>
            Keep small beta balances ($5–$20) and export an encrypted <code className="font-mono-cloak">.cloakvault</code> backup before funding.
          </li>
          <li>
            Public blockchain networks (Ethereum, Base, Tempo, and Arc) record transaction metadata publicly on-chain; zkAPI uses unlinkable proofs over Tor.
          </li>
          <li>
            Reading balances or funding sends RPC requests only to the networks allowed by your security profile and Spend Policy.
          </li>
        </ul>
      </div>

      {readOnly ? (
        <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
          {acceptedAt
            ? `Accepted locally on ${new Date(acceptedAt).toLocaleString()}. Signed locally on this PC only — never sent anywhere.`
            : "Signed locally on this PC only — never sent anywhere."}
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
            <span>I understand wallets are self-custodial and accept the Wallet Terms of Service.</span>
          </label>
          <label className="flex items-start gap-2.5 text-[12.5px] cursor-pointer">
            <input
              type="checkbox"
              checked={privacyChecked}
              onChange={(e) => setPrivacyChecked(e.target.checked)}
              className="mt-0.5"
            />
            <span>I accept the Wallet Privacy Policy and understand public chain visibility.</span>
          </label>
          <p className="text-[11.5px]" style={{ color: "var(--text-muted)" }}>
            Signed locally on this PC only — never sent anywhere.
          </p>
        </div>
      )}

      {error && (
        <p role="alert" className="text-[12px]" style={{ color: "var(--status-red)" }}>
          {error}
        </p>
      )}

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
      const next = await cloakIpc.acceptWalletTerms();
      onAccepted(next);
      onAnnounce("Wallet terms saved locally");
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <section aria-labelledby="wallet-terms-heading" className="cloak-card p-5 space-y-3">
      <div className="flex items-center gap-2">
        <ShieldCheck aria-hidden="true" className="h-4 w-4" style={{ color: "var(--status-green)" }} />
        <h2 id="wallet-terms-heading" className="text-[15px] font-semibold tracking-tight">
          Before using cloud wallets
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
      subtitle="Self-custodial wallet terms stored locally on this PC."
      onClose={onClose}
      maxWidth="max-w-lg"
    >
      <div className="pt-3">
        <WalletTermsBody readOnly acceptedAt={acceptedAt} onCancel={onClose} />
      </div>
    </Modal>
  );
}
