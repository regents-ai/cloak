import { useEffect, useEffectEvent, useRef, useState } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { check, type Update } from "@tauri-apps/plugin-updater";
import { cloakIpc, isTauriRuntime } from "../lib/ipc";
import { updatesPausedTitle } from "../lib/navigation";
import { deviceNoun, updatesCheckingLabel, updatesHeading, type CloakPlatform } from "../lib/platform";
import { SubtlePanel, ToggleRow } from "./primitives";
import { OutsideLink } from "./Feedback";
import type { SecurityProfile } from "../types/cloak";

export default function WindowsUpdates({ checkNow, onCheckStarted, onOpenSecuritySettings, checksAutomatically, updateAvailable, securityProfile = "privateCloud", platform = "windows" }: {
  checkNow: boolean; onCheckStarted: () => void; onOpenSecuritySettings?: () => void; checksAutomatically: boolean; updateAvailable: string | null; securityProfile?: SecurityProfile; platform?: CloakPlatform;
}) {
  const [version, setVersion] = useState(""), [available, setAvailable] = useState(""), [status, setStatus] = useState(""), [busy, setBusy] = useState(false);
  const mounted = useRef(false), running = useRef(false), candidate = useRef<Update | null>(null), sectionRef = useRef<HTMLElement | null>(null);
  const clearnetAllowed = securityProfile === "privateCloud", clearnetAllowedRef = useRef(clearnetAllowed), pausedTitle = updatesPausedTitle(securityProfile);
  clearnetAllowedRef.current = clearnetAllowed;
  const blockedMessage = `Update checks connect directly over clearnet HTTPS and are paused while ${securityProfile === "localOnly" ? "Local PC only" : "zkAPI only"} is active. Switch Allowed connections to Cloud allowed to check for updates.`;

  useEffect(() => {
    mounted.current = true;
    if (isTauriRuntime()) void getVersion().then((v) => mounted.current && setVersion(v)).catch(() => {});
    return () => { mounted.current = false; void candidate.current?.close().catch(() => {}); candidate.current = null; };
  }, []);
  useEffect(() => { if (!clearnetAllowed && candidate.current) { void candidate.current.close().catch(() => {}); candidate.current = null; setAvailable(""); } }, [clearnetAllowed]);

  async function checkOrInstall() {
    if (!clearnetAllowed) return setStatus(blockedMessage);
    if (running.current) return;
    running.current = true; setBusy(true);
    const update = candidate.current;
    let helpersStopped = false;
    try {
      if (update) {
        setStatus("Downloading and verifying the update…");
        await update.download();
        if (!mounted.current || !clearnetAllowedRef.current) { await update.close().catch(() => {}); candidate.current = null; if (mounted.current) setAvailable(""); return; }
        setStatus("Stopping local helpers and installing the update…");
        helpersStopped = true;
        await cloakIpc.prepareForUpdate();
        await update.install();
        candidate.current = null;
        if (mounted.current) {
          setAvailable("");
          setStatus(platform === "linux" ? "Update installed. Local helpers were stopped — quit and reopen Cloak to run the new version." : "Update installed. Restarting Cloak…");
        }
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
      setStatus(update ? (helpersStopped ? "Cloak couldn’t verify or install the update. Local helpers (Tor, VM, local models) were stopped — restart them or reopen Cloak." : "Cloak couldn’t download the update. Running services weren’t stopped; you can check again.") : "Cloak couldn’t check for updates. Check your connection and try again.");
    } finally { running.current = false; if (mounted.current) setBusy(false); }
  }

  const startCheck = useEffectEvent(() => {
    onCheckStarted(); sectionRef.current?.scrollIntoView({ behavior: "smooth", block: "nearest" });
    if (!clearnetAllowed) return setStatus(`${pausedTitle}. ${blockedMessage}`);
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
        <SubtlePanel className="space-y-1 text-[12px]">
          <p className="font-semibold text-ink">{pausedTitle}</p><p className="text-sec">{blockedMessage}</p>
          {onOpenSecuritySettings && <button type="button" onClick={onOpenSecuritySettings} className="text-[12px] font-medium text-info underline underline-offset-2 cursor-pointer hover:opacity-80">Settings</button>}
        </SubtlePanel>
      )}
      <ToggleRow title="Check automatically" checked={checksAutomatically && clearnetAllowed} disabled={!clearnetAllowed && !checksAutomatically}
        description={`Once a day, straight from this ${deviceNoun(platform)}. Never shares chat data, and installs only when you choose.${platform === "linux" ? " AppImage installs signed updates in place (quit and reopen to apply); .deb and .rpm packages update via your package manager or Releases." : ""}`}
        onChange={(on) => { if (on && !clearnetAllowed) return setStatus(blockedMessage); void cloakIpc.updateSettings({ checkUpdatesAutomatically: on }).then(() => setStatus(""), (err) => setStatus(String(err))); }} />
      <div className="flex flex-wrap items-center gap-2">
        <button type="button" className="cloak-btn-secondary" disabled={busy || !clearnetAllowed || !isTauriRuntime()} onClick={checkOrInstall}>{available ? (platform === "linux" ? "Install update" : "Install and restart") : "Check for updates"}</button>
        <OutsideLink href="https://github.com/regents-ai/cloak/releases" label="https://github.com/regents-ai/cloak/releases" />
      </div>
      <p role="status" aria-live="polite" className="min-h-[1lh] text-[13px]">{status}</p>
    </section>
  );
}
