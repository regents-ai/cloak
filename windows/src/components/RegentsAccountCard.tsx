import { useCallback, useEffect, useState } from "react";
import { ExternalLink, Globe, Laptop, QrCode, RefreshCw, ShieldCheck, Smartphone, Unlink } from "lucide-react";
import { Modal, StatusPill } from "./Controls";
import { CopyButton, QrCodeSvg, SectionCard, SubtlePanel, useQuoteCountdown } from "./primitives";
import { errText, shortMiddle } from "../lib/format";
import { cloakIpc } from "../lib/ipc";
import type { PendingDeviceLinkDto, RegentsAccountStatusDto, SecurityProfile } from "../types/cloak";

const POLL_FAIL_MSG: Record<string, string> = {
  denied: "The link request was declined. Generate a new code to try again.",
  expired: "This QR code expired. Generate a new code to continue.",
  consumed: "This QR code was already used. Generate a new code to retry.",
};

function DeviceIcon({ platform }: { platform: string }) {
  const l = platform.toLowerCase();
  const Icon = l.includes("ios") || l.includes("android") || l.includes("phone") ? Smartphone : l.includes("web") ? Globe : Laptop;
  return <Icon aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />;
}

export function RegentsAccountCard({ securityProfile, onAnnounce }: { securityProfile: SecurityProfile; onAnnounce: (msg: string) => void }) {
  const [status, setStatus] = useState<RegentsAccountStatusDto | null>(null);
  const [sheetOpen, setSheetOpen] = useState(false);
  const [pending, setPending] = useState<PendingDeviceLinkDto | null>(null);
  const [busy, setBusy] = useState<"start" | "refresh" | "disconnect" | null>(null);
  const [sheetError, setSheetError] = useState<string | null>(null);
  const [cardError, setCardError] = useState<string | null>(null);

  const loadStatus = useCallback(async () => {
    try { setStatus(await cloakIpc.getRegentsAccountState()); } catch { /* keep last known */ }
  }, []);

  useEffect(() => {
    void loadStatus();
    if (securityProfile !== "privateCloud") { setSheetOpen(false); setPending(null); setSheetError(null); }
  }, [securityProfile, loadStatus]);

  const { secondsLeft, expired: isExpired } = useQuoteCountdown(sheetOpen ? pending?.expiresAtUnix : null);

  useEffect(() => {
    if (!sheetOpen || !pending) return;
    let active = true;
    const timer = window.setInterval(async () => {
      try {
        const res = await cloakIpc.pollRegentsDeviceLink();
        if (!active) return;
        setStatus(res.status);
        if (res.poll.state === "approved") {
          setPending(null); setSheetOpen(false); setSheetError(null); onAnnounce("Regents Account connected.");
        } else if (POLL_FAIL_MSG[res.poll.state]) {
          setPending(null); setSheetError(POLL_FAIL_MSG[res.poll.state]);
        }
      } catch (err) {
        if (!active) return;
        const msg = errText(err);
        if (msg.toLowerCase().includes("expired")) { setPending(null); setSheetError(msg); }
      }
    }, Math.max(2000, Math.min(5000, pending.pollIntervalSeconds * 1000)));
    return () => { active = false; window.clearInterval(timer); };
  }, [sheetOpen, pending, onAnnounce]);

  const startLink = useCallback(async () => {
    setBusy("start"); setSheetError(null); setCardError(null);
    try { setPending(await cloakIpc.startRegentsDeviceLink()); }
    catch (err) { setPending(null); setSheetError(errText(err)); }
    finally { setBusy(null); }
  }, []);

  const closeSheet = useCallback(() => {
    setSheetOpen(false); setPending(null); setSheetError(null);
    void cloakIpc.cancelRegentsDeviceLink();
  }, []);

  const runCard = async (kind: "refresh" | "disconnect", fn: () => Promise<RegentsAccountStatusDto>, msg: string) => {
    setBusy(kind); setCardError(null);
    try { setStatus(await fn()); onAnnounce(msg); }
    catch (err) { setCardError(errText(err)); }
    finally { setBusy(null); }
  };

  const allowed = securityProfile === "privateCloud";
  const account = status?.connected ? status.account : null;

  return (
    <>
      <SectionCard
        headingId="regents-account-heading"
        title="Regents Account"
        badge={<span className="rounded-full bg-subtle border border-hairline px-2 py-0.5 text-[11px] font-medium text-sec">Optional</span>}
        subtitle="Optionally link your Regents web and iOS account via Privy to discover paired devices and view linked wallet addresses. Local AI, Library, zkAPI, and local wallets never require an account."
        className="p-5 space-y-3.5"
        actions={
          status?.connected ? (
            <StatusPill tone={allowed ? "green" : "amber"} icon={<ShieldCheck aria-hidden="true" className="h-3 w-3" />}>
              {allowed ? "Connected" : "Paused in this mode"}
            </StatusPill>
          ) : <StatusPill tone="neutral">Not connected</StatusPill>
        }
      >
        {!allowed && (
          <SubtlePanel className="px-3 py-2 text-[12px] text-sec">
            {status?.profileNotice ?? "Switch Allowed connections to Cloud allowed to link a Regents Account. Zero background requests occur in this mode."}
          </SubtlePanel>
        )}

        {account ? (
          <div className="space-y-3 pt-1">
            <SubtlePanel className="flex flex-wrap items-center justify-between gap-3 px-3.5 py-2.5">
              <div className="min-w-0 space-y-0.5">
                <p className="truncate text-[13.5px] font-semibold">{account.handle ? `@${account.handle}` : (account.displayName ?? "Regents Account")}</p>
                <p className="font-mono-cloak truncate text-[11.5px] text-muted">{shortMiddle(account.privyUserId, 14, 8)}</p>
              </div>
              <div className="flex shrink-0 items-center gap-2">
                <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={!allowed || busy !== null}
                  onClick={() => void runCard("refresh", () => cloakIpc.refreshRegentsAccount(), "Refreshed Regents Account summary.")}>
                  <RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${busy === "refresh" ? "animate-spin" : ""}`} />Refresh
                </button>
                <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={busy === "disconnect"}
                  onClick={() => void runCard("disconnect", () => cloakIpc.disconnectRegentsAccount(), "Regents Account disconnected and local token removed.")}>
                  <Unlink aria-hidden="true" className="h-3.5 w-3.5" />{busy === "disconnect" ? "Disconnecting…" : "Disconnect"}
                </button>
              </div>
            </SubtlePanel>

            {account.linkedDevices.length > 0 && (
              <div className="space-y-1.5">
                <p className="text-[12px] font-medium text-sec">Paired devices</p>
                <ul className="space-y-1">
                  {account.linkedDevices.map((dev) => (
                    <li key={dev.deviceId} className="flex items-center justify-between gap-2 rounded-[6px] bg-subtle border border-hairline px-3 py-1.5 text-[12.5px]">
                      <span className="inline-flex min-w-0 items-center gap-2 truncate"><DeviceIcon platform={dev.platform} /><span className="truncate font-medium">{dev.label}</span></span>
                      <span className="text-[11.5px] capitalize text-muted">{dev.platform}</span>
                    </li>
                  ))}
                </ul>
              </div>
            )}

            {account.linkedWallets.length > 0 && (
              <div className="space-y-1.5">
                <p className="text-[12px] font-medium text-sec">Linked Privy wallets (read-only)</p>
                <ul className="space-y-1">
                  {account.linkedWallets.map((w) => (
                    <li key={`${w.chainType}-${w.address}`} className="flex items-center justify-between gap-2 rounded-[6px] bg-subtle border border-hairline px-3 py-1.5 text-[12px]">
                      <div className="min-w-0">
                        <span className="font-mono-cloak text-[12px]">{shortMiddle(w.address, 10, 8)}</span>
                        <span className="ml-2 text-[11px] text-muted">{w.chainType} · Read-only</span>
                      </div>
                      <CopyButton value={w.address} label="Copy" onAnnounce={onAnnounce} announceMsg="Copied wallet address" className="cloak-btn-secondary px-2 py-0.5 text-[11px]" />
                    </li>
                  ))}
                </ul>
              </div>
            )}

            <p className="text-[11.5px] text-muted">
              Linked Privy credentials stay strictly separate from your Shielded Wallet, zkAPI VM, and Local Library keys.
            </p>
          </div>
        ) : (
          <div className="flex items-center justify-between gap-3 pt-1">
            <span className="text-[12px] text-muted">Scan with Regents iOS or approve in your browser via Privy.</span>
            <button type="button" className="cloak-btn-secondary inline-flex shrink-0 items-center gap-1.5" disabled={!allowed}
              onClick={() => { setSheetOpen(true); void startLink(); }}>
              <QrCode aria-hidden="true" className="h-3.5 w-3.5" />Connect Regents Account…
            </button>
          </div>
        )}

        {cardError && <p role="alert" className="text-[12px] text-err">{cardError}</p>}
      </SectionCard>

      <Modal open={sheetOpen} title="Connect Regents Account" onClose={closeSheet} maxWidth="max-w-md">
        <div className="space-y-4">
          <p className="text-[12.5px] leading-relaxed text-sec">
            Scan this QR code in the Regents iOS app, or open the link in your browser to sign in with Privy. Each code is single-use and bound to this device.
          </p>
          {busy === "start" ? (
            <SubtlePanel className="flex h-[220px] flex-col items-center justify-center gap-2 rounded-[10px]">
              <RefreshCw aria-hidden="true" className="h-5 w-5 animate-spin" />
              <span className="text-[12.5px] text-sec">Creating device link challenge…</span>
            </SubtlePanel>
          ) : pending && !isExpired ? (
            <div className="flex flex-col items-center gap-3.5">
              <QrCodeSvg value={pending.qrUrl} size={188} ariaLabel="QR code to connect your Regents Account" />
              <div className="flex items-center gap-2">
                <span className="font-mono-cloak rounded-[6px] bg-subtle border border-strong px-3 py-1 text-[16px] font-semibold tracking-[0.12em]">{pending.shortCode}</span>
                <CopyButton value={pending.shortCode} label="Copy" onAnnounce={onAnnounce} announceMsg="Copied pairing code" />
              </div>
              <div className="flex items-center gap-2 text-[12px] text-sec">
                <span>Waiting for approval</span><span aria-hidden="true">·</span>
                <span className="tabular-nums font-medium">Expires in {Math.floor(secondsLeft / 60)}:{String(secondsLeft % 60).padStart(2, "0")}</span>
              </div>
            </div>
          ) : (
            <SubtlePanel className="p-4 text-center space-y-2.5">
              <p className="text-[12.5px] text-sec">{sheetError ?? "This device link code expired."}</p>
              <button type="button" className="cloak-btn-primary inline-flex items-center gap-1.5" onClick={() => void startLink()}>
                <RefreshCw aria-hidden="true" className="h-3.5 w-3.5" />Generate New Code
              </button>
            </SubtlePanel>
          )}
          {sheetError && pending && !isExpired && <p role="alert" className="text-center text-[12px] text-err">{sheetError}</p>}
          <p className="text-[11.5px] leading-relaxed text-muted">
            Requested v1 scopes: identity, paired device discovery, and read-only wallet addresses. Cloak never grants Privy access to your Shielded Wallet, zkAPI VM, or Library keys.
          </p>
          <div className="flex items-center justify-end gap-2 pt-1">
            <button type="button" className="cloak-btn-secondary" onClick={closeSheet} data-autofocus>Cancel</button>
            {pending && !isExpired && (
              <button type="button" className="cloak-btn-primary inline-flex items-center gap-1.5"
                onClick={() => void cloakIpc.openRegentsDeviceLinkBrowser().catch((err) => setSheetError(errText(err)))}>
                <ExternalLink aria-hidden="true" className="h-3.5 w-3.5" />Open in Browser
              </button>
            )}
          </div>
        </div>
      </Modal>
    </>
  );
}
