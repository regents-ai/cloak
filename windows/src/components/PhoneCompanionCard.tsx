import { useCallback, useEffect, useMemo, useState } from "react";
import {
  Check,
  Copy,
  KeyRound,
  QrCode,
  RefreshCw,
  ShieldCheck,
  Smartphone,
  Trash2,
  Unlink,
  Wifi,
} from "lucide-react";
import { Modal, StatusPill } from "./Controls";
import { cloakIpc } from "../lib/ipc";
import { encodeQrCode, qrMatrixToSvgPath } from "../lib/qrCode";
import type {
  PhoneCompanionStatusDto,
  PhonePairingInviteDto,
} from "../types/cloak";
import { type CloakPlatform, deviceNoun } from "../lib/platform";

interface PhoneCompanionCardProps {
  platform: CloakPlatform;
  onAnnounce: (msg: string) => void;
}

function formatCountdown(expiresAtIso: string, nowMs: number): { text: string; expired: boolean } {
  const target = Date.parse(expiresAtIso);
  if (Number.isNaN(target)) return { text: "5:00", expired: false };
  const diffSec = Math.max(0, Math.floor((target - nowMs) / 1000));
  const mins = Math.floor(diffSec / 60);
  const secs = diffSec % 60;
  return {
    text: `${mins}:${String(secs).padStart(2, "0")}`,
    expired: diffSec === 0,
  };
}

function CompanionQrSvg({ value }: { value: string }) {
  const rendered = useMemo(() => {
    try {
      const matrix = encodeQrCode(value);
      return qrMatrixToSvgPath(matrix, 4);
    } catch {
      return null;
    }
  }, [value]);

  if (!rendered) {
    return (
      <div
        className="flex h-[204px] w-[204px] items-center justify-center rounded-[10px] bg-white p-3 text-center text-[12px] text-neutral-600"
        role="img"
        aria-label="QR code unavailable; copy the pairing link below"
      >
        Copy the pairing link below to paste into Regents Mobile.
      </div>
    );
  }

  return (
    <div
      className="inline-flex items-center justify-center rounded-[10px] bg-white p-3 shadow-xs"
      style={{ border: "1px solid rgba(0, 0, 0, 0.08)" }}
    >
      <svg
        width={196}
        height={196}
        viewBox={`0 0 ${rendered.viewBoxSize} ${rendered.viewBoxSize}`}
        shapeRendering="crispEdges"
        role="img"
        aria-label="QR code to pair Regents Mobile on iPhone with this Cloak companion"
      >
        <rect width={rendered.viewBoxSize} height={rendered.viewBoxSize} fill="#ffffff" />
        <path d={rendered.pathData} fill="#111111" />
      </svg>
    </div>
  );
}

export function PhoneCompanionCard({ platform, onAnnounce }: PhoneCompanionCardProps) {
  const [status, setStatus] = useState<PhoneCompanionStatusDto | null>(null);
  const [pairModalOpen, setPairModalOpen] = useState(false);
  const [tailscaleInput, setTailscaleInput] = useState("");
  const [invite, setInvite] = useState<PhonePairingInviteDto | null>(null);
  const [busy, setBusy] = useState(false);
  const [copiedLink, setCopiedLink] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [modalError, setModalError] = useState<string | null>(null);
  const [confirmDisconnect, setConfirmDisconnect] = useState(false);

  const [guardianModalOpen, setGuardianModalOpen] = useState(false);
  const [guardianPassphrase, setGuardianPassphrase] = useState("");
  const [guardianConfirm, setGuardianConfirm] = useState("");
  const [guardianError, setGuardianError] = useState<string | null>(null);
  const [guardianBusy, setGuardianBusy] = useState(false);
  const [nowMs, setNowMs] = useState(() => Date.now());

  const loadStatus = useCallback(async () => {
    try {
      const next = await cloakIpc.getPhoneCompanionStatus();
      setStatus(next);
      setTailscaleInput((prev) => (prev ? prev : (next.savedTailscaleOrigin ?? "")));
      if (!next.inviting && !next.pendingDeviceName) {
        setInvite(null);
      }
    } catch {
      // Keep last known local companion status.
    }
  }, []);

  useEffect(() => {
    void loadStatus();
    let unlisten: (() => void) | undefined;
    void cloakIpc.onPhoneCompanionUpdated(() => {
      void loadStatus();
    }).then((fn) => {
      unlisten = fn;
    });
    return () => {
      unlisten?.();
    };
  }, [loadStatus]);

  // Poll while the pairing modal is open or an iPhone approval is pending so the
  // pending device prompt appears immediately after scanning.
  useEffect(() => {
    if (!pairModalOpen && !status?.pendingDeviceName && !status?.inviting) return;
    const timer = window.setInterval(() => {
      setNowMs(Date.now());
      void loadStatus();
    }, 2000);
    return () => window.clearInterval(timer);
  }, [pairModalOpen, status?.pendingDeviceName, status?.inviting, loadStatus]);

  const handleCreateInvite = async () => {
    setBusy(true);
    setModalError(null);
    setError(null);
    try {
      const created = await cloakIpc.createPhonePairingInvite(tailscaleInput.trim() || null);
      setInvite(created);
      setNowMs(Date.now());
      await loadStatus();
    } catch (err) {
      setModalError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleApprove = async (requestId: string) => {
    setBusy(true);
    setError(null);
    setModalError(null);
    try {
      const next = await cloakIpc.approvePhonePairing(requestId);
      setStatus(next);
      setInvite(null);
      setPairModalOpen(false);
      onAnnounce(`Paired ${next.pairedDeviceName ?? "iPhone"} as Cloak Companion.`);
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      setError(msg);
      setModalError(msg);
    } finally {
      setBusy(false);
    }
  };

  const handleRevoke = async () => {
    setBusy(true);
    setError(null);
    setModalError(null);
    try {
      const next = await cloakIpc.revokePhonePairing();
      setStatus(next);
      setInvite(null);
      setConfirmDisconnect(false);
      onAnnounce("Disconnected iPhone companion.");
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleStageGuardian = async () => {
    setGuardianError(null);
    if (guardianPassphrase.trim().length < 12) {
      setGuardianError("Use a recovery passphrase of at least 12 characters.");
      return;
    }
    if (guardianPassphrase !== guardianConfirm) {
      setGuardianError("Passphrases do not match.");
      return;
    }
    setGuardianBusy(true);
    try {
      const next = await cloakIpc.stagePhoneGuardianVault(guardianPassphrase);
      setStatus(next);
      setGuardianPassphrase("");
      setGuardianConfirm("");
      setGuardianModalOpen(false);
      onAnnounce("Encrypted .cloakvault recovery envelope staged for iPhone Guardian.");
    } catch (err) {
      setGuardianError(err instanceof Error ? err.message : String(err));
    } finally {
      setGuardianBusy(false);
    }
  };

  const handleClearGuardian = async () => {
    setBusy(true);
    setError(null);
    try {
      const next = await cloakIpc.clearPhoneGuardianVault();
      setStatus(next);
      onAnnounce("Cleared staged iPhone Guardian vault envelope.");
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleCancelApproval = async (approvalId: string) => {
    setBusy(true);
    try {
      const next = await cloakIpc.cancelPhoneApproval(approvalId);
      setStatus(next);
      onAnnounce("Cancelled remote Face ID approval request.");
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleAckTransfer = async (transferId: string) => {
    setBusy(true);
    try {
      const next = await cloakIpc.ackPhoneTransfer(transferId);
      setStatus(next);
      onAnnounce("Dismissed received iPhone chat transfer.");
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const copyPairingLink = async () => {
    if (!invite) return;
    try {
      await navigator.clipboard.writeText(invite.url);
      setCopiedLink(true);
      onAnnounce("Copied iPhone pairing link.");
      window.setTimeout(() => setCopiedLink(false), 1800);
    } catch {
      onAnnounce("Could not copy pairing link.");
    }
  };

  const noun = deviceNoun(platform);
  const available = status?.available ?? true;
  const pairedName = status?.pairedDeviceName ?? null;
  const pendingName = status?.pendingDeviceName ?? null;
  const pendingApprovals = (status?.approvals ?? []).filter((a) => a.status === "pending");
  const countdown = invite ? formatCountdown(invite.expiresAt, nowMs) : null;

  return (
    <>
      <section aria-labelledby="phone-companion-heading" className="cloak-card p-5 space-y-3.5">
        <div className="flex items-start justify-between gap-3">
          <div className="space-y-1">
            <div className="flex items-center gap-2">
              <h2 id="phone-companion-heading" className="text-[15px] font-semibold tracking-tight">
                iPhone Companion
              </h2>
              <span
                className="rounded-full px-2 py-0.5 text-[11px] font-medium"
                style={{
                  background: "var(--bg-card-subtle)",
                  color: "var(--text-secondary)",
                  border: "1px solid var(--border-hairline)",
                }}
              >
                Regents iOS 3.0
              </span>
            </div>
            <p className="text-[12.5px] leading-relaxed" style={{ color: "var(--text-secondary)" }}>
              Pair Regents Mobile on iPhone over local Wi-Fi or Tailscale for read-only local wallet
              visibility, local-model Chat Continuity on this {noun}, Face ID co-sign approvals, and
              encrypted <code className="font-mono-cloak">.cloakvault</code> Guardian backup.
            </p>
          </div>
          <div className="shrink-0 whitespace-nowrap">
            {pairedName ? (
              <StatusPill
                tone="green"
                icon={<Smartphone aria-hidden="true" className="h-3 w-3" />}
              >
                Paired
              </StatusPill>
            ) : pendingName ? (
              <StatusPill
                tone="amber"
                icon={<Smartphone aria-hidden="true" className="h-3 w-3" />}
              >
                Awaiting approval
              </StatusPill>
            ) : (
              <StatusPill tone="neutral">Not paired</StatusPill>
            )}
          </div>
        </div>

        {status?.detectedLanOrigin && (
          <div
            className="flex flex-wrap items-center justify-between gap-2 rounded-[8px] px-3 py-2 text-[12px]"
            style={{
              background: "var(--bg-card-subtle)",
              border: "1px solid var(--border-hairline)",
              color: "var(--text-secondary)",
            }}
          >
            <span className="inline-flex items-center gap-1.5">
              <Wifi aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />
              <span>
                LAN ready · <code className="font-mono-cloak">{status.detectedLanOrigin}</code>
              </span>
            </span>
            {status.savedTailscaleOrigin && (
              <span className="font-mono-cloak text-[11.5px]" style={{ color: "var(--text-muted)" }}>
                Failover: {status.savedTailscaleOrigin}
              </span>
            )}
          </div>
        )}

        {pendingName && status?.requestId && (
          <div
            className="flex flex-wrap items-center justify-between gap-3 rounded-[8px] px-3.5 py-3"
            style={{
              background: "var(--status-amber-bg)",
              border: "1px solid var(--status-amber-border)",
            }}
          >
            <p className="text-[12.5px] font-medium">
              Allow <strong>{pendingName}</strong> to connect as your Cloak companion?
            </p>
            <div className="flex items-center gap-2">
              <button
                type="button"
                className="cloak-btn-secondary"
                disabled={busy}
                onClick={() => void handleRevoke()}
              >
                Decline
              </button>
              <button
                type="button"
                className="cloak-btn-primary"
                disabled={busy}
                onClick={() => void handleApprove(status.requestId!)}
              >
                Allow iPhone
              </button>
            </div>
          </div>
        )}

        {pairedName ? (
          <div className="space-y-3 pt-1">
            <div
              className="flex flex-wrap items-center justify-between gap-3 rounded-[8px] px-3.5 py-2.5"
              style={{
                background: "var(--bg-card-subtle)",
                border: "1px solid var(--border-hairline)",
              }}
            >
              <div className="min-w-0 space-y-0.5">
                <p className="truncate text-[13.5px] font-semibold">{pairedName}</p>
                <p className="text-[11.5px]" style={{ color: "var(--text-muted)" }}>
                  Signed read-only wallet summary &amp; local-model Chat Continuity active
                </p>
              </div>
              <div className="flex shrink-0 items-center gap-2">
                <button
                  type="button"
                  className="cloak-btn-secondary inline-flex items-center gap-1.5"
                  disabled={busy}
                  onClick={() => void loadStatus()}
                >
                  <RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${busy ? "animate-spin" : ""}`} />
                  Refresh
                </button>
                {confirmDisconnect ? (
                  <>
                    <button
                      type="button"
                      className="cloak-btn-secondary"
                      disabled={busy}
                      onClick={() => setConfirmDisconnect(false)}
                    >
                      Cancel
                    </button>
                    <button
                      type="button"
                      className="cloak-btn-secondary inline-flex items-center gap-1.5"
                      style={{ color: "var(--status-red)" }}
                      disabled={busy}
                      onClick={() => void handleRevoke()}
                    >
                      Confirm Disconnect
                    </button>
                  </>
                ) : (
                  <button
                    type="button"
                    className="cloak-btn-secondary inline-flex items-center gap-1.5"
                    disabled={busy}
                    onClick={() => setConfirmDisconnect(true)}
                  >
                    <Unlink aria-hidden="true" className="h-3.5 w-3.5" />
                    Disconnect
                  </button>
                )}
              </div>
            </div>

            <div
              className="flex flex-wrap items-center justify-between gap-3 rounded-[8px] px-3.5 py-2.5"
              style={{
                background: "var(--bg-card-subtle)",
                border: "1px solid var(--border-hairline)",
              }}
            >
              <div className="flex items-center gap-2 text-[12.5px]">
                <ShieldCheck
                  aria-hidden="true"
                  className="h-4 w-4 shrink-0"
                  style={{
                    color: status?.hasGuardianBundle ? "var(--status-green)" : "var(--text-muted)",
                  }}
                />
                <span>
                  {status?.hasGuardianBundle
                    ? "Encrypted .cloakvault Guardian backup synced to iPhone"
                    : "iPhone Guardian backup not staged yet"}
                </span>
              </div>
              <div className="flex items-center gap-2">
                {status?.hasGuardianBundle && (
                  <button
                    type="button"
                    className="cloak-btn-secondary inline-flex items-center gap-1"
                    disabled={busy}
                    onClick={() => void handleClearGuardian()}
                  >
                    <Trash2 aria-hidden="true" className="h-3.5 w-3.5" />
                    Clear
                  </button>
                )}
                <button
                  type="button"
                  className="cloak-btn-secondary inline-flex items-center gap-1.5"
                  disabled={busy}
                  onClick={() => {
                    setGuardianError(null);
                    setGuardianModalOpen(true);
                  }}
                >
                  <KeyRound aria-hidden="true" className="h-3.5 w-3.5" />
                  {status?.hasGuardianBundle ? "Update Guardian…" : "Sync .cloakvault…"}
                </button>
              </div>
            </div>

            {pendingApprovals.length > 0 && (
              <div className="space-y-1.5">
                <p className="text-[12px] font-medium" style={{ color: "var(--text-secondary)" }}>
                  Waiting for Face ID on iPhone
                </p>
                <ul className="space-y-1.5">
                  {pendingApprovals.map((req) => (
                    <li
                      key={req.id}
                      className="flex items-center justify-between gap-2 rounded-[6px] px-3 py-2 text-[12.5px]"
                      style={{
                        background: "var(--bg-card-subtle)",
                        border: "1px solid var(--border-hairline)",
                      }}
                    >
                      <div className="min-w-0">
                        <p className="truncate font-medium">{req.title}</p>
                        <p className="truncate text-[11.5px]" style={{ color: "var(--text-muted)" }}>
                          {req.formattedAmount} · {req.reason}
                        </p>
                      </div>
                      <button
                        type="button"
                        className="cloak-btn-secondary shrink-0"
                        disabled={busy}
                        onClick={() => void handleCancelApproval(req.id)}
                      >
                        Cancel
                      </button>
                    </li>
                  ))}
                </ul>
              </div>
            )}

            {(status?.inbox.length ?? 0) > 0 && (
              <div className="space-y-1.5">
                <p className="text-[12px] font-medium" style={{ color: "var(--text-secondary)" }}>
                  Received chats from iPhone
                </p>
                <ul className="space-y-1.5">
                  {status!.inbox.map((item) => (
                    <li
                      key={item.id}
                      className="flex items-center justify-between gap-2 rounded-[6px] px-3 py-2 text-[12.5px]"
                      style={{
                        background: "var(--bg-card-subtle)",
                        border: "1px solid var(--border-hairline)",
                      }}
                    >
                      <div className="min-w-0">
                        <p className="truncate font-medium">
                          {item.title} ({item.messageCount} messages)
                        </p>
                        {item.preview && (
                          <p className="truncate text-[11.5px]" style={{ color: "var(--text-muted)" }}>
                            {item.preview}
                          </p>
                        )}
                      </div>
                      <button
                        type="button"
                        className="cloak-btn-secondary shrink-0"
                        disabled={busy}
                        onClick={() => void handleAckTransfer(item.id)}
                      >
                        Dismiss
                      </button>
                    </li>
                  ))}
                </ul>
              </div>
            )}
          </div>
        ) : (
          <div className="flex flex-wrap items-center justify-between gap-3 pt-1">
            <span className="text-[12px]" style={{ color: "var(--text-muted)" }}>
              Scan once with Regents Mobile on the same Wi-Fi. No account required.
            </span>
            <button
              type="button"
              className="cloak-btn-secondary inline-flex shrink-0 items-center gap-1.5"
              disabled={!available || busy}
              onClick={() => {
                setModalError(null);
                setPairModalOpen(true);
              }}
            >
              <QrCode aria-hidden="true" className="h-3.5 w-3.5" />
              Pair iPhone…
            </button>
          </div>
        )}

        {(error || status?.problem) && (
          <p role="alert" className="text-[12px]" style={{ color: "var(--status-red)" }}>
            {error ?? status?.problem}
          </p>
        )}
      </section>

      <Modal
        open={pairModalOpen}
        title="Pair Regents Mobile (iPhone)"
        onClose={() => setPairModalOpen(false)}
        maxWidth="max-w-md"
      >
        <div className="space-y-4">
          <p className="text-[12.5px] leading-relaxed" style={{ color: "var(--text-secondary)" }}>
            Open the Universal QR Scanner in Regents Mobile on the same Wi-Fi network. Optionally
            add this {noun}&apos;s Tailscale HTTPS Serve address for automatic failover away from home.
          </p>

          <div className="space-y-1.5">
            <label htmlFor="phone-tailscale-origin" className="block text-[12px] font-medium">
              Optional Tailscale HTTPS address
            </label>
            <input
              id="phone-tailscale-origin"
              type="url"
              value={tailscaleInput}
              onChange={(e) => setTailscaleInput(e.target.value)}
              placeholder="https://my-pc.tailnet.ts.net:8443"
              className="w-full rounded-[7px] px-3 py-1.5 text-[12.5px] font-mono-cloak"
              style={{
                background: "var(--bg-card-subtle)",
                border: "1px solid var(--border-strong)",
              }}
            />
          </div>

          {invite && !countdown?.expired ? (
            <div className="flex flex-col items-center gap-3">
              <CompanionQrSvg value={invite.url} />
              <div className="flex items-center gap-2 text-[12px]" style={{ color: "var(--text-secondary)" }}>
                <span>5-minute single-use invite</span>
                <span aria-hidden="true">·</span>
                <span className="tabular-nums font-medium">Expires in {countdown?.text}</span>
              </div>
              <button
                type="button"
                className="cloak-btn-secondary inline-flex items-center gap-1.5"
                onClick={() => void copyPairingLink()}
              >
                {copiedLink ? (
                  <Check aria-hidden="true" className="h-3.5 w-3.5" />
                ) : (
                  <Copy aria-hidden="true" className="h-3.5 w-3.5" />
                )}
                {copiedLink ? "Copied pairing link" : "Copy pairing link"}
              </button>
            </div>
          ) : (
            <div className="flex justify-center pt-1">
              <button
                type="button"
                className="cloak-btn-primary inline-flex items-center gap-1.5"
                disabled={busy}
                onClick={() => void handleCreateInvite()}
                data-autofocus
              >
                <QrCode aria-hidden="true" className="h-3.5 w-3.5" />
                {busy ? "Creating pairing QR…" : "Create five-minute pairing QR"}
              </button>
            </div>
          )}

          {pendingName && status?.requestId && (
            <div
              className="flex flex-wrap items-center justify-between gap-2 rounded-[8px] p-3"
              style={{
                background: "var(--status-amber-bg)",
                border: "1px solid var(--status-amber-border)",
              }}
            >
              <span className="text-[12.5px] font-medium">Approve {pendingName}?</span>
              <button
                type="button"
                className="cloak-btn-primary"
                disabled={busy}
                onClick={() => void handleApprove(status.requestId!)}
              >
                Allow iPhone
              </button>
            </div>
          )}

          {modalError && (
            <p role="alert" className="text-[12px]" style={{ color: "var(--status-red)" }}>
              {modalError}
            </p>
          )}

          <div className="flex items-center justify-end gap-2 pt-1">
            {invite && (
              <button
                type="button"
                className="cloak-btn-secondary"
                disabled={busy}
                onClick={() => void handleCreateInvite()}
              >
                Regenerate QR
              </button>
            )}
            <button
              type="button"
              className="cloak-btn-secondary"
              onClick={() => setPairModalOpen(false)}
            >
              Close
            </button>
          </div>
        </div>
      </Modal>

      <Modal
        open={guardianModalOpen}
        title="Sync .cloakvault to iPhone Guardian"
        onClose={() => {
          setGuardianModalOpen(false);
          setGuardianPassphrase("");
          setGuardianConfirm("");
          setGuardianError(null);
        }}
        maxWidth="max-w-md"
      >
        <div className="space-y-3.5">
          <p className="text-[12.5px] leading-relaxed" style={{ color: "var(--text-secondary)" }}>
            Encrypts your local wallets with PBKDF2-HMAC-SHA512 (600,000 rounds) and ChaCha20-Poly1305
            before staging the ciphertext for your paired iPhone&apos;s Face ID Keychain. Plaintext
            private keys never leave this {noun}.
          </p>

          <div className="space-y-1.5">
            <label htmlFor="guardian-passphrase" className="block text-[12px] font-medium">
              Recovery passphrase (12+ characters)
            </label>
            <input
              id="guardian-passphrase"
              type="password"
              value={guardianPassphrase}
              onChange={(e) => setGuardianPassphrase(e.target.value)}
              placeholder="At least 12 characters"
              className="w-full rounded-[7px] px-3 py-1.5 text-[12.5px]"
              style={{
                background: "var(--bg-card-subtle)",
                border: "1px solid var(--border-strong)",
              }}
              data-autofocus
            />
          </div>

          <div className="space-y-1.5">
            <label htmlFor="guardian-passphrase-confirm" className="block text-[12px] font-medium">
              Confirm passphrase
            </label>
            <input
              id="guardian-passphrase-confirm"
              type="password"
              value={guardianConfirm}
              onChange={(e) => setGuardianConfirm(e.target.value)}
              placeholder="Re-enter passphrase"
              className="w-full rounded-[7px] px-3 py-1.5 text-[12.5px]"
              style={{
                background: "var(--bg-card-subtle)",
                border: "1px solid var(--border-strong)",
              }}
            />
          </div>

          {guardianError && (
            <p role="alert" className="text-[12px]" style={{ color: "var(--status-red)" }}>
              {guardianError}
            </p>
          )}

          <div className="flex items-center justify-end gap-2 pt-1">
            <button
              type="button"
              className="cloak-btn-secondary"
              disabled={guardianBusy}
              onClick={() => {
                setGuardianModalOpen(false);
                setGuardianPassphrase("");
                setGuardianConfirm("");
              }}
            >
              Cancel
            </button>
            <button
              type="button"
              className="cloak-btn-primary inline-flex items-center gap-1.5"
              disabled={guardianBusy}
              onClick={() => void handleStageGuardian()}
            >
              <ShieldCheck aria-hidden="true" className="h-3.5 w-3.5" />
              {guardianBusy ? "Encrypting…" : "Stage Guardian Backup"}
            </button>
          </div>
        </div>
      </Modal>
    </>
  );
}
