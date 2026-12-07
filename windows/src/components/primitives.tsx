import { useId, useMemo, useState, type ReactNode } from "react";
import { AlertTriangle, Check, CheckCircle2, Clock, Copy, Info, Loader2, Lock, ShieldAlert, ShieldCheck } from "lucide-react";
import { encodeQrCode, qrMatrixToSvgPath } from "../lib/qrCode";
import { useCopyText, useQuoteCountdown } from "../lib/hooks";
import { summarizeTechnicalError, type PrivacyHint } from "../lib/shieldedWallet";
import { Modal, StatusPill, Switch } from "./Controls";

export type Tone = "info" | "ok" | "warn" | "err" | "neutral";
const TONE_CLASS: Record<Tone, string> = { info: "cloak-tone-info", ok: "cloak-tone-ok", warn: "cloak-tone-warn", err: "cloak-tone-err", neutral: "cloak-tone-neutral" };
const TONE_TEXT: Record<Tone, string> = { info: "text-info", ok: "text-ok", warn: "text-warn", err: "text-err", neutral: "text-sec" };
const TONE_ICON = { info: Info, ok: CheckCircle2, warn: AlertTriangle, err: ShieldAlert, neutral: Info };

export function SectionCard({
  id, headingId, title, subtitle, icon, badge, actions, className = "", children,
}: {
  id?: string; headingId?: string; title?: ReactNode; subtitle?: ReactNode; icon?: ReactNode;
  badge?: ReactNode; actions?: ReactNode; className?: string; children: ReactNode;
}) {
  const autoId = useId();
  const hId = headingId ?? (title ? autoId : undefined);
  return (
    <section id={id} aria-labelledby={hId} className={`cloak-card p-4 space-y-3 ${className}`}>
      {(title || actions || badge) && (
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div className="min-w-0 space-y-0.5">
            {title && (
              <div className="flex flex-wrap items-center gap-2">
                {icon}
                <h2 id={hId} className="text-[14px] font-semibold tracking-tight">{title}</h2>
                {badge}
              </div>
            )}
            {subtitle && <p className="text-[12px] text-sec">{subtitle}</p>}
          </div>
          {actions && <div className="flex flex-wrap items-center gap-2 shrink-0">{actions}</div>}
        </div>
      )}
      {children}
    </section>
  );
}

export function SubtlePanel({ className = "", children }: { className?: string; children: ReactNode }) {
  return <div className={`cloak-subtle p-3 ${className}`}>{children}</div>;
}

export function AlertBanner({
  tone = "info", title, icon, role, actions, className = "", children,
}: {
  tone?: Tone; title?: ReactNode; icon?: ReactNode; role?: "alert" | "status";
  actions?: ReactNode; className?: string; children?: ReactNode;
}) {
  const Icon = TONE_ICON[tone];
  return (
    <div role={role ?? (tone === "err" ? "alert" : undefined)} className={`flex items-start gap-2.5 rounded-[8px] px-3 py-2.5 text-[12px] ${TONE_CLASS[tone]} ${className}`}>
      <span className={`mt-0.5 shrink-0 ${TONE_TEXT[tone]}`}>{icon ?? <Icon aria-hidden="true" className="h-4 w-4" />}</span>
      <div className="min-w-0 flex-1 space-y-1">
        {title && <p className="font-semibold">{title}</p>}
        {children}
      </div>
      {actions && <div className="flex shrink-0 items-center gap-1.5">{actions}</div>}
    </div>
  );
}

export function TechnicalErrorBanner({ error, className = "" }: { error: string | null; className?: string }) {
  if (!error) return null;
  const { summary, detail } = summarizeTechnicalError(error);
  return (
    <AlertBanner tone="err" role="alert" className={className}>
      <p className="break-words">{summary}</p>
      {detail && (
        <details className="mt-1">
          <summary className="cursor-pointer text-[11px] font-medium text-sec">Technical details</summary>
          <pre className="mt-1 max-h-32 overflow-auto rounded bg-card p-2 font-mono-cloak text-[11px] whitespace-pre-wrap break-all">{detail}</pre>
        </details>
      )}
    </AlertBanner>
  );
}

interface MetricItem {
  label: string;
  value: ReactNode;
  sub?: ReactNode;
  tone?: Tone;
  mono?: boolean;
}

export function MetricStrip({ items, cols = "grid-cols-2 sm:grid-cols-4", className = "" }: { items: MetricItem[]; cols?: string; className?: string }) {
  return (
    <dl className={`grid divide-y sm:divide-y-0 sm:divide-x divide-hairline rounded-[8px] border border-hairline bg-subtle tabular-nums ${cols} ${className}`}>
      {items.map((item) => (
        <div key={item.label} className="px-3 py-2 min-w-0">
          <dt className="text-[11px] text-muted truncate">{item.label}</dt>
          <dd className={`mt-0.5 text-[13px] font-semibold truncate ${item.mono ? "font-mono-cloak" : ""} ${item.tone ? TONE_TEXT[item.tone] : ""}`}>{item.value}</dd>
          {item.sub && <p className="mt-0.5 text-[11px] text-sec truncate">{item.sub}</p>}
        </div>
      ))}
    </dl>
  );
}

export function KeyValueRow({
  label, value, mono = false, badge, actions, className = "",
}: {
  label: ReactNode; value: ReactNode; mono?: boolean; badge?: ReactNode; actions?: ReactNode; className?: string;
}) {
  return (
    <div className={`flex flex-wrap items-center justify-between gap-2 text-[12px] ${className}`}>
      <span className="text-sec">{label}</span>
      <span className="flex items-center gap-1.5 min-w-0">
        <span className={`font-medium tabular-nums truncate ${mono ? "font-mono-cloak" : ""}`}>{value}</span>
        {badge}
        {actions}
      </span>
    </div>
  );
}

export function FormRow({
  label, htmlFor, hint, error, actions, className = "", children,
}: {
  label: ReactNode; htmlFor?: string; hint?: ReactNode; error?: ReactNode; actions?: ReactNode; className?: string; children: ReactNode;
}) {
  return (
    <div className={`space-y-1 ${className}`}>
      <div className="flex items-center justify-between gap-2">
        <label htmlFor={htmlFor} className="block text-[12px] font-medium text-sec">{label}</label>
        {actions}
      </div>
      {children}
      {hint && <p className="text-[11px] text-muted">{hint}</p>}
      {error && <p role="alert" className="text-[11.5px] text-err">{error}</p>}
    </div>
  );
}

export function ToggleRow({
  title, description, checked, onChange, disabled = false, badge, bordered = false, children,
}: {
  title: ReactNode; description?: ReactNode; checked: boolean; onChange: (next: boolean) => void;
  disabled?: boolean; badge?: ReactNode; bordered?: boolean; children?: ReactNode;
}) {
  const switchId = useId();
  return (
    <div className={`flex items-start justify-between gap-3 ${bordered ? "border-t border-hairline pt-3" : ""}`}>
      <div className="min-w-0 space-y-0.5">
        <div className="flex flex-wrap items-center gap-2">
          <label htmlFor={switchId} className="text-[13px] font-medium cursor-pointer">{title}</label>
          {badge}
        </div>
        {description && <p className="text-[12px] text-sec">{description}</p>}
        {children}
      </div>
      <Switch id={switchId} checked={checked} onChange={onChange} disabled={disabled} label={typeof title === "string" ? title : "Toggle"} />
    </div>
  );
}

export function CopyButton({
  value, label = "Copy", copiedLabel = "Copied", ariaLabel, onAnnounce, announceMsg, className = "cloak-btn-secondary",
}: {
  value: string; label?: string; copiedLabel?: string; ariaLabel?: string;
  onAnnounce?: (msg: string) => void; announceMsg?: string; className?: string;
}) {
  const [copied, setCopied] = useState(false);
  const handleCopy = async () => {
    try {
      await navigator.clipboard.writeText(value);
      setCopied(true);
      onAnnounce?.(announceMsg ?? `Copied ${label}`);
      window.setTimeout(() => setCopied(false), 1500);
    } catch {
      onAnnounce?.("Select text to copy manually");
    }
  };
  return (
    <button type="button" onClick={() => void handleCopy()} aria-label={ariaLabel ?? label} className={`${className} inline-flex items-center gap-1.5`}>
      {copied ? <Check aria-hidden="true" className="h-3.5 w-3.5 text-ok" /> : <Copy aria-hidden="true" className="h-3.5 w-3.5" />}
      {copied ? copiedLabel : label}
    </button>
  );
}

export function CopyableField({
  label, value, display, onAnnounce, badge, extra,
}: {
  label?: string; value: string; display?: string; onAnnounce?: (msg: string) => void; badge?: ReactNode; extra?: ReactNode;
}) {
  return (
    <div className="cloak-subtle flex flex-wrap items-center justify-between gap-2 px-3 py-2">
      <div className="min-w-0 flex-1">
        {label && <div className="flex items-center gap-1.5"><span className="text-[11px] font-medium text-muted">{label}</span>{badge}</div>}
        <p className="font-mono-cloak text-[12px] select-all truncate" title={value}>{display ?? value}</p>
      </div>
      <div className="flex shrink-0 items-center gap-1.5">
        {extra}
        <CopyButton value={value} label="Copy" ariaLabel={label ? `Copy ${label}` : "Copy"} onAnnounce={onAnnounce} announceMsg={label ? `Copied ${label}` : "Copied to clipboard"} />
      </div>
    </div>
  );
}

export function StepperHeader({
  steps, current, onSelect,
}: {
  steps: Array<{ id: string | number; label: string; done?: boolean }>; current: number; onSelect?: (index: number) => void;
}) {
  return (
    <ol className="flex flex-wrap items-center gap-2">
      {steps.map((step, i) => {
        const active = i === current;
        const done = step.done ?? i < current;
        return (
          <li key={step.id} className="flex items-center gap-1.5">
            <button
              type="button"
              disabled={!onSelect}
              onClick={() => onSelect?.(i)}
              aria-current={active ? "step" : undefined}
              className={`inline-flex items-center gap-1.5 rounded-full border px-2.5 py-1 text-[11.5px] font-medium transition-colors ${
                active ? "bg-cta text-cta-text border-transparent" : done ? "cloak-tone-ok text-ok" : "bg-subtle text-sec border-hairline"
              } ${onSelect ? "cursor-pointer" : "cursor-default"}`}
            >
              <span className="tabular-nums">{done && !active ? "✓" : i + 1}</span>
              <span>{step.label}</span>
            </button>
          </li>
        );
      })}
    </ol>
  );
}

export function ConfirmActionBar({
  cancelLabel = "Cancel", confirmLabel, busyLabel, busy = false, disabled = false, danger = false,
  submitType = "button", onCancel, onConfirm, left,
}: {
  cancelLabel?: string; confirmLabel: string; busyLabel?: string; busy?: boolean; disabled?: boolean;
  danger?: boolean; submitType?: "button" | "submit"; onCancel?: () => void; onConfirm?: () => void; left?: ReactNode;
}) {
  return (
    <div className="flex flex-wrap items-center justify-between gap-2 pt-2">
      <div className="flex items-center gap-2">{left}</div>
      <div className="flex items-center gap-2">
        {onCancel && <button type="button" onClick={onCancel} disabled={busy} className="cloak-btn-secondary">{cancelLabel}</button>}
        <button type={submitType} onClick={submitType === "button" ? onConfirm : undefined} disabled={disabled || busy} className={danger ? "cloak-btn-danger" : "cloak-btn-primary"}>
          {busy ? (busyLabel ?? `${confirmLabel}…`) : confirmLabel}
        </button>
      </div>
    </div>
  );
}

export function ActionModal({
  open, title, subtitle, onClose, maxWidth = "max-w-lg", error, footer, children,
}: {
  open: boolean; title: string; subtitle?: string; onClose: () => void; maxWidth?: string;
  error?: string | null; footer?: ReactNode; children: ReactNode;
}) {
  return (
    <Modal open={open} title={title} subtitle={subtitle} onClose={onClose} maxWidth={maxWidth}>
      <div className="space-y-4">
        {children}
        {error && <TechnicalErrorBanner error={error} />}
        {footer}
      </div>
    </Modal>
  );
}

export function QrCodeSvg({ value, size = 184, quietZone = 4, ariaLabel }: { value: string; size?: number; quietZone?: number; ariaLabel?: string }) {
  const svg = useMemo(() => {
    if (!value) return null;
    try { return qrMatrixToSvgPath(encodeQrCode(value), quietZone); } catch { return null; }
  }, [value, quietZone]);
  if (!svg) return null;
  return (
    <div className="mx-auto inline-block rounded-[10px] border border-hairline bg-white p-3 shadow-sm">
      <svg role="img" aria-label={ariaLabel ?? `QR code for ${value}`} width={size} height={size} viewBox={`0 0 ${svg.viewBoxSize} ${svg.viewBoxSize}`} shapeRendering="crispEdges">
        <rect width={svg.viewBoxSize} height={svg.viewBoxSize} fill="#ffffff" />
        <path d={svg.pathData} fill="#000000" />
      </svg>
    </div>
  );
}

export function PresetChips<T extends string | number>({
  options, selected, format = (v) => String(v), onSelect, disabled = false,
}: {
  options: readonly T[]; selected?: T; format?: (v: T) => string; onSelect: (v: T) => void; disabled?: boolean;
}) {
  return (
    <div className="flex flex-wrap gap-1.5">
      {options.map((opt) => (
        <button
          key={String(opt)}
          type="button"
          disabled={disabled}
          onClick={() => onSelect(opt)}
          className={`rounded-[6px] border px-2.5 py-1 text-[11.5px] font-medium cursor-pointer transition-colors disabled:opacity-45 ${
            selected === opt ? "bg-cta text-cta-text border-transparent" : "bg-subtle text-sec border-hairline hover:bg-hover"
          }`}
        >
          {format(opt)}
        </button>
      ))}
    </div>
  );
}

export function PrivacyHintsList({ hints, title = "Privacy Hints", compact = false }: { hints: PrivacyHint[]; title?: string; compact?: boolean }) {
  if (!hints.length) return null;
  return (
    <div className="space-y-1.5" role="region" aria-label={title}>
      {!compact && <p className="text-[11.5px] font-semibold text-sec">{title}</p>}
      {hints.map((h) => (
        <AlertBanner key={h.id} tone={h.severity === "caution" ? "warn" : "info"} title={h.title}>
          <p className="text-[11.5px] text-sec">{h.detail}</p>
        </AlertBanner>
      ))}
    </div>
  );
}

/** Shared fail-closed quote review shell for Shielded Private Swaps and 1-Click Private AI Funding. */
export function ShieldedQuoteReviewCard({
  ariaLabel, approved, expired, secondsLeft, titles, approvedDetail, reasons,
  confirmLabel, confirmed, onConfirmedChange, canCheck, canConfirm, executing, busyLabel, actionLabel, onExecute, children,
}: {
  ariaLabel: string; approved: boolean; expired: boolean; secondsLeft: number;
  titles: { expired: string; approved: string; blocked: string };
  approvedDetail: ReactNode; reasons: Array<{ code: string; message: string }>;
  confirmLabel: ReactNode; confirmed: boolean; onConfirmedChange: (next: boolean) => void;
  canCheck: boolean; canConfirm: boolean; executing: boolean; busyLabel: string; actionLabel: string;
  onExecute: () => void; children: ReactNode;
}) {
  return (
    <section className="cloak-card p-5 space-y-4" aria-label={ariaLabel}>
      <AlertBanner
        tone={approved && !expired ? "ok" : "err"} role={approved ? "status" : "alert"}
        icon={approved && !expired ? <ShieldCheck aria-hidden="true" className="h-4 w-4" /> : <ShieldAlert aria-hidden="true" className="h-4 w-4" />}
        title={expired ? titles.expired : approved ? titles.approved : titles.blocked}
        actions={
          <StatusPill tone={expired ? "red" : secondsLeft <= 25 ? "amber" : "neutral"} icon={<Clock aria-hidden="true" className="h-3 w-3" />}>
            {expired ? "Expired" : `${secondsLeft}s left`}
          </StatusPill>
        }
      >
        {approved ? <p className="font-mono-cloak text-[11.5px] text-sec">{approvedDetail}</p> : (
          <ul className="list-disc pl-4 space-y-0.5 text-[12px] text-err">
            {reasons.map((r, i) => <li key={`${r.code}-${i}`}>{r.message}</li>)}
          </ul>
        )}
      </AlertBanner>
      {children}
      <div className="flex flex-wrap items-center justify-between gap-3 pt-3 border-t border-hairline">
        <label className="inline-flex items-center gap-2 text-[12.5px] cursor-pointer">
          <input type="checkbox" checked={confirmed} disabled={!canCheck} onChange={(e) => onConfirmedChange(e.target.checked)} />
          <span>{confirmLabel}</span>
        </label>
        <button type="button" className="cloak-btn-primary inline-flex items-center gap-1.5" disabled={!canConfirm} onClick={onExecute}>
          {executing ? <Loader2 aria-hidden="true" className="h-3.5 w-3.5 animate-spin" /> : <Lock aria-hidden="true" className="h-3.5 w-3.5" />}
          <span>{executing ? busyLabel : actionLabel}</span>
        </button>
      </div>
    </section>
  );
}

export function ProgressBar({
  percent, label, tone = "ok", height = "h-[5px]", className = "",
}: { percent: number; label?: string; tone?: "ok" | "cta" | "warn" | "info"; height?: string; className?: string }) {
  const clamped = Math.max(0, Math.min(100, Math.round(percent)));
  const fill = tone === "cta" ? "bg-cta" : tone === "warn" ? "bg-warn" : tone === "info" ? "bg-info" : "bg-ok";
  return (
    <div role={label ? "progressbar" : undefined} aria-label={label} aria-valuemin={label ? 0 : undefined} aria-valuemax={label ? 100 : undefined} aria-valuenow={label ? clamped : undefined}
      className={`${height} w-full overflow-hidden rounded-full bg-hover ${className}`}>
      <div className={`h-full w-full origin-left rounded-full transition-transform duration-150 ease-[var(--ease-out)] ${fill}`} style={{ transform: `scaleX(${clamped / 100})` }} />
    </div>
  );
}

export { StatusPill, useCopyText as useCopyFeedback, useQuoteCountdown };
