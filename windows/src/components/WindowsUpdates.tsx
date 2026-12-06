import { useEffect, useEffectEvent, useRef, useState } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { check, type Update } from "@tauri-apps/plugin-updater";
import { isTauriRuntime } from "../lib/ipc";
import { OutsideLink } from "./Feedback";

interface WindowsUpdatesProps {
  /** Check now, as the tray's Check for Updates… asks; an update already found is kept. */
  checkNow: boolean;
  onCheckStarted: () => void;
}

export default function WindowsUpdates({ checkNow, onCheckStarted }: WindowsUpdatesProps) {
  const [version, setVersion] = useState("");
  const [available, setAvailable] = useState("");
  const [status, setStatus] = useState("");
  const [busy, setBusy] = useState(false);
  const mounted = useRef(false);
  const candidate = useRef<Update | null>(null);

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

  async function checkOrInstall() {
    if (busy) return;
    setBusy(true);
    const update = candidate.current;
    try {
      if (update) {
        setStatus("Downloading and verifying the update…");
        await update.downloadAndInstall();
      } else {
        setStatus("Checking for a Windows update…");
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
      if (mounted.current) setBusy(false);
    }
  }

  const startCheck = useEffectEvent(() => {
    onCheckStarted();
    if (!candidate.current) void checkOrInstall();
  });

  useEffect(() => {
    if (checkNow) startCheck();
  }, [checkNow]);

  return <section aria-labelledby="windows-updates-heading" className="cloak-card p-5 space-y-3">
    <h2 id="windows-updates-heading" className="text-[15px] font-semibold">Windows updates</h2>
    {version && <p className="text-[13px]">Installed version {version}</p>}
    <div className="flex flex-wrap items-center gap-2">
      <button type="button" className="cloak-btn-secondary" disabled={busy || !isTauriRuntime()} onClick={checkOrInstall}>
        {available ? "Install and restart" : "Check for updates"}
      </button>
      <OutsideLink href="https://github.com/regents-ai/cloak/releases" label="Changelog" />
    </div>
    <p role="status" aria-live="polite" className="text-[13px]">{status}</p>
  </section>;
}
