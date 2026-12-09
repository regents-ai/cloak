import { useCallback, useEffect, useRef, useState } from "react";
import { ExternalLink, Globe, Laptop, QrCode, RefreshCw, ShieldCheck, Smartphone, Unlink } from "lucide-react";
import { Modal, StatusPill } from "./Controls";
import { CopyableField, CopyButton, QrCodeSvg, SectionCard, ShowMoreFooter, SubtlePanel, useQuoteCountdown } from "./primitives";
import { errText, formatCountdown, shortMiddle } from "../lib/format";
import { useKeyedAsync, usePolling } from "../lib/hooks";
import { cloakIpc } from "../lib/ipc";
import type { PendingDeviceLinkDto, RegentsAccountStatusDto, SecurityProfile } from "../types/cloak";

const POLL_FAIL: Record<string, string> = {
  denied: "The link request was declined. Generate a new code to try again.",
  expired: "This QR code expired. Generate a new code to continue.",
  consumed: "This QR code was already used. Generate a new code to retry.",
};
const DeviceIcon = ({ platform }: { platform: string }) => {
  const l = platform.toLowerCase(), Icon = l.includes("ios") || l.includes("android") || l.includes("phone") ? Smartphone : l.includes("web") ? Globe : Laptop;
  return <Icon aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />;
};

export function RegentsAccountCard({ securityProfile, onAnnounce }: { securityProfile: SecurityProfile; onAnnounce: (msg: string) => void }) {
  const [status, setStatus] = useState<RegentsAccountStatusDto | null>(null), [sheetOpen, setSheetOpen] = useState(false);
  const [pending, setPending] = useState<PendingDeviceLinkDto | null>(null), [sheetError, setSheetError] = useState<string | null>(null);
  const [devicesLimit, setDevicesLimit] = useState(50), [walletsLimit, setWalletsLimit] = useState(50);
  const act = useKeyedAsync(), pollingRef = useRef(false), linkSeqRef = useRef(0);

  const loadStatus = useCallback(async () => { try { setStatus(await cloakIpc.getRegentsAccountState()); } catch { /* keep last */ } }, []);
  useEffect(() => { void loadStatus(); if (securityProfile !== "privateCloud") { linkSeqRef.current += 1; setSheetOpen(false); setPending(null); setSheetError(null); } }, [securityProfile, loadStatus]);

  const { secondsLeft, expired: isExpired } = useQuoteCountdown(sheetOpen ? pending?.expiresAtUnix : null);
  usePolling(Boolean(sheetOpen && pending && !isExpired), pending ? Math.max(2000, Math.min(5000, pending.pollIntervalSeconds * 1000)) : 2000, async () => {
    if (pollingRef.current) return;
    const seq = linkSeqRef.current;
    pollingRef.current = true;
    try {
      const res = await cloakIpc.pollRegentsDeviceLink();
      if (linkSeqRef.current !== seq) return;
      setStatus(res.status);
      if (res.poll.state === "approved") { linkSeqRef.current += 1; setPending(null); setSheetOpen(false); setSheetError(null); onAnnounce("Regents Account connected."); }
      else if (POLL_FAIL[res.poll.state]) { setPending(null); setSheetError(POLL_FAIL[res.poll.state]); }
    } catch (err) {
      if (linkSeqRef.current !== seq) return;
      const msg = errText(err); if (msg.toLowerCase().includes("expired")) { setPending(null); setSheetError(msg); }
    } finally { pollingRef.current = false; }
  });

  const startLink = () => {
    const seq = ++linkSeqRef.current;
    void act.run("start", async () => {
      setSheetError(null);
      try {
        const next = await cloakIpc.startRegentsDeviceLink();
        if (linkSeqRef.current !== seq) { void cloakIpc.cancelRegentsDeviceLink().catch(() => {}); return; }
        setPending(next);
      } catch (err) { if (linkSeqRef.current === seq) { setPending(null); setSheetError(errText(err)); } }
    });
  };
  const closeSheet = () => { linkSeqRef.current += 1; setSheetOpen(false); setPending(null); setSheetError(null); void cloakIpc.cancelRegentsDeviceLink().catch(() => {}); };
  const runCard = (kind: "refresh" | "disconnect", fn: () => Promise<RegentsAccountStatusDto>, msg: string) => void act.run(kind, async () => { setStatus(await fn()); onAnnounce(msg); });
  const allowed = securityProfile === "privateCloud", account = status?.connected ? status.account : null;

  return (
    <>
      <SectionCard headingId="regents-account-heading" title="Regents Account" className="p-5 space-y-3.5"
        badge={<span className="rounded-full bg-subtle border border-hairline px-2 py-0.5 text-[11px] font-medium text-sec">Optional</span>}
        subtitle="Optionally link your Regents web and iOS account via Privy to discover paired devices and view linked wallet addresses. Local AI, Library, zkAPI, and local wallets never require an account."
        actions={status?.connected ? <StatusPill tone={allowed ? "green" : "amber"} icon={<ShieldCheck aria-hidden="true" className="h-3 w-3" />}>{allowed ? "Connected" : "Paused in this mode"}</StatusPill> : <StatusPill tone="neutral">Not connected</StatusPill>}>
        {!allowed && <SubtlePanel className="px-3 py-2 text-[12px] text-sec">{status?.profileNotice ?? "Switch Allowed connections to Cloud allowed to link a Regents Account. Zero background requests occur in this mode."}</SubtlePanel>}
        {account ? (
          <div className="space-y-3 pt-1">
            <SubtlePanel className="flex flex-wrap items-center justify-between gap-3 px-3.5 py-2.5">
              <div className="min-w-0 flex-1 space-y-0.5"><p className="truncate text-[13.5px] font-semibold" title={account.handle ? `@${account.handle}` : (account.displayName ?? "Regents Account")}>{account.handle ? `@${account.handle}` : (account.displayName ?? "Regents Account")}</p><p className="font-mono-cloak truncate text-[11.5px] text-muted" title={account.privyUserId}>{shortMiddle(account.privyUserId, 14, 8)}</p></div>
              <div className="flex shrink-0 items-center gap-2">
                <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={!allowed || act.isBusy("refresh") || act.isBusy("disconnect")} onClick={() => runCard("refresh", () => cloakIpc.refreshRegentsAccount(), "Refreshed Regents Account summary.")}><RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${act.isBusy("refresh") ? "animate-spin" : ""}`} />Refresh</button>
                <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={act.isBusy("disconnect")} onClick={() => runCard("disconnect", () => cloakIpc.disconnectRegentsAccount(), "Regents Account disconnected and local token removed.")}><Unlink aria-hidden="true" className="h-3.5 w-3.5" />{act.isBusy("disconnect") ? "Disconnecting…" : "Disconnect"}</button>
              </div>
            </SubtlePanel>
            {account.linkedDevices.length > 0 && (
              <div className="space-y-1.5">
                <p className="text-[12px] font-medium text-sec">Paired devices</p>
                <ul className="space-y-1">{account.linkedDevices.slice(0, devicesLimit).map((d) => <li key={d.deviceId} className="flex items-center justify-between gap-2 rounded-[6px] bg-subtle border border-hairline px-3 py-1.5 text-[12.5px]"><span className="inline-flex min-w-0 items-center gap-2 truncate"><DeviceIcon platform={d.platform} /><span className="truncate font-medium" title={d.label}>{d.label}</span></span><span className="shrink-0 text-[11.5px] capitalize text-muted">{d.platform}</span></li>)}</ul>
                <ShowMoreFooter shown={devicesLimit} total={account.linkedDevices.length} onMore={() => setDevicesLimit((n) => n + 50)} />
              </div>
            )}
            {account.linkedWallets.length > 0 && (
              <div className="space-y-1.5">
                <p className="text-[12px] font-medium text-sec">Linked Privy wallets (read-only)</p>
                <div className="space-y-1">{account.linkedWallets.slice(0, walletsLimit).map((w) => <CopyableField key={`${w.chainType}-${w.address}`} label={`${w.chainType} · Read-only`} value={w.address} display={shortMiddle(w.address, 10, 8)} onAnnounce={onAnnounce} />)}</div>
                <ShowMoreFooter shown={walletsLimit} total={account.linkedWallets.length} onMore={() => setWalletsLimit((n) => n + 50)} />
              </div>
            )}
            <p className="text-[11.5px] text-muted">Linked Privy credentials stay strictly separate from your Cloak Private Funds, zkAPI VM, and Local Library keys.</p>
          </div>
        ) : (
          <div className="flex flex-wrap items-center justify-between gap-3 pt-1">
            <span className="text-[12px] text-muted">Scan with Regents iOS or approve in your browser via Privy.</span>
            <button type="button" className="cloak-btn-secondary inline-flex shrink-0 items-center gap-1.5" disabled={!allowed} onClick={() => { setSheetOpen(true); startLink(); }}><QrCode aria-hidden="true" className="h-3.5 w-3.5" />Connect Regents Account…</button>
          </div>
        )}
        {act.error && <p role="alert" className="text-[12px] text-err">{act.error}</p>}
      </SectionCard>

      <Modal open={sheetOpen} title="Connect Regents Account" onClose={closeSheet} maxWidth="max-w-md">
        <div className="space-y-4">
          <p className="text-[12.5px] leading-relaxed text-sec">Scan this QR code in the Regents iOS app, or open the link in your browser to sign in with Privy. Each code is single-use and bound to this device.</p>
          {act.isBusy("start") ? <SubtlePanel className="flex h-[220px] flex-col items-center justify-center gap-2 rounded-[10px]"><RefreshCw aria-hidden="true" className="h-5 w-5 animate-spin" /><span className="text-[12.5px] text-sec">Creating device link challenge…</span></SubtlePanel>
            : pending && !isExpired ? (
              <div className="flex flex-col items-center gap-3.5">
                <QrCodeSvg value={pending.qrUrl} size={188} ariaLabel="QR code to connect your Regents Account" />
                <div className="flex flex-wrap items-center justify-center gap-2"><span className="font-mono-cloak break-all rounded-[6px] bg-subtle border border-strong px-3 py-1 text-[16px] font-semibold tracking-[0.12em]">{pending.shortCode}</span><CopyButton value={pending.shortCode} label="Copy" onAnnounce={onAnnounce} announceMsg="Copied pairing code" /></div>
                <div className="flex items-center gap-2 text-[12px] text-sec"><span>Waiting for approval</span><span aria-hidden="true">·</span><span className="tabular-nums font-medium">Expires in {formatCountdown(secondsLeft)}</span></div>
              </div>
            ) : <SubtlePanel className="p-4 text-center space-y-2.5"><p className="text-[12.5px] text-sec">{sheetError ?? "This device link code expired."}</p><button type="button" className="cloak-btn-primary inline-flex items-center gap-1.5" onClick={startLink}><RefreshCw aria-hidden="true" className="h-3.5 w-3.5" />Generate New Code</button></SubtlePanel>}
          {sheetError && pending && !isExpired && <p role="alert" className="text-center text-[12px] text-err">{sheetError}</p>}
          <p className="text-[11.5px] leading-relaxed text-muted">Requested v1 scopes: identity, paired device discovery, and read-only wallet addresses. Cloak never grants Privy access to your Cloak Private Funds, zkAPI VM, or Library keys.</p>
          <div className="flex items-center justify-end gap-2 pt-1">
            <button type="button" className="cloak-btn-secondary" onClick={closeSheet} data-autofocus>Cancel</button>
            {pending && !isExpired && <button type="button" className="cloak-btn-primary inline-flex items-center gap-1.5" onClick={() => void cloakIpc.openRegentsDeviceLinkBrowser().catch((err) => setSheetError(errText(err)))}><ExternalLink aria-hidden="true" className="h-3.5 w-3.5" />Open in Browser</button>}
          </div>
        </div>
      </Modal>
    </>
  );
}
