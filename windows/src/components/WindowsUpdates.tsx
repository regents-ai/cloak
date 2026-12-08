import { useEffect, useEffectEvent, useRef, useState } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { check, type Update } from "@tauri-apps/plugin-updater";
import { cloakIpc, isTauriRuntime } from "../lib/ipc";
import { updatesPausedTitle } from "../lib/navigation";
import { deviceNoun, updatesCheckingLabel, updatesHeading, type CloakPlatform } from "../lib/platform";
import { Switch } from "./Controls";
import { OutsideLink } from "./Feedback";
import type { SecurityProfile } from "../types/cloak";

export default function WindowsUpdates({ checkNow, onCheckStarted, onOpenSecuritySettings, checksAutomatically, updateAvailable, securityProfile = "privateCloud", platform = "windows" }: {
  checkNow: boolean; onCheckStarted: () => void; onOpenSecuritySettings?: () => void; checksAutomatically: boolean; updateAvailable: string | null; securityProfile?: SecurityProfile; platform?: CloakPlatform;
}) {
  const [version, setVersion] = useState(""), [available, setAvailable] = useState(""), [status, setStatus] = useState(""), [busy, setBusy] = useState(false);
  const mounted = useRef(false), running = useRef(false), candidate = useRef<Update | null>(null), sectionRef = useRef<HTMLElement | null>(null);
  const clearnetAllowed = securityProfile === "privateCloud";
  const pausedTitle = updatesPausedTitle(securityProfile);
  const blockedMessage = securityProfile === "localOnly"
    ? "Update checks connect directly over clearnet HTTPS and are paused while Local PC only is active. Switch Allowed connections to Cloud allowed to check for updates."
    : "Update checks connect directly over clearnet HTTPS and are paused while zkAPI only is active. Switch Allowed connections to Cloud allowed to check for updates.";

  useEffect(() => {
    mounted.current = true;
    if (isTauriRuntime()) void getVersion().then((v) => { if (mounted.current) setVersion(v); }).catch(() => {});
    return () => { mounted.current = false; void candidate.current?.close().catch(() => {}); candidate.current = null; };
  }, []);

  useEffect(() => {
    if (!clearnetAllowed && candidate.current) {
      void candidate.current.close().catch(() => {});
      candidate.current = null;
      setAvailable("");
    }
  }, [clearnetAllowed]);

  async function checkOrInstall() {
    if (!clearnetAllowed) { setStatus(blockedMessage); return; }
    if (running.current) return;
    running.current = true; setBusy(true);
    const update = candidate.current;
    try {
      if (update) {
        setStatus("Stopping local helpers and installing the update…");
        await cloakIpc.prepareForUpdate().catch(() => {});
        await update.downloadAndInstall();
      } else {
        setStatus(updatesCheckingLabel(platform));
        const next = await check({ timeout: 15000 });
        if (!mounted.current) { await next?.close(); return; }
        candidate.current = next; setAvailable(next?.version ?? "");
        setStatus(next ? `Version ${next.version} is available.` : "You’re up to date.");
      }
    } catch {
      if (!mounted.current) return;
      if (update) { await update.close().catch(() => {}); candidate.current = null; setAvailable(""); }
      setStatus(update ? "Cloak couldn’t verify or install the update. You can check again." : "Cloak couldn’t check for updates. Check your connection and try again.");
    } finally { running.current = false; if (mounted.current) setBusy(false); }
  }

  const startCheck = useEffectEvent(() => {
    onCheckStarted();
    sectionRef.current?.scrollIntoView({ behavior: "smooth", block: "nearest" });
    if (!clearnetAllowed) { setStatus(`${pausedTitle}. ${blockedMessage}`); return; }
    if (!candidate.current) void checkOrInstall();
  });
  useEffect(() => { if (checkNow) startCheck(); }, [checkNow]);
  const offerFound = useEffectEvent(() => { if (clearnetAllowed && isTauriRuntime() && !candidate.current) void checkOrInstall(); });
  useEffect(() => { if (updateAvailable) offerFound(); }, [updateAvailable]);

  return (
    <section ref={sectionRef} aria-labelledby="windows-updates-heading" className="cloak-card p-5 space-y-3">
      <h2 id="windows-updates-heading" className="text-[15px] font-semibold">{updatesHeading(platform)}</h2>
      {version && <p className="text-[13px]">Installed version {version}</p>}
      {!clearnetAllowed && (
        <div className="rounded-[8px] border border-hairline bg-subtle p-3 space-y-1 text-[12px]">
          <p className="font-semibold text-ink">{pausedTitle}</p>
          <p className="text-sec">{blockedMessage}</p>
          {onOpenSecuritySettings && (
            <button type="button" onClick={onOpenSecuritySettings} className="text-[12px] font-medium text-info underline underline-offset-2 cursor-pointer hover:opacity-80">Settings</button>
          )}
        </div>
      )}
      <div className="flex items-center justify-between gap-4">
        <div>
          <label htmlFor="check-updates-switch" className="text-[13.5px] font-medium block">Check automatically</label>
          <p className="mt-0.5 text-[12px] text-sec">
            Once a day, straight from this {deviceNoun(platform)}. Never shares chat data, and installs only when you choose.
            {platform === "linux" && " AppImage installs signed updates in place; .deb and .rpm packages update via your package manager or Releases."}
          </p>
        </div>
        <Switch id="check-updates-switch" label="Check automatically" checked={checksAutomatically && clearnetAllowed} disabled={!clearnetAllowed && !checksAutomatically}
          onChange={(on) => {
            if (on && !clearnetAllowed) { setStatus(blockedMessage); return; }
            void cloakIpc.updateSettings({ checkUpdatesAutomatically: on }).then(() => setStatus(""), (err) => setStatus(String(err)));
          }} />
      </div>
      <div className="flex flex-wrap items-center gap-2">
        <button type="button" className="cloak-btn-secondary" disabled={busy || !clearnetAllowed || !isTauriRuntime()} onClick={checkOrInstall}>{available ? "Install and restart" : "Check for updates"}</button>
        <OutsideLink href="https://github.com/regents-ai/cloak/releases" label="Changelog" />
      </div>
      <p role="status" aria-live="polite" className="min-h-[1lh] text-[13px]">{status}</p>
    </section>
  );
}
