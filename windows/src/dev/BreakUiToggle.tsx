// Dev-only `/break-ui` segmented control (never shipped in production).
import type { CSSProperties } from "react";
import type { BreakDataset, PreviewConfig, PreviewDir, PreviewOs } from "../lib/breakUiFixtures";

const DATASETS: Array<{ id: BreakDataset; testId: string; label: string }> = [
  { id: "demo", testId: "break-ui-data-demo", label: "Demo" },
  { id: "worst", testId: "break-ui-data-worst", label: "Worst case" },
  { id: "empty", testId: "break-ui-data-empty", label: "Empty" },
  { id: "one", testId: "break-ui-data-one", label: "One" },
  { id: "huge", testId: "break-ui-data-1000", label: "1,000 rows" },
];

const OS_LIST: Array<{ id: PreviewOs; label: string }> = [
  { id: "windows", label: "Windows" },
  { id: "linux", label: "Linux" },
];

const DIRS: Array<{ id: PreviewDir; testId: string; label: string }> = [
  { id: "ltr", testId: "break-ui-ltr", label: "LTR" },
  { id: "rtl", testId: "break-ui-rtl", label: "RTL" },
];

const trackStyle: CSSProperties = {
  display: "inline-flex",
  alignItems: "center",
  gap: 2,
  padding: 3,
  borderRadius: 999,
  background: "#e4e4e7",
  border: "1px solid rgba(0,0,0,0.12)",
  boxShadow: "0 4px 14px rgba(0,0,0,0.16)",
  fontFamily: "system-ui, -apple-system, BlinkMacSystemFont, sans-serif",
  fontSize: 11.5,
  lineHeight: 1,
  color: "#18181b",
};

const pill = (active: boolean): CSSProperties => ({
  border: 0,
  borderRadius: 999,
  padding: "5px 9px",
  fontSize: 11.5,
  fontWeight: active ? 600 : 500,
  cursor: "pointer",
  background: active ? "#ffffff" : "transparent",
  color: active ? "#09090b" : "#52525b",
  boxShadow: active ? "0 1px 2px rgba(0,0,0,0.12)" : "none",
  whiteSpace: "nowrap",
});

export function BreakUiToggle({ config, onChange }: { config: PreviewConfig; onChange: (patch: Partial<PreviewConfig>) => void }) {
  return (
    <div
      data-testid="cloak-break-ui-toggle"
      dir="ltr"
      role="toolbar"
      aria-label="Break UI dev dataset toggle"
      style={{ position: "fixed", bottom: 10, left: "50%", transform: "translateX(-50%)", zIndex: 9999, display: "flex", alignItems: "center", gap: 6, maxWidth: "calc(100vw - 16px)", overflowX: "auto" }}
    >
      <div role="group" aria-label="Dataset preset" style={trackStyle}>
        {DATASETS.map((d) => (
          <button key={d.id} type="button" data-testid={d.testId} aria-pressed={config.dataset === d.id} style={pill(config.dataset === d.id)} onClick={() => onChange({ dataset: d.id })}>
            {d.label}
          </button>
        ))}
      </div>
      <div role="group" aria-label="Desktop OS target" style={trackStyle}>
        {OS_LIST.map((o) => (
          <button key={o.id} type="button" data-testid={`break-ui-os-${o.id}`} aria-pressed={config.os === o.id} style={pill(config.os === o.id)} onClick={() => onChange({ os: o.id })}>
            {o.label}
          </button>
        ))}
      </div>
      <div role="group" aria-label="Text direction" style={trackStyle}>
        {DIRS.map((r) => (
          <button key={r.id} type="button" data-testid={r.testId} aria-pressed={config.dir === r.id} style={pill(config.dir === r.id)} onClick={() => onChange({ dir: r.id })}>
            {r.label}
          </button>
        ))}
      </div>
    </div>
  );
}
