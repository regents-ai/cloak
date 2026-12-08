import { useEffect, useEffectEvent, useRef, useState } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { check, type Update } from "@tauri-apps/plugin-updater";
import { cloakIpc, isTauriRuntime } from "../lib/ipc";
import {
  deviceNoun,
  updatesCheckingLabel,
  updatesHeading,
  type CloakPlatform,
} from "../lib/platform";
import { Switch } from "./Controls";
import { OutsideLink } from "./Feedback";
import type { SecurityProfile } from "../types/cloak";

interface WindowsUpdatesProps {
  /** Check now, as the tray's Check for Updates… asks; an update already found is kept. */
  checkNow: boolean;
  onCheckStarted: () => void;
  /** Cloak looks for an update once a day. */
  checksAutomatically: boolean;
  /** The version the daily check found; the card then fetches it, ready to install. */
  updateAvailable: string | null;
  /** Active security profile; clearnet update checks are allowed only under Cloud allowed. */
  securityProfile?: SecurityProfile;
  /** Host platform used to tailor headings and Linux package-manager guidance. */
  platform?: CloakPlatform;
}

export default function WindowsUpdates({
  checkNow,
  onCheckStarted,
  checksAutomatically,
  updateAvailable,
  securityProfile = "privateCloud",
  platform = "windows",
}: WindowsUpdatesProps) {
  const [version, setVersion] = useState("");
  const [available, setAvailable] = useState("");
  const [status, setStatus] = useState("");
  const [busy, setBusy] = useState(false);
  const mounted = useRef(false);
  const running = useRef(false);
  const candidate = useRef<Update | null>(null);
  const clearnetAllowed = securityProfile === "privateCloud";
  const blockedMessage = securityProfile === "localOnly"
    ? "Update checks are disabled in Local PC only mode."
    : "Direct clearnet update checks are blocked under zkAPI only. Switch Allowed connections to Cloud allowed in General.";

  useEffect(() => {
    mounted.current = true;
    if (isTauriRuntime()) void getVersion().then(value => {
      if (mounted.current) setVersion(value);
    }).catch(() => {});
    return () => {
      mounted.current = false;
      void candidate.current?.close().catch(() => {});
      candidate.current = null;
    };
  }, []);

  useEffect(() => {
    if (!clearnetAllowed && candidate.current) {
      void candidate.current.close().catch(() => {});
      candidate.current = null;
      setAvailable("");
    }
  }, [clearnetAllowed]);

  async function checkOrInstall() {
    if (!clearnetAllowed) {
      setStatus(blockedMessage);
      return;
    }
    if (running.current) return;
    running.current = true;
    setBusy(true);
    const update = candidate.current;
    try {
      if (update) {
        setStatus("Stopping local helpers and installing the update…");
        await cloakIpc.prepareForUpdate().catch(() => {});
        await update.downloadAndInstall();
      } else {
        setStatus(updatesCheckingLabel(platform));
        const next = await check({ timeout: 15000 });
        if (!mounted.current) {
          await next?.close();
          return;
        }
        candidate.current = next;
        setAvailable(next?.version ?? "");
        setStatus(next ? `Version ${next.version} is available.` : "You’re up to date.");
      }
    } catch {
      if (!mounted.current) return;
      if (update) {
        await update.close().catch(() => {});
        candidate.current = null;
        setAvailable("");
      }
      setStatus(update ? "Cloak couldn’t verify or install the update. You can check again." :
        "Cloak couldn’t check for updates. Check your connection and try again.");
    } finally {
      running.current = false;
      if (mounted.current) setBusy(false);
    }
  }

  async function changeChecksAutomatically(on: boolean) {
    if (on && !clearnetAllowed) {
      setStatus(blockedMessage);
      return;
    }
    try {
      await cloakIpc.updateSettings({ checkUpdatesAutomatically: on });
      setStatus("");
    } catch (err) {
      setStatus(String(err));
    }
  }

  const startCheck = useEffectEvent(() => {
    onCheckStarted();
    if (!clearnetAllowed) {
      setStatus(blockedMessage);
      return;
    }
    if (!candidate.current) void checkOrInstall();
  });

  useEffect(() => {
    if (checkNow) startCheck();
  }, [checkNow]);

  // The daily check found an update: fetch it here so Install and restart can take it.
  const offerFound = useEffectEvent(() => {
    if (clearnetAllowed && isTauriRuntime() && !candidate.current) void checkOrInstall();
  });

  useEffect(() => {
    if (updateAvailable) offerFound();
  }, [updateAvailable]);

  return <section aria-labelledby="windows-updates-heading" className="cloak-card p-5 space-y-3">
    <h2 id="windows-updates-heading" className="text-[15px] font-semibold">{updatesHeading(platform)}</h2>
    {version && <p className="text-[13px]">Installed version {version}</p>}
    {!clearnetAllowed && <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>{blockedMessage}</p>}
    <div className="flex items-center justify-between gap-4">
      <div>
        <label htmlFor="check-updates-switch" className="text-[13.5px] font-medium block">
          Check automatically
        </label>
        <p className="mt-0.5 text-[12px]" style={{ color: "var(--text-secondary)" }}>
          Once a day, straight from this {deviceNoun(platform)}. Never shares chat data, and installs only when you choose.
          {platform === "linux" && " AppImage installs signed updates in place; .deb and .rpm packages update via your package manager or Releases."}
        </p>
      </div>
      <Switch
        id="check-updates-switch"
        label="Check automatically"
        checked={checksAutomatically && clearnetAllowed}
        disabled={!clearnetAllowed && !checksAutomatically}
        onChange={on => void changeChecksAutomatically(on)}
      />
    </div>
    <div className="flex flex-wrap items-center gap-2">
      <button type="button" className="cloak-btn-secondary" disabled={busy || !clearnetAllowed || !isTauriRuntime()} onClick={checkOrInstall}>
        {available ? "Install and restart" : "Check for updates"}
      </button>
      <OutsideLink href="https://github.com/regents-ai/cloak/releases" label="Changelog" />
    </div>
    <p role="status" aria-live="polite" className="min-h-[1lh] text-[13px]">{status}</p>
  </section>;
}
