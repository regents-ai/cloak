// Dev-only `/break-ui` segmented control (never shipped in production).
import type { BreakDataset, PreviewConfig, PreviewDir, PreviewOs } from "../lib/breakUiFixtures";

const DATASETS: Array<{ id: BreakDataset; label: string }> = [
  { id: "demo", label: "Demo" },
  { id: "worst", label: "Worst case" },
  { id: "empty", label: "Empty" },
  { id: "one", label: "One" },
  { id: "huge", label: "1,000 rows" },
];

const OS_LIST: Array<{ id: PreviewOs; label: string }> = [
  { id: "windows", label: "Windows" },
  { id: "linux", label: "Linux" },
];

const DIRS: Array<{ id: PreviewDir; label: string }> = [
  { id: "ltr", label: "LTR" },
  { id: "rtl", label: "RTL" },
];

const trackStyle: React.CSSProperties = {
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

const pill = (active: boolean): React.CSSProperties => ({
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
      dir="ltr"
      role="toolbar"
      aria-label="Break UI dev dataset toggle"
      style={{ position: "fixed", bottom: 10, left: "50%", transform: "translateX(-50%)", zIndex: 9999, display: "flex", alignItems: "center", gap: 6, maxWidth: "calc(100vw - 16px)", overflowX: "auto" }}
    >
      <div style={trackStyle}>
        {DATASETS.map((d) => (
          <button key={d.id} type="button" aria-pressed={config.dataset === d.id} style={pill(config.dataset === d.id)} onClick={() => onChange({ dataset: d.id })}>
            {d.label}
          </button>
        ))}
      </div>
      <div style={trackStyle}>
        {OS_LIST.map((o) => (
          <button key={o.id} type="button" aria-pressed={config.os === o.id} style={pill(config.os === o.id)} onClick={() => onChange({ os: o.id })}>
            {o.label}
          </button>
        ))}
      </div>
      <div style={trackStyle}>
        {DIRS.map((r) => (
          <button key={r.id} type="button" aria-pressed={config.dir === r.id} style={pill(config.dir === r.id)} onClick={() => onChange({ dir: r.id })}>
            {r.label}
          </button>
        ))}
      </div>
    </div>
  );
}
