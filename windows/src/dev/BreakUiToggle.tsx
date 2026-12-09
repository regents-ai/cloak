// Dev-only floating toggle for /break-ui inspection of Taskmarket across datasets and desktop OS modes.
import { useEffect, useState } from "react";
import { emitDevTauriEvent } from "../lib/rpc";
import { setPreviewBreakUiState } from "../lib/previewFixtures";
import { readBreakUiFromUrl, writeBreakUiToUrl, type BreakUiDataset, type BreakUiPlatform } from "./taskmarketBreakUiFixtures";

const DATASETS: ReadonlyArray<readonly [BreakUiDataset, string]> = [
  ["demo", "Demo"],
  ["worst", "Worst case"],
  ["empty", "Empty"],
  ["one", "One"],
  ["1000", "1,000 rows"],
];
const PLATFORMS: ReadonlyArray<readonly [BreakUiPlatform, string]> = [
  ["windows", "Windows"],
  ["linux", "Linux"],
];

export function BreakUiToggle() {
  const initial = readBreakUiFromUrl();
  const [dataset, setDataset] = useState<BreakUiDataset>(initial.dataset);
  const [platform, setPlatform] = useState<BreakUiPlatform>(initial.platform);
  const [rtl, setRtl] = useState(false);

  useEffect(() => {
    const { appState } = setPreviewBreakUiState({ dataset, platform });
    writeBreakUiToUrl({ dataset, platform });
    emitDevTauriEvent("cloak://state-changed", appState);
    emitDevTauriEvent("cloak://tor-changed", undefined);
    // Navigate straight to Taskmarket on mount when `?data=` or `?platform=` is present, or when switching presets.
    const sp = new URLSearchParams(window.location.search);
    if (sp.has("data") || sp.has("platform") || sp.get("screen") === "taskmarket") {
      window.setTimeout(() => emitDevTauriEvent("cloak://open-screen", "taskmarket"), 0);
    }
  }, [dataset, platform]);

  useEffect(() => {
    document.documentElement.dir = rtl ? "rtl" : "ltr";
    return () => { document.documentElement.dir = "ltr"; };
  }, [rtl]);

  const apply = (nextDataset: BreakUiDataset, nextPlatform: BreakUiPlatform) => {
    setDataset(nextDataset);
    setPlatform(nextPlatform);
    const { appState } = setPreviewBreakUiState({ dataset: nextDataset, platform: nextPlatform });
    writeBreakUiToUrl({ dataset: nextDataset, platform: nextPlatform });
    emitDevTauriEvent("cloak://state-changed", appState);
    emitDevTauriEvent("cloak://tor-changed", undefined);
    emitDevTauriEvent("cloak://open-screen", "taskmarket");
    window.dispatchEvent(new CustomEvent("cloak-break-ui-preset-changed", { detail: { dataset: nextDataset, platform: nextPlatform } }));
    // Trigger Taskmarket's own Refresh button if already mounted so snapshot + balance reload cleanly.
    window.setTimeout(() => {
      document.querySelector<HTMLButtonElement>('[data-testid="cloak-tm-refresh"]')?.click();
    }, 30);
  };

  const pillBtn = (active: boolean) =>
    `rounded-[5px] px-2 py-0.5 text-[11px] font-medium cursor-pointer transition-colors ${active ? "bg-cta text-cta-text" : "text-sec hover:bg-hover hover:text-ink"}`;

  return (
    <div
      data-testid="cloak-break-ui-toggle"
      className="fixed bottom-3 left-1/2 z-50 flex -translate-x-1/2 flex-wrap items-center gap-1.5 rounded-[10px] border border-strong bg-card/95 px-2.5 py-1.5 shadow-[var(--shadow-float)] backdrop-blur"
    >
      <span className="text-[10.5px] font-semibold uppercase tracking-wide text-muted px-1">Break-UI</span>
      <div role="group" aria-label="Dataset preset" className="flex items-center gap-0.5 rounded-[7px] bg-subtle p-0.5 border border-hairline">
        {DATASETS.map(([id, label]) => (
          <button key={id} type="button" data-testid={`break-ui-data-${id}`} aria-pressed={dataset === id} onClick={() => apply(id, platform)} className={pillBtn(dataset === id)}>
            {label}
          </button>
        ))}
      </div>
      <div role="group" aria-label="Desktop OS target" className="flex items-center gap-0.5 rounded-[7px] bg-subtle p-0.5 border border-hairline">
        {PLATFORMS.map(([id, label]) => (
          <button key={id} type="button" data-testid={`break-ui-os-${id}`} aria-pressed={platform === id} onClick={() => apply(dataset, id)} className={pillBtn(platform === id)}>
            {label}
          </button>
        ))}
      </div>
      <button type="button" data-testid="break-ui-rtl" aria-pressed={rtl} onClick={() => setRtl((v) => !v)} className={pillBtn(rtl)}>
        {rtl ? "RTL" : "LTR"}
      </button>
    </div>
  );
}
