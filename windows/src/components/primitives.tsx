import { useId, useMemo, useState, type ReactNode } from "react";
import { AlertTriangle, Check, CheckCircle2, Clock, Copy, Info, Loader2, Lock, ShieldAlert, ShieldCheck } from "lucide-react";
import { encodeQrCode, qrMatrixToSvgPath } from "../lib/qrCode";
import { useCopyText, useQuoteCountdown } from "../lib/hooks";
import { formatCountdown, formatInt } from "../lib/format";
import { summarizeTechnicalError, type PrivacyHint } from "../lib/shieldedWallet";
import { StatusPill, Switch } from "./Controls";

export type Tone = "info" | "ok" | "warn" | "err" | "neutral";
const TONE_CLASS: Record<Tone, string> = { info: "cloak-tone-info", ok: "cloak-tone-ok", warn: "cloak-tone-warn", err: "cloak-tone-err", neutral: "cloak-tone-neutral" };
const TONE_TEXT: Record<Tone, string> = { info: "text-info", ok: "text-ok", warn: "text-warn", err: "text-err", neutral: "text-sec" };
const TONE_ICON = { info: Info, ok: CheckCircle2, warn: AlertTriangle, err: ShieldAlert, neutral: Info };

export function SectionCard({ id, headingId, title, subtitle, icon, badge, actions, className = "", children }: {
  id?: string; headingId?: string; title?: ReactNode; subtitle?: ReactNode; icon?: ReactNode; badge?: ReactNode; actions?: ReactNode; className?: string; children: ReactNode;
}) {
  const autoId = useId(), hId = headingId ?? (title ? autoId : undefined);
  return (
    <section id={id} aria-labelledby={hId} className={`cloak-card p-4 space-y-3 ${className}`}>
      {(title || actions || badge) && (
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div className="min-w-0 max-w-full space-y-0.5">
            {title && <div className="flex min-w-0 max-w-full flex-wrap items-center gap-2">{icon}<h2 id={hId} dir="auto" className="text-[14px] font-semibold tracking-tight break-words">{title}</h2>{badge}</div>}
            {subtitle && <p dir="auto" className="text-[12px] text-sec break-words">{subtitle}</p>}
          </div>
          {actions && <div className="flex min-w-0 max-w-full flex-wrap items-center gap-2">{actions}</div>}
        </div>
      )}
      {children}
    </section>
  );
}

export const SubtlePanel = ({ className = "", children }: { className?: string; children: ReactNode }) => <div className={`cloak-subtle p-3 ${className}`}>{children}</div>;

export function AlertBanner({ tone = "info", title, icon, role, actions, className = "", children }: {
  tone?: Tone; title?: ReactNode; icon?: ReactNode; role?: "alert" | "status"; actions?: ReactNode; className?: string; children?: ReactNode;
}) {
  const Icon = TONE_ICON[tone];
  return (
    <div role={role ?? (tone === "err" ? "alert" : undefined)} className={`flex flex-wrap items-start gap-2.5 rounded-[8px] px-3 py-2.5 text-[12px] ${TONE_CLASS[tone]} ${className}`}>
      <span className={`mt-0.5 shrink-0 ${TONE_TEXT[tone]}`}>{icon ?? <Icon aria-hidden="true" className="h-4 w-4" />}</span>
      <div className="min-w-[min(100%,150px)] flex-1 space-y-1 [overflow-wrap:anywhere]">{title && <p dir="auto" className="font-semibold break-words">{title}</p>}{children}</div>
      {actions && <div className="flex min-w-0 flex-wrap max-w-full items-center gap-1.5">{actions}</div>}
    </div>
  );
}

export function TechnicalErrorBanner({ error, className = "" }: { error: string | null; className?: string }) {
  if (!error) return null;
  const { summary, detail } = summarizeTechnicalError(error);
  return (
    <AlertBanner tone="err" role="alert" className={className}>
      <p className="break-words">{summary}</p>
      {detail && <details className="mt-1"><summary className="cursor-pointer text-[11px] font-medium text-sec">Technical details</summary><pre className="mt-1 max-h-32 overflow-auto rounded bg-card p-2 font-mono-cloak text-[11px] whitespace-pre-wrap break-all">{detail}</pre></details>}
    </AlertBanner>
  );
}

export const MetricStrip = ({ items, cols = "grid-cols-2 sm:grid-cols-4", className = "" }: { items: Array<{ label: string; value: ReactNode; sub?: ReactNode; tone?: Tone; mono?: boolean }>; cols?: string; className?: string }) => (
  <dl className={`grid divide-y sm:divide-y-0 sm:divide-x divide-hairline rounded-[8px] border border-hairline bg-subtle tabular-nums ${cols} ${className}`}>
    {items.map((i) => (
      <div key={i.label} className="px-3 py-2 min-w-0">
        <dt className="text-[11px] text-muted truncate" title={i.label}>{i.label}</dt>
        <dd title={typeof i.value === "string" || typeof i.value === "number" ? String(i.value) : undefined} className={`mt-0.5 text-[13px] font-semibold [overflow-wrap:anywhere] ${i.mono ? "font-mono-cloak" : ""} ${i.tone ? TONE_TEXT[i.tone] : ""}`}>{i.value}</dd>
        {i.sub && <p title={typeof i.sub === "string" || typeof i.sub === "number" ? String(i.sub) : undefined} className="mt-0.5 text-[11px] text-sec truncate">{i.sub}</p>}
      </div>
    ))}
  </dl>
);

export const KeyValueRow = ({ label, value, mono = false, badge, actions, className = "" }: { label: ReactNode; value: ReactNode; mono?: boolean; badge?: ReactNode; actions?: ReactNode; className?: string }) => (
  <div className={`flex flex-wrap items-center justify-between gap-2 text-[12px] ${className}`}>
    <span className="shrink-0 text-sec">{label}</span>
    <span className="flex max-w-full items-center gap-1.5 min-w-0"><span title={typeof value === "string" || typeof value === "number" ? String(value) : undefined} className={`font-medium tabular-nums truncate ${mono ? "font-mono-cloak" : ""}`}>{value}</span>{badge}{actions}</span>
  </div>
);

export const FormRow = ({ label, htmlFor, hint, error, actions, className = "", children }: { label: ReactNode; htmlFor?: string; hint?: ReactNode; error?: ReactNode; actions?: ReactNode; className?: string; children: ReactNode }) => (
  <div className={`space-y-1 ${className}`}>
    <div className="flex items-center justify-between gap-2"><label htmlFor={htmlFor} className="block text-[12px] font-medium text-sec">{label}</label>{actions}</div>
    {children}
    {hint && <p className="text-[11px] text-muted">{hint}</p>}
    {error && <p role="alert" className="text-[11.5px] text-err">{error}</p>}
  </div>
);

export function ToggleRow({ title, description, checked, onChange, disabled = false, badge, bordered = false, testId, children }: {
  title: ReactNode; description?: ReactNode; checked: boolean; onChange: (next: boolean) => void; disabled?: boolean; badge?: ReactNode; bordered?: boolean; testId?: string; children?: ReactNode;
}) {
  const switchId = useId();
  return (
    <div className={`flex items-start justify-between gap-3 ${bordered ? "border-t border-hairline pt-3" : ""}`}>
      <div className="min-w-0 space-y-0.5">
        <div className="flex flex-wrap items-center gap-2"><label htmlFor={switchId} dir="auto" className="text-[13px] font-medium cursor-pointer">{title}</label>{badge}</div>
        {description && <p dir="auto" className="text-[12px] text-sec">{description}</p>}{children}
      </div>
      <Switch id={switchId} testId={testId} checked={checked} onChange={onChange} disabled={disabled} label={typeof title === "string" ? title : "Toggle"} />
    </div>
  );
}

export function CopyButton({ value, label = "Copy", copiedLabel = "Copied", ariaLabel, onAnnounce, announceMsg, className = "cloak-btn-secondary" }: {
  value: string; label?: string; copiedLabel?: string; ariaLabel?: string; onAnnounce?: (msg: string) => void; announceMsg?: string; className?: string;
}) {
  const { copiedKey, copy } = useCopyText((msg) => onAnnounce?.(announceMsg && msg.startsWith("Copied") ? announceMsg : msg));
  const copied = copiedKey !== null;
  return (
    <button type="button" onClick={() => void copy(value, label)} aria-label={ariaLabel ?? label} className={`${className} shrink-0 whitespace-nowrap inline-flex items-center gap-1.5`}>
      {copied ? <Check aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-ok" /> : <Copy aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />}{copied ? copiedLabel : label}
    </button>
  );
}

export const CopyableField = ({ label, value, display, onAnnounce, badge, extra }: { label?: string; value: string; display?: string; onAnnounce?: (msg: string) => void; badge?: ReactNode; extra?: ReactNode }) => (
  <div className="cloak-subtle flex flex-wrap items-center justify-between gap-2 px-3 py-2">
    <div className="min-w-0 flex-1">
      {label && <div className="flex items-center gap-1.5"><span className="text-[11px] font-medium text-muted">{label}</span>{badge}</div>}
      <p className="font-mono-cloak text-[12px] select-all truncate" title={value}>{display ?? value}</p>
    </div>
    <div className="flex shrink-0 items-center gap-1.5">{extra}<CopyButton value={value} label="Copy" ariaLabel={label ? `Copy ${label}` : "Copy"} onAnnounce={onAnnounce} announceMsg={label ? `Copied ${label}` : "Copied to clipboard"} /></div>
  </div>
);

export const ConfirmActionBar = ({ cancelLabel = "Cancel", confirmLabel, busyLabel, busy = false, disabled = false, danger = false, submitType = "button", onCancel, onConfirm, left }: {
  cancelLabel?: string; confirmLabel: string; busyLabel?: string; busy?: boolean; disabled?: boolean; danger?: boolean; submitType?: "button" | "submit"; onCancel?: () => void; onConfirm?: () => void; left?: ReactNode;
}) => (
  <div className="flex flex-wrap items-center justify-between gap-2 pt-2">
    <div className="flex items-center gap-2">{left}</div>
    <div className="flex items-center gap-2">
      {onCancel && <button type="button" onClick={onCancel} disabled={busy} className="cloak-btn-secondary">{cancelLabel}</button>}
      <button type={submitType} onClick={submitType === "button" ? onConfirm : undefined} disabled={disabled || busy} className={danger ? "cloak-btn-danger" : "cloak-btn-primary"}>{busy ? (busyLabel ?? `${confirmLabel}…`) : confirmLabel}</button>
    </div>
  </div>
);

export const KvList = ({ rows, className = "space-y-1.5" }: { rows: Array<{ label: ReactNode; value: ReactNode; mono?: boolean; badge?: ReactNode; actions?: ReactNode; show?: boolean }>; className?: string }) => (
  <div className={className}>{rows.filter((r) => r.show !== false).map((r, i) => <KeyValueRow key={typeof r.label === "string" ? r.label : i} label={r.label} value={r.value} mono={r.mono} badge={r.badge} actions={r.actions} />)}</div>
);

export function QrCodeSvg({ value, size = 184, quietZone = 4, ariaLabel }: { value: string; size?: number; quietZone?: number; ariaLabel?: string }) {
  const svg = useMemo(() => { if (!value) return null; try { return qrMatrixToSvgPath(encodeQrCode(value), quietZone); } catch { return null; } }, [value, quietZone]);
  if (!value) return null;
  if (!svg) return <div role="status" className="mx-auto flex items-center justify-center rounded-[10px] border border-hairline bg-subtle p-3 text-center text-xs text-sec" style={{ width: size, height: size }}>QR unavailable — copy address</div>;
  return (
    <div className="mx-auto inline-block rounded-[10px] border border-hairline bg-white p-3 shadow-sm">
      <svg role="img" aria-label={ariaLabel ?? `QR code for ${value}`} width={size} height={size} viewBox={`0 0 ${svg.viewBoxSize} ${svg.viewBoxSize}`} shapeRendering="crispEdges"><rect width={svg.viewBoxSize} height={svg.viewBoxSize} fill="#ffffff" /><path d={svg.pathData} fill="#000000" /></svg>
    </div>
  );
}

export const PresetChips = <T extends string | number>({ options, selected, format = (v) => String(v), onSelect, disabled = false }: { options: readonly T[]; selected?: T; format?: (v: T) => string; onSelect: (v: T) => void; disabled?: boolean }) => (
  <div className="flex flex-wrap gap-1.5">
    {options.map((o) => <button key={String(o)} type="button" disabled={disabled} onClick={() => onSelect(o)} className={`rounded-[6px] border px-2.5 py-1 text-[11.5px] font-medium cursor-pointer disabled:opacity-45 ${selected === o ? "bg-cta text-cta-text border-transparent shadow-[0_1px_2px_rgba(0,0,0,0.12)]" : "bg-subtle text-sec border-hairline hover:bg-hover hover:text-ink hover:border-strong"}`}>{format(o)}</button>)}
  </div>
);

export const PrivacyHintsList = ({ hints, title = "Privacy Hints", symbol, compact = false, onSelectAmount }: { hints: PrivacyHint[]; title?: string; symbol?: string; compact?: boolean; onSelectAmount?: (amt: string) => void }) => hints.length === 0 ? null : (
  <div className="space-y-1.5" role="region" aria-label={title}>
    {!compact && <p className="text-[11.5px] font-semibold text-sec">{title}</p>}
    {hints.map((h) => (
      <AlertBanner key={h.id} tone={h.requiresAck ? "err" : h.severity === "caution" ? "warn" : "info"} title={h.title}
        actions={h.suggestedAmount && onSelectAmount ? <button type="button" className="cloak-btn-secondary whitespace-nowrap py-0.5 text-[11px]" onClick={() => onSelectAmount(h.suggestedAmount!)}>Snap to {h.suggestedAmount}{symbol ? ` ${symbol}` : ""}</button> : undefined}>
        <p className="text-[11.5px] text-sec [overflow-wrap:anywhere]">{h.detail}</p>
      </AlertBanner>
    ))}
  </div>
);

export const ShieldedQuoteReviewCard = ({ ariaLabel, approved, expired, secondsLeft, titles, approvedDetail, reasons, confirmLabel, confirmed, onConfirmedChange, canCheck, canConfirm, executing, busyLabel, actionLabel, onExecute, children }: {
  ariaLabel: string; approved: boolean; expired: boolean; secondsLeft: number; titles: { expired: string; approved: string; blocked: string };
  approvedDetail: ReactNode; reasons: Array<{ code: string; message: string }>; confirmLabel: ReactNode; confirmed: boolean; onConfirmedChange: (next: boolean) => void;
  canCheck: boolean; canConfirm: boolean; executing: boolean; busyLabel: string; actionLabel: string; onExecute: () => void; children: ReactNode;
}) => (
  <section className="cloak-card p-5 space-y-4" aria-label={ariaLabel}>
    <AlertBanner tone={approved && !expired ? "ok" : "err"} role={approved ? "status" : "alert"}
      icon={approved && !expired ? <ShieldCheck aria-hidden="true" className="h-4 w-4" /> : <ShieldAlert aria-hidden="true" className="h-4 w-4" />}
      title={expired ? titles.expired : approved ? titles.approved : titles.blocked}
      actions={<StatusPill tone={expired ? "red" : secondsLeft <= 25 ? "amber" : "neutral"} icon={<Clock aria-hidden="true" className="h-3 w-3" />}>{expired ? "Expired" : `${formatCountdown(secondsLeft)} left`}</StatusPill>}>
      {approved ? <p className="font-mono-cloak text-[11.5px] text-sec">{approvedDetail}</p> : <ul className="list-disc pl-4 space-y-0.5 text-[12px] text-err">{reasons.map((r, i) => <li key={`${r.code}-${i}`}>{r.message}</li>)}</ul>}
    </AlertBanner>
    {children}
    <div className="flex flex-wrap items-center justify-between gap-3 pt-3 border-t border-hairline">
      <label className="inline-flex items-center gap-2 text-[12.5px] cursor-pointer"><input type="checkbox" checked={confirmed} disabled={!canCheck} onChange={(e) => onConfirmedChange(e.target.checked)} /><span>{confirmLabel}</span></label>
      <button type="button" className="cloak-btn-primary inline-flex items-center gap-1.5" disabled={!canConfirm} onClick={onExecute}>{executing ? <Loader2 aria-hidden="true" className="h-3.5 w-3.5 animate-spin" /> : <Lock aria-hidden="true" className="h-3.5 w-3.5" />}<span>{executing ? busyLabel : actionLabel}</span></button>
    </div>
  </section>
);

export const ProgressBar = ({ percent, label, tone = "ok", height = "h-[5px]", className = "" }: { percent: number; label?: string; tone?: "ok" | "cta" | "warn" | "info"; height?: string; className?: string }) => {
  const clamped = Number.isFinite(percent) ? Math.max(0, Math.min(100, Math.round(percent))) : 0;
  const fill = tone === "cta" ? "bg-cta" : tone === "warn" ? "bg-warn" : tone === "info" ? "bg-info" : "bg-ok";
  return <div role={label ? "progressbar" : undefined} aria-label={label} aria-valuemin={label ? 0 : undefined} aria-valuemax={label ? 100 : undefined} aria-valuenow={label ? clamped : undefined} className={`${height} w-full overflow-hidden rounded-full bg-hover ${className}`}><div className={`h-full w-full origin-left rtl:origin-right rounded-full transition-transform duration-150 ease-[var(--ease-out)] ${fill}`} style={{ transform: `scaleX(${clamped / 100})` }} /></div>;
};

export function CollapsiblePills({ items, limit = 4, className = "flex flex-wrap gap-1.5", pillClassName = "max-w-[220px] truncate rounded-full border border-hairline bg-subtle px-2 py-0.5 text-[11px] text-sec" }: { items: string[]; limit?: number; className?: string; pillClassName?: string }) {
  const [expanded, setExpanded] = useState(false);
  if (!items.length) return null;
  const shown = expanded ? items : items.slice(0, limit), hidden = items.length - shown.length;
  return (
    <div className={className}>
      {shown.map((item, i) => <span key={`${item}-${i}`} title={item} className={pillClassName}>{item}</span>)}
      {hidden > 0 && <button type="button" onClick={() => setExpanded(true)} className="rounded-full border border-strong bg-hover px-2 py-0.5 text-[11px] font-medium text-ink cursor-pointer">+{formatInt(hidden)} more</button>}
      {expanded && items.length > limit && <button type="button" onClick={() => setExpanded(false)} className="rounded-full border border-hairline bg-subtle px-2 py-0.5 text-[11px] text-sec cursor-pointer">Show less</button>}
    </div>
  );
}

export const ShowMoreFooter = ({ shown, total, step = 50, onMore, className = "pt-2" }: { shown: number; total: number; step?: number; onMore: () => void; className?: string }) =>
  total > shown ? <div className={className}><button type="button" onClick={onMore} className="cloak-btn-secondary w-full py-1 text-[11.5px] tabular-nums">Show {formatInt(Math.min(step, total - shown))} more ({formatInt(total - shown)} left)</button></div> : null;

export { StatusPill, useCopyText as useCopyFeedback, useQuoteCountdown };
