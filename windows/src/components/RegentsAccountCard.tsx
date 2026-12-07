import { useCallback, useEffect, useMemo, useState } from "react";
import {
  Check,
  Copy,
  ExternalLink,
  Globe,
  Laptop,
  QrCode,
  RefreshCw,
  ShieldCheck,
  Smartphone,
  Unlink,
} from "lucide-react";
import { Modal, StatusPill } from "./Controls";
import { cloakIpc } from "../lib/ipc";
import { encodeQrCode, qrMatrixToSvgPath } from "../lib/qrCode";
import type {
  PendingDeviceLinkDto,
  RegentsAccountStatusDto,
  SecurityProfile,
} from "../types/cloak";

interface RegentsAccountCardProps {
  securityProfile: SecurityProfile;
  onAnnounce: (msg: string) => void;
}

function formatCountdown(seconds: number): string {
  const clamped = Math.max(0, Math.floor(seconds));
  const mins = Math.floor(clamped / 60);
  const secs = clamped % 60;
  return `${mins}:${String(secs).padStart(2, "0")}`;
}

function truncateMiddle(value: string, head = 8, tail = 6): string {
  if (value.length <= head + tail + 1) return value;
  return `${value.slice(0, head)}…${value.slice(-tail)}`;
}

function DevicePlatformIcon({ platform }: { platform: string }) {
  const lower = platform.toLowerCase();
  if (lower.includes("ios") || lower.includes("android") || lower.includes("phone")) {
    return <Smartphone aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />;
  }
  if (lower.includes("web")) {
    return <Globe aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />;
  }
  return <Laptop aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />;
}

function QrSvg({ value }: { value: string }) {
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
        className="flex h-[196px] w-[196px] items-center justify-center rounded-[10px] bg-white p-3 text-center text-[12px] text-neutral-600"
        role="img"
        aria-label="QR code unavailable; use the short code or Open in Browser"
      >
        Use the short code or Open in Browser below.
      </div>
    );
  }

  return (
    <div
      className="inline-flex items-center justify-center rounded-[10px] bg-white p-3 shadow-xs"
      style={{ border: "1px solid rgba(0, 0, 0, 0.08)" }}
    >
      <svg
        width={188}
        height={188}
        viewBox={`0 0 ${rendered.viewBoxSize} ${rendered.viewBoxSize}`}
        shapeRendering="crispEdges"
        role="img"
        aria-label="QR code to connect your Regents Account"
      >
        <rect width={rendered.viewBoxSize} height={rendered.viewBoxSize} fill="#ffffff" />
        <path d={rendered.pathData} fill="#111111" />
      </svg>
    </div>
  );
}

export function RegentsAccountCard({
  securityProfile,
  onAnnounce,
}: RegentsAccountCardProps) {
  const [status, setStatus] = useState<RegentsAccountStatusDto | null>(null);
  const [sheetOpen, setSheetOpen] = useState(false);
  const [pending, setPending] = useState<PendingDeviceLinkDto | null>(null);
  const [starting, setStarting] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [disconnecting, setDisconnecting] = useState(false);
  const [sheetError, setSheetError] = useState<string | null>(null);
  const [cardError, setCardError] = useState<string | null>(null);
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const [nowUnix, setNowUnix] = useState(() => Math.floor(Date.now() / 1000));

  const loadStatus = useCallback(async () => {
    try {
      const next = await cloakIpc.getRegentsAccountState();
      setStatus(next);
    } catch {
      // Keep last known local status.
    }
  }, []);

  // Re-read strictly local status whenever SecurityProfile changes (zero network calls).
  useEffect(() => {
    void loadStatus();
    if (securityProfile !== "privateCloud") {
      setSheetOpen(false);
      setPending(null);
      setSheetError(null);
    }
  }, [securityProfile, loadStatus]);

  // Countdown tick while QR challenge modal is open.
  useEffect(() => {
    if (!sheetOpen || !pending) return;
    setNowUnix(Math.floor(Date.now() / 1000));
    const timer = window.setInterval(() => {
      setNowUnix(Math.floor(Date.now() / 1000));
    }, 1000);
    return () => window.clearInterval(timer);
  }, [sheetOpen, pending]);

  // Automatic polling while QR challenge is active and unexpired.
  useEffect(() => {
    if (!sheetOpen || !pending) return;
    let active = true;
    const intervalMs = Math.max(2000, Math.min(5000, pending.pollIntervalSeconds * 1000));

    const pollOnce = async () => {
      try {
        const res = await cloakIpc.pollRegentsDeviceLink();
        if (!active) return;
        setStatus(res.status);
        if (res.poll.state === "approved") {
          setPending(null);
          setSheetOpen(false);
          setSheetError(null);
          onAnnounce("Regents Account connected.");
        } else if (res.poll.state === "denied") {
          setPending(null);
          setSheetError("The link request was declined. Generate a new code to try again.");
        } else if (res.poll.state === "expired") {
          setPending(null);
          setSheetError("This QR code expired. Generate a new code to continue.");
        } else if (res.poll.state === "consumed") {
          setPending(null);
          setSheetError("This QR code was already used. Generate a new code to retry.");
        }
      } catch (err) {
        if (!active) return;
        const msg = err instanceof Error ? err.message : String(err);
        if (msg.toLowerCase().includes("expired")) {
          setPending(null);
          setSheetError(msg);
        }
      }
    };

    const timer = window.setInterval(() => {
      void pollOnce();
    }, intervalMs);
    return () => {
      active = false;
      window.clearInterval(timer);
    };
  }, [sheetOpen, pending, onAnnounce]);

  const startLink = useCallback(async () => {
    setStarting(true);
    setSheetError(null);
    setCardError(null);
    try {
      const challenge = await cloakIpc.startRegentsDeviceLink();
      setPending(challenge);
      setNowUnix(Math.floor(Date.now() / 1000));
    } catch (err) {
      setPending(null);
      setSheetError(err instanceof Error ? err.message : String(err));
    } finally {
      setStarting(false);
    }
  }, []);

  const openConnectSheet = () => {
    setSheetOpen(true);
    void startLink();
  };

  const closeConnectSheet = useCallback(() => {
    setSheetOpen(false);
    setPending(null);
    setSheetError(null);
    void cloakIpc.cancelRegentsDeviceLink();
  }, []);

  const openInBrowser = async () => {
    setSheetError(null);
    try {
      await cloakIpc.openRegentsDeviceLinkBrowser();
    } catch (err) {
      setSheetError(err instanceof Error ? err.message : String(err));
    }
  };

  const handleRefresh = async () => {
    setRefreshing(true);
    setCardError(null);
    try {
      const next = await cloakIpc.refreshRegentsAccount();
      setStatus(next);
      onAnnounce("Refreshed Regents Account summary.");
    } catch (err) {
      setCardError(err instanceof Error ? err.message : String(err));
    } finally {
      setRefreshing(false);
    }
  };

  const handleDisconnect = async () => {
    setDisconnecting(true);
    setCardError(null);
    try {
      const next = await cloakIpc.disconnectRegentsAccount();
      setStatus(next);
      onAnnounce("Regents Account disconnected and local token removed.");
    } catch (err) {
      setCardError(err instanceof Error ? err.message : String(err));
    } finally {
      setDisconnecting(false);
    }
  };

  const copyText = async (key: string, text: string, label: string) => {
    try {
      await navigator.clipboard.writeText(text);
      setCopiedKey(key);
      onAnnounce(`Copied ${label}.`);
      window.setTimeout(() => {
        setCopiedKey((curr) => (curr === key ? null : curr));
      }, 1800);
    } catch {
      onAnnounce(`Could not copy ${label}.`);
    }
  };

  const allowed = securityProfile === "privateCloud";
  const connected = status?.connected ?? false;
  const account = status?.account ?? null;
  const secondsLeft = pending ? Math.max(0, pending.expiresAtUnix - nowUnix) : 0;
  const isExpired = pending !== null && secondsLeft === 0;

  return (
    <>
      <section aria-labelledby="regents-account-heading" className="cloak-card p-5 space-y-3.5">
        <div className="flex items-start justify-between gap-3">
          <div className="space-y-1">
            <div className="flex items-center gap-2">
              <h2 id="regents-account-heading" className="text-[15px] font-semibold tracking-tight">
                Regents Account
              </h2>
              <span
                className="rounded-full px-2 py-0.5 text-[11px] font-medium"
                style={{
                  background: "var(--bg-card-subtle)",
                  color: "var(--text-secondary)",
                  border: "1px solid var(--border-hairline)",
                }}
              >
                Optional
              </span>
            </div>
            <p className="text-[12.5px] leading-relaxed" style={{ color: "var(--text-secondary)" }}>
              Optionally link your Regents web and iOS account via Privy to discover paired devices
              and view linked wallet addresses. Local AI, Library, zkAPI, and local wallets never
              require an account.
            </p>
          </div>
          <div className="shrink-0 whitespace-nowrap">
            {connected ? (
              <StatusPill
                tone={allowed ? "green" : "amber"}
                icon={<ShieldCheck aria-hidden="true" className="h-3 w-3" />}
              >
                {allowed ? "Connected" : "Paused in this mode"}
              </StatusPill>
            ) : (
              <StatusPill tone="neutral">Not connected</StatusPill>
            )}
          </div>
        </div>

        {!allowed && (
          <p
            className="rounded-[8px] px-3 py-2 text-[12px]"
            style={{
              background: "var(--bg-card-subtle)",
              color: "var(--text-secondary)",
              border: "1px solid var(--border-hairline)",
            }}
          >
            {status?.profileNotice ??
              "Switch Allowed connections to Cloud allowed to link a Regents Account. Zero background requests occur in this mode."}
          </p>
        )}

        {connected && account ? (
          <div className="space-y-3 pt-1">
            <div
              className="flex flex-wrap items-center justify-between gap-3 rounded-[8px] px-3.5 py-2.5"
              style={{
                background: "var(--bg-card-subtle)",
                border: "1px solid var(--border-hairline)",
              }}
            >
              <div className="min-w-0 space-y-0.5">
                <p className="truncate text-[13.5px] font-semibold">
                  {account.handle ? `@${account.handle}` : (account.displayName ?? "Regents Account")}
                </p>
                <p className="font-mono-cloak truncate text-[11.5px]" style={{ color: "var(--text-muted)" }}>
                  {truncateMiddle(account.privyUserId, 14, 8)}
                </p>
              </div>
              <div className="flex shrink-0 items-center gap-2">
                <button
                  type="button"
                  className="cloak-btn-secondary inline-flex items-center gap-1.5"
                  disabled={!allowed || refreshing || disconnecting}
                  onClick={() => void handleRefresh()}
                >
                  <RefreshCw
                    aria-hidden="true"
                    className={`h-3.5 w-3.5 ${refreshing ? "animate-spin" : ""}`}
                  />
                  Refresh
                </button>
                <button
                  type="button"
                  className="cloak-btn-secondary inline-flex items-center gap-1.5"
                  disabled={disconnecting}
                  onClick={() => void handleDisconnect()}
                >
                  <Unlink aria-hidden="true" className="h-3.5 w-3.5" />
                  {disconnecting ? "Disconnecting…" : "Disconnect"}
                </button>
              </div>
            </div>

            {account.linkedDevices.length > 0 && (
              <div className="space-y-1.5">
                <p className="text-[12px] font-medium" style={{ color: "var(--text-secondary)" }}>
                  Paired devices
                </p>
                <ul className="space-y-1">
                  {account.linkedDevices.map((dev) => (
                    <li
                      key={dev.deviceId}
                      className="flex items-center justify-between gap-2 rounded-[6px] px-3 py-1.5 text-[12.5px]"
                      style={{
                        background: "var(--bg-card-subtle)",
                        border: "1px solid var(--border-hairline)",
                      }}
                    >
                      <span className="inline-flex min-w-0 items-center gap-2 truncate">
                        <DevicePlatformIcon platform={dev.platform} />
                        <span className="truncate font-medium">{dev.label}</span>
                      </span>
                      <span className="text-[11.5px] capitalize" style={{ color: "var(--text-muted)" }}>
                        {dev.platform}
                      </span>
                    </li>
                  ))}
                </ul>
              </div>
            )}

            {account.linkedWallets.length > 0 && (
              <div className="space-y-1.5">
                <p className="text-[12px] font-medium" style={{ color: "var(--text-secondary)" }}>
                  Linked Privy wallets (read-only)
                </p>
                <ul className="space-y-1">
                  {account.linkedWallets.map((wallet) => {
                    const key = `wallet-${wallet.address}`;
                    return (
                      <li
                        key={`${wallet.chainType}-${wallet.address}`}
                        className="flex items-center justify-between gap-2 rounded-[6px] px-3 py-1.5 text-[12px]"
                        style={{
                          background: "var(--bg-card-subtle)",
                          border: "1px solid var(--border-hairline)",
                        }}
                      >
                        <div className="min-w-0">
                          <span className="font-mono-cloak text-[12px]">
                            {truncateMiddle(wallet.address, 10, 8)}
                          </span>
                          <span className="ml-2 text-[11px]" style={{ color: "var(--text-muted)" }}>
                            {wallet.chainType} · Read-only
                          </span>
                        </div>
                        <button
                          type="button"
                          className="cloak-btn-secondary inline-flex items-center gap-1 px-2 py-0.5 text-[11px]"
                          onClick={() => void copyText(key, wallet.address, "wallet address")}
                        >
                          {copiedKey === key ? (
                            <Check aria-hidden="true" className="h-3 w-3" />
                          ) : (
                            <Copy aria-hidden="true" className="h-3 w-3" />
                          )}
                          {copiedKey === key ? "Copied" : "Copy"}
                        </button>
                      </li>
                    );
                  })}
                </ul>
              </div>
            )}

            <p className="text-[11.5px]" style={{ color: "var(--text-muted)" }}>
              Linked Privy credentials stay strictly separate from your Shielded Wallet, zkAPI VM,
              and Local Library keys.
            </p>
          </div>
        ) : (
          <div className="flex items-center justify-between gap-3 pt-1">
            <span className="text-[12px]" style={{ color: "var(--text-muted)" }}>
              Scan with Regents iOS or approve in your browser via Privy.
            </span>
            <button
              type="button"
              className="cloak-btn-secondary inline-flex shrink-0 items-center gap-1.5"
              disabled={!allowed}
              onClick={openConnectSheet}
            >
              <QrCode aria-hidden="true" className="h-3.5 w-3.5" />
              Connect Regents Account…
            </button>
          </div>
        )}

        {cardError && (
          <p role="alert" className="text-[12px]" style={{ color: "var(--status-red)" }}>
            {cardError}
          </p>
        )}
      </section>

      <Modal
        open={sheetOpen}
        title="Connect Regents Account"
        onClose={closeConnectSheet}
        maxWidth="max-w-md"
      >
        <div className="space-y-4">
          <p className="text-[12.5px] leading-relaxed" style={{ color: "var(--text-secondary)" }}>
            Scan this QR code in the Regents iOS app, or open the link in your browser to sign in
            with Privy. Each code is single-use and bound to this device.
          </p>

          {starting ? (
            <div
              className="flex h-[220px] flex-col items-center justify-center gap-2 rounded-[10px]"
              style={{
                background: "var(--bg-card-subtle)",
                border: "1px solid var(--border-hairline)",
              }}
            >
              <RefreshCw aria-hidden="true" className="h-5 w-5 animate-spin" />
              <span className="text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
                Creating device link challenge…
              </span>
            </div>
          ) : pending && !isExpired ? (
            <div className="flex flex-col items-center gap-3.5">
              <QrSvg value={pending.qrUrl} />

              <div className="flex items-center gap-2">
                <span
                  className="font-mono-cloak rounded-[6px] px-3 py-1 text-[16px] font-semibold tracking-[0.12em]"
                  style={{
                    background: "var(--bg-card-subtle)",
                    border: "1px solid var(--border-strong)",
                  }}
                >
                  {pending.shortCode}
                </span>
                <button
                  type="button"
                  className="cloak-btn-secondary inline-flex items-center gap-1"
                  onClick={() => void copyText("short-code", pending.shortCode, "pairing code")}
                >
                  {copiedKey === "short-code" ? (
                    <Check aria-hidden="true" className="h-3.5 w-3.5" />
                  ) : (
                    <Copy aria-hidden="true" className="h-3.5 w-3.5" />
                  )}
                  {copiedKey === "short-code" ? "Copied" : "Copy"}
                </button>
              </div>

              <div className="flex items-center gap-2 text-[12px]" style={{ color: "var(--text-secondary)" }}>
                <span>Waiting for approval</span>
                <span aria-hidden="true">·</span>
                <span className="tabular-nums font-medium">
                  Expires in {formatCountdown(secondsLeft)}
                </span>
              </div>
            </div>
          ) : (
            <div
              className="rounded-[8px] p-4 text-center space-y-2.5"
              style={{
                background: "var(--bg-card-subtle)",
                border: "1px solid var(--border-hairline)",
              }}
            >
              <p className="text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
                {sheetError ?? "This device link code expired."}
              </p>
              <button
                type="button"
                className="cloak-btn-primary inline-flex items-center gap-1.5"
                onClick={() => void startLink()}
              >
                <RefreshCw aria-hidden="true" className="h-3.5 w-3.5" />
                Generate New Code
              </button>
            </div>
          )}

          {sheetError && pending && !isExpired && (
            <p role="alert" className="text-center text-[12px]" style={{ color: "var(--status-red)" }}>
              {sheetError}
            </p>
          )}

          <p className="text-[11.5px] leading-relaxed" style={{ color: "var(--text-muted)" }}>
            Requested v1 scopes: identity, paired device discovery, and read-only wallet addresses.
            Cloak never grants Privy access to your Shielded Wallet, zkAPI VM, or Library keys.
          </p>

          <div className="flex items-center justify-end gap-2 pt-1">
            <button
              type="button"
              className="cloak-btn-secondary"
              onClick={closeConnectSheet}
              data-autofocus
            >
              Cancel
            </button>
            {pending && !isExpired && (
              <button
                type="button"
                className="cloak-btn-primary inline-flex items-center gap-1.5"
                onClick={() => void openInBrowser()}
              >
                <ExternalLink aria-hidden="true" className="h-3.5 w-3.5" />
                Open in Browser
              </button>
            )}
          </div>
        </div>
      </Modal>
    </>
  );
}
