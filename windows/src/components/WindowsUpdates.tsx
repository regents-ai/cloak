import { useEffect, useEffectEvent, useRef, useState } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { check, type Update } from "@tauri-apps/plugin-updater";
import { cloakIpc, isTauriRuntime } from "../lib/ipc";
import { useAsyncAction } from "../lib/hooks";
import { updatesPausedTitle } from "../lib/navigation";
import { deviceNoun, updatesCheckingLabel, updatesHeading, type CloakPlatform } from "../lib/platform";
import { SubtlePanel, ToggleRow } from "./primitives";
import { OutsideLink } from "./Feedback";
import type { AppStateSnapshot, SecurityProfile } from "../types/cloak";

const releasesUrl = "https://github.com/regents-ai/cloak/releases";

type UpdateProps = {
  onStateUpdated: (next: AppStateSnapshot) => void;
  checkNow: boolean; onCheckStarted: () => void; onOpenSecuritySettings?: () => void; checksAutomatically: boolean; updateAvailable: string | null; securityProfile?: SecurityProfile; platform?: CloakPlatform;
};

export default function WindowsUpdates(props: UpdateProps) {
  const { platform = "windows", checkNow, onCheckStarted } = props;
  const [version, setVersion] = useState("");
  const sectionRef = useRef<HTMLElement | null>(null);
  useEffect(() => {
    if (isTauriRuntime()) void getVersion().then(setVersion).catch(() => {});
  }, []);
  const showUpdates = useEffectEvent(() => {
    onCheckStarted();
    sectionRef.current?.focus({ preventScroll: true });
    sectionRef.current?.scrollIntoView({ block: "start" });
  });
  useEffect(() => { if (checkNow) showUpdates(); }, [checkNow]);

  return (
    <section ref={sectionRef} tabIndex={-1} aria-labelledby="windows-updates-heading" className="cloak-card scroll-mt-4 p-5 space-y-3">
      <h2 id="windows-updates-heading" className="text-[15px] font-semibold">{updatesHeading(platform)}</h2>
      {version && <p className="text-[13px] [overflow-wrap:anywhere]">Installed version {version}</p>}
      {platform === "linux" ? (
        <div dir="auto" className="space-y-2 text-[13px] text-sec [overflow-wrap:anywhere]">
          <p>Linux updates are manual. Download the latest Linux package for your processor from GitHub Releases, then quit Cloak.</p>
          <OutsideLink href={releasesUrl} label={releasesUrl} />
          <p><strong>.deb or .rpm</strong> — Install the downloaded package with your package manager, then reopen Cloak.</p>
          <p><strong>AppImage (x64)</strong> — Replace the old file, mark the new one executable and open it.</p>
        </div>
      ) : <AutomaticUpdates {...props} />}
    </section>
  );
}

function AutomaticUpdates({ checkNow, onStateUpdated, onOpenSecuritySettings, checksAutomatically, updateAvailable, securityProfile = "privateCloud", platform = "windows" }: UpdateProps) {
  const [available, setAvailable] = useState(""), [status, setStatus] = useState(""), [busy, setBusy] = useState(false);
  const preference = useAsyncAction(async (on: boolean) => onStateUpdated(await cloakIpc.updateSettings({ checkUpdatesAutomatically: on })));
  const mounted = useRef(false), running = useRef(false), candidate = useRef<Update | null>(null);
  const clearnetAllowed = securityProfile === "privateCloud", clearnetAllowedRef = useRef(clearnetAllowed), pausedTitle = updatesPausedTitle(securityProfile);
  clearnetAllowedRef.current = clearnetAllowed;
  const blockedMessage = `Update checks connect directly over clearnet HTTPS and are paused while ${securityProfile === "localOnly" ? "Local PC only" : "zkAPI only"} is active. Switch Allowed connections to Cloud allowed to check for updates.`;

  useEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; void candidate.current?.close().catch(() => {}); candidate.current = null; };
  }, []);
  useEffect(() => {
    if (!clearnetAllowed) {
      void candidate.current?.close().catch(() => {});
      candidate.current = null;
      setAvailable("");
      setStatus("");
    }
  }, [clearnetAllowed]);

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
          setStatus("Update installed. Restarting Cloak…");
        }
      } else {
        setStatus(updatesCheckingLabel(platform));
        const next = await check({ timeout: 15000 });
        if (!mounted.current || !clearnetAllowedRef.current) { await next?.close(); return; }
        candidate.current = next; setAvailable(next?.version ?? "");
        setStatus(next ? `Version ${next.version} is available.` : "You’re up to date.");
      }
    } catch {
      if (!mounted.current || (!update && !clearnetAllowedRef.current)) return;
      if (update) { await update.close().catch(() => {}); candidate.current = null; setAvailable(""); }
      setStatus(update ? (helpersStopped ? "Cloak couldn’t verify or install the update. Local helpers (Tor, VM, local models) were stopped — restart them or reopen Cloak." : "Cloak couldn’t download the update. Running services weren’t stopped; you can check again.") : "Cloak couldn’t check for updates. Check your connection and try again.");
    } finally { running.current = false; if (mounted.current) setBusy(false); }
  }

  const startCheck = useEffectEvent(() => { if (clearnetAllowed && isTauriRuntime() && !candidate.current) void checkOrInstall(); });
  useEffect(() => { if (checkNow) startCheck(); }, [checkNow]);
  useEffect(() => { if (updateAvailable) startCheck(); }, [updateAvailable]);

  return (
    <>
      {!clearnetAllowed && (
        <SubtlePanel className="space-y-1 text-[12px]">
          <p className="font-semibold text-ink">{pausedTitle}</p><p className="text-sec">{blockedMessage}</p>
          {onOpenSecuritySettings && <button type="button" onClick={onOpenSecuritySettings} className="text-[12px] font-medium text-info underline underline-offset-2 cursor-pointer hover:opacity-80">Settings</button>}
        </SubtlePanel>
      )}
      <ToggleRow title="Check automatically" checked={checksAutomatically} disabled={preference.busy || (!clearnetAllowed && !checksAutomatically)}
        description={clearnetAllowed ? `Once a day, straight from this ${deviceNoun(platform)}. Never shares chat data, and installs only when you choose.` : "This preference applies only when Cloud allowed is active."}
        onChange={(on) => void preference.run(on)} />
      {preference.busy && <p role="status" className="text-[12px] text-sec">Saving preference…</p>}
      {preference.error && <p role="alert" className="text-[12px] text-err">{preference.error}</p>}
      <div className="flex flex-wrap items-center gap-2">
        <button type="button" className="cloak-btn-secondary" disabled={busy || !clearnetAllowed || !isTauriRuntime()} onClick={checkOrInstall}>{available ? "Install and restart" : "Check for updates"}</button>
        <OutsideLink href={releasesUrl} label={releasesUrl} />
      </div>
      <p role="status" aria-live="polite" className="min-h-[1lh] text-[13px]">{status}</p>
    </>
  );
}
