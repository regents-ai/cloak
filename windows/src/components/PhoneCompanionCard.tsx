import { useCallback, useEffect, useState } from "react";
import { KeyRound, QrCode, RefreshCw, ShieldCheck, Smartphone, Trash2, Unlink, Wifi } from "lucide-react";
import { Modal, StatusPill } from "./Controls";
import { AlertBanner, ConfirmActionBar, CopyButton, FormRow, QrCodeSvg, SectionCard, SubtlePanel } from "./primitives";
import { errText } from "../lib/format";
import { useTauriEvent } from "../lib/hooks";
import { cloakIpc } from "../lib/ipc";
import type { PhoneCompanionStatusDto, PhonePairingInviteDto } from "../types/cloak";
import { type CloakPlatform, deviceNoun } from "../lib/platform";

function formatExpiry(iso: string, nowMs: number) {
  const target = Date.parse(iso);
  if (Number.isNaN(target)) return { text: "5:00", expired: false };
  const s = Math.max(0, Math.floor((target - nowMs) / 1000));
  return { text: `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`, expired: s === 0 };
}

export function PhoneCompanionCard({ platform, onAnnounce }: { platform: CloakPlatform; onAnnounce: (msg: string) => void }) {
  const [status, setStatus] = useState<PhoneCompanionStatusDto | null>(null);
  const [pairModalOpen, setPairModalOpen] = useState(false);
  const [tailscaleInput, setTailscaleInput] = useState("");
  const [invite, setInvite] = useState<PhonePairingInviteDto | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [modalError, setModalError] = useState<string | null>(null);
  const [confirmDisconnect, setConfirmDisconnect] = useState(false);
  const [guardian, setGuardian] = useState<{ open: boolean; pass: string; confirm: string; busy: boolean; error: string | null }>({
    open: false, pass: "", confirm: "", busy: false, error: null,
  });
  const [nowMs, setNowMs] = useState(() => Date.now());

  const loadStatus = useCallback(async () => {
    try {
      const next = await cloakIpc.getPhoneCompanionStatus();
      setStatus(next);
      setTailscaleInput((prev) => prev || (next.savedTailscaleOrigin ?? ""));
      if (!next.inviting && !next.pendingDeviceName) setInvite(null);
    } catch { /* keep last known local status */ }
  }, []);

  useEffect(() => { void loadStatus(); }, [loadStatus]);
  useTauriEvent(cloakIpc.onPhoneCompanionUpdated, () => void loadStatus());

  useEffect(() => {
    if (!pairModalOpen && !status?.pendingDeviceName && !status?.inviting) return;
    const timer = window.setInterval(() => { setNowMs(Date.now()); void loadStatus(); }, 2000);
    return () => window.clearInterval(timer);
  }, [pairModalOpen, status?.pendingDeviceName, status?.inviting, loadStatus]);

  const runAction = async (fn: () => Promise<PhoneCompanionStatusDto>, msg: string, after?: (next: PhoneCompanionStatusDto) => void) => {
    setBusy(true); setError(null); setModalError(null);
    try { const next = await fn(); setStatus(next); after?.(next); onAnnounce(msg); }
    catch (err) { const m = errText(err); setError(m); setModalError(m); }
    finally { setBusy(false); }
  };

  const handleCreateInvite = async () => {
    setBusy(true); setModalError(null); setError(null);
    try { setInvite(await cloakIpc.createPhonePairingInvite(tailscaleInput.trim() || null)); setNowMs(Date.now()); await loadStatus(); }
    catch (err) { setModalError(errText(err)); }
    finally { setBusy(false); }
  };

  const closeGuardian = () => setGuardian({ open: false, pass: "", confirm: "", busy: false, error: null });
  const handleStageGuardian = async () => {
    if (guardian.pass.trim().length < 12) return setGuardian((g) => ({ ...g, error: "Use a recovery passphrase of at least 12 characters." }));
    if (guardian.pass !== guardian.confirm) return setGuardian((g) => ({ ...g, error: "Passphrases do not match." }));
    setGuardian((g) => ({ ...g, busy: true, error: null }));
    try {
      setStatus(await cloakIpc.stagePhoneGuardianVault(guardian.pass));
      closeGuardian();
      onAnnounce("Encrypted .cloakvault recovery envelope staged for iPhone Guardian.");
    } catch (err) { setGuardian((g) => ({ ...g, busy: false, error: errText(err) })); }
  };

  const noun = deviceNoun(platform);
  const pairedName = status?.pairedDeviceName ?? null;
  const pendingName = status?.pendingDeviceName ?? null;
  const pendingApprovals = (status?.approvals ?? []).filter((a) => a.status === "pending");
  const countdown = invite ? formatExpiry(invite.expiresAt, nowMs) : null;
  const revoke = () => void runAction(() => cloakIpc.revokePhonePairing(), "Disconnected iPhone companion.", () => { setInvite(null); setConfirmDisconnect(false); });
  const approve = () => status?.requestId && void runAction(() => cloakIpc.approvePhonePairing(status.requestId!), `Paired ${pendingName} as Cloak Companion.`, () => { setInvite(null); setPairModalOpen(false); });

  return (
    <>
      <SectionCard
        headingId="phone-companion-heading"
        title="iPhone Companion"
        badge={<span className="rounded-full bg-subtle border border-hairline px-2 py-0.5 text-[11px] font-medium text-sec">Regents iOS 3.0</span>}
        subtitle={<>Pair Regents Mobile on iPhone over local Wi-Fi or Tailscale for read-only local wallet visibility, local-model Chat Continuity on this {noun}, Face ID co-sign approvals, and encrypted <code className="font-mono-cloak">.cloakvault</code> Guardian backup.</>}
        className="p-5 space-y-3.5"
        actions={
          pairedName ? <StatusPill tone="green" icon={<Smartphone aria-hidden="true" className="h-3 w-3" />}>Paired</StatusPill>
            : pendingName ? <StatusPill tone="amber" icon={<Smartphone aria-hidden="true" className="h-3 w-3" />}>Awaiting approval</StatusPill>
            : <StatusPill tone="neutral">Not paired</StatusPill>
        }
      >
        {status?.detectedLanOrigin && (
          <SubtlePanel className="flex flex-wrap items-center justify-between gap-2 px-3 py-2 text-[12px] text-sec">
            <span className="inline-flex items-center gap-1.5"><Wifi aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />LAN ready · <code className="font-mono-cloak">{status.detectedLanOrigin}</code></span>
            {status.savedTailscaleOrigin && <span className="font-mono-cloak text-[11.5px] text-muted">Failover: {status.savedTailscaleOrigin}</span>}
          </SubtlePanel>
        )}

        {pendingName && status?.requestId && (
          <AlertBanner tone="warn" actions={<>
            <button type="button" className="cloak-btn-secondary" disabled={busy} onClick={revoke}>Decline</button>
            <button type="button" className="cloak-btn-primary" disabled={busy} onClick={approve}>Allow iPhone</button>
          </>}>
            <p className="text-[12.5px] font-medium">Allow <strong>{pendingName}</strong> to connect as your Cloak companion?</p>
          </AlertBanner>
        )}

        {pairedName ? (
          <div className="space-y-3 pt-1">
            <SubtlePanel className="flex flex-wrap items-center justify-between gap-3 px-3.5 py-2.5">
              <div className="min-w-0 space-y-0.5">
                <p className="truncate text-[13.5px] font-semibold">{pairedName}</p>
                <p className="text-[11.5px] text-muted">Signed read-only wallet summary &amp; local-model Chat Continuity active</p>
              </div>
              <div className="flex shrink-0 items-center gap-2">
                <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={busy} onClick={() => void loadStatus()}>
                  <RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${busy ? "animate-spin" : ""}`} />Refresh
                </button>
                {confirmDisconnect ? (
                  <>
                    <button type="button" className="cloak-btn-secondary" disabled={busy} onClick={() => setConfirmDisconnect(false)}>Cancel</button>
                    <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5 text-err" disabled={busy} onClick={revoke}>Confirm Disconnect</button>
                  </>
                ) : (
                  <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={busy} onClick={() => setConfirmDisconnect(true)}>
                    <Unlink aria-hidden="true" className="h-3.5 w-3.5" />Disconnect
                  </button>
                )}
              </div>
            </SubtlePanel>

            <SubtlePanel className="flex flex-wrap items-center justify-between gap-3 px-3.5 py-2.5">
              <div className="flex items-center gap-2 text-[12.5px]">
                <ShieldCheck aria-hidden="true" className={`h-4 w-4 shrink-0 ${status?.hasGuardianBundle ? "text-ok" : "text-muted"}`} />
                <span>{status?.hasGuardianBundle ? "Encrypted .cloakvault Guardian backup synced to iPhone" : "iPhone Guardian backup not staged yet"}</span>
              </div>
              <div className="flex items-center gap-2">
                {status?.hasGuardianBundle && (
                  <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1" disabled={busy}
                    onClick={() => void runAction(() => cloakIpc.clearPhoneGuardianVault(), "Cleared staged iPhone Guardian vault envelope.")}>
                    <Trash2 aria-hidden="true" className="h-3.5 w-3.5" />Clear
                  </button>
                )}
                <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={busy}
                  onClick={() => setGuardian({ open: true, pass: "", confirm: "", busy: false, error: null })}>
                  <KeyRound aria-hidden="true" className="h-3.5 w-3.5" />
                  {status?.hasGuardianBundle ? "Update Guardian…" : "Sync .cloakvault…"}
                </button>
              </div>
            </SubtlePanel>

            {pendingApprovals.length > 0 && (
              <div className="space-y-1.5">
                <p className="text-[12px] font-medium text-sec">Waiting for Face ID on iPhone</p>
                <ul className="space-y-1.5">
                  {pendingApprovals.map((req) => (
                    <li key={req.id} className="flex items-center justify-between gap-2 rounded-[6px] bg-subtle border border-hairline px-3 py-2 text-[12.5px]">
                      <div className="min-w-0">
                        <p className="truncate font-medium">{req.title}</p>
                        <p className="truncate text-[11.5px] text-muted">{req.formattedAmount} · {req.reason}</p>
                      </div>
                      <button type="button" className="cloak-btn-secondary shrink-0" disabled={busy}
                        onClick={() => void runAction(() => cloakIpc.cancelPhoneApproval(req.id), "Cancelled remote Face ID approval request.")}>Cancel</button>
                    </li>
                  ))}
                </ul>
              </div>
            )}

            {(status?.inbox.length ?? 0) > 0 && (
              <div className="space-y-1.5">
                <p className="text-[12px] font-medium text-sec">Received chats from iPhone</p>
                <ul className="space-y-1.5">
                  {status!.inbox.map((item) => (
                    <li key={item.id} className="flex items-center justify-between gap-2 rounded-[6px] bg-subtle border border-hairline px-3 py-2 text-[12.5px]">
                      <div className="min-w-0">
                        <p className="truncate font-medium">{item.title} ({item.messageCount} messages)</p>
                        {item.preview && <p className="truncate text-[11.5px] text-muted">{item.preview}</p>}
                      </div>
                      <button type="button" className="cloak-btn-secondary shrink-0" disabled={busy}
                        onClick={() => void runAction(() => cloakIpc.ackPhoneTransfer(item.id), "Dismissed received iPhone chat transfer.")}>Dismiss</button>
                    </li>
                  ))}
                </ul>
              </div>
            )}
          </div>
        ) : (
          <div className="flex flex-wrap items-center justify-between gap-3 pt-1">
            <span className="text-[12px] text-muted">Scan once with Regents Mobile on the same Wi-Fi. No account required.</span>
            <button type="button" className="cloak-btn-secondary inline-flex shrink-0 items-center gap-1.5" disabled={!(status?.available ?? true) || busy}
              onClick={() => { setModalError(null); setPairModalOpen(true); }}>
              <QrCode aria-hidden="true" className="h-3.5 w-3.5" />Pair iPhone…
            </button>
          </div>
        )}

        {(error || status?.problem) && <p role="alert" className="text-[12px] text-err">{error ?? status?.problem}</p>}
      </SectionCard>

      <Modal open={pairModalOpen} title="Pair Regents Mobile (iPhone)" onClose={() => setPairModalOpen(false)} maxWidth="max-w-md">
        <div className="space-y-4">
          <p className="text-[12.5px] leading-relaxed text-sec">
            Open the Universal QR Scanner in Regents Mobile on the same Wi-Fi network. Optionally add this {noun}&apos;s Tailscale HTTPS Serve address for automatic failover away from home.
          </p>
          <FormRow label="Optional Tailscale HTTPS address" htmlFor="phone-tailscale-origin">
            <input id="phone-tailscale-origin" type="url" value={tailscaleInput} onChange={(e) => setTailscaleInput(e.target.value)}
              placeholder="https://my-pc.tailnet.ts.net:8443" className="w-full rounded-[7px] bg-subtle border border-strong px-3 py-1.5 text-[12.5px] font-mono-cloak" />
          </FormRow>
          {invite && !countdown?.expired ? (
            <div className="flex flex-col items-center gap-3">
              <QrCodeSvg value={invite.url} size={196} ariaLabel="QR code to pair Regents Mobile on iPhone with this Cloak companion" />
              <div className="flex items-center gap-2 text-[12px] text-sec">
                <span>5-minute single-use invite</span><span aria-hidden="true">·</span>
                <span className="tabular-nums font-medium">Expires in {countdown?.text}</span>
              </div>
              <CopyButton value={invite.url} label="Copy pairing link" copiedLabel="Copied pairing link" onAnnounce={onAnnounce} announceMsg="Copied iPhone pairing link." />
            </div>
          ) : (
            <div className="flex justify-center pt-1">
              <button type="button" className="cloak-btn-primary inline-flex items-center gap-1.5" disabled={busy} onClick={() => void handleCreateInvite()} data-autofocus>
                <QrCode aria-hidden="true" className="h-3.5 w-3.5" />{busy ? "Creating pairing QR…" : "Create five-minute pairing QR"}
              </button>
            </div>
          )}
          {pendingName && status?.requestId && (
            <AlertBanner tone="warn" actions={<button type="button" className="cloak-btn-primary" disabled={busy} onClick={approve}>Allow iPhone</button>}>
              <span className="text-[12.5px] font-medium">Approve {pendingName}?</span>
            </AlertBanner>
          )}
          {modalError && <p role="alert" className="text-[12px] text-err">{modalError}</p>}
          <div className="flex items-center justify-end gap-2 pt-1">
            {invite && <button type="button" className="cloak-btn-secondary" disabled={busy} onClick={() => void handleCreateInvite()}>Regenerate QR</button>}
            <button type="button" className="cloak-btn-secondary" onClick={() => setPairModalOpen(false)}>Close</button>
          </div>
        </div>
      </Modal>

      <Modal open={guardian.open} title="Sync .cloakvault to iPhone Guardian" onClose={closeGuardian} maxWidth="max-w-md">
        <div className="space-y-3.5">
          <p className="text-[12.5px] leading-relaxed text-sec">
            Encrypts your local wallets with PBKDF2-HMAC-SHA512 (600,000 rounds) and ChaCha20-Poly1305 before staging the ciphertext for your paired iPhone&apos;s Face ID Keychain. Plaintext private keys never leave this {noun}.
          </p>
          <FormRow label="Recovery passphrase (12+ characters)" htmlFor="guardian-passphrase">
            <input id="guardian-passphrase" type="password" value={guardian.pass} onChange={(e) => setGuardian((g) => ({ ...g, pass: e.target.value }))}
              placeholder="At least 12 characters" className="w-full rounded-[7px] bg-subtle border border-strong px-3 py-1.5 text-[12.5px]" data-autofocus />
          </FormRow>
          <FormRow label="Confirm passphrase" htmlFor="guardian-passphrase-confirm">
            <input id="guardian-passphrase-confirm" type="password" value={guardian.confirm} onChange={(e) => setGuardian((g) => ({ ...g, confirm: e.target.value }))}
              placeholder="Re-enter passphrase" className="w-full rounded-[7px] bg-subtle border border-strong px-3 py-1.5 text-[12.5px]" />
          </FormRow>
          {guardian.error && <p role="alert" className="text-[12px] text-err">{guardian.error}</p>}
          <ConfirmActionBar confirmLabel="Stage Guardian Backup" busyLabel="Encrypting…" busy={guardian.busy}
            onCancel={closeGuardian} onConfirm={() => void handleStageGuardian()} />
        </div>
      </Modal>
    </>
  );
}
