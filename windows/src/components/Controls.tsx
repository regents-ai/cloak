import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { Check, ChevronRight, Copy, X } from "lucide-react";
import { isOutsideModalClick, shouldBlockModalDismiss, type ModalDismissSource } from "../lib/modalDismissGuard";

export interface SegmentedOption<T extends string> { value: T; label: string; disabled?: boolean; }
const DISABLED_BTN = "cursor-pointer disabled:opacity-45 disabled:cursor-not-allowed", EASE = "duration-150 ease-[var(--ease-out)]";
const PILL_CLASS = { green: "text-ok bg-ok-bg border-ok-border", amber: "text-warn bg-warn-bg border-warn-border", red: "text-err bg-err-bg border-err-border", blue: "text-info cloak-tone-info", neutral: "text-sec bg-hover border-hairline" } as const;

export function SegmentedControl<T extends string>({ ariaLabel, options, value, onChange }: { ariaLabel: string; options: Array<SegmentedOption<T>>; value: T | null; onChange: (next: T) => void }) {
  const groupRef = useRef<HTMLDivElement | null>(null), refs = useRef<Array<HTMLButtonElement | null>>([]);
  const [thumb, setThumb] = useState<{ x: number; y: number; w: number; h: number } | null>(null);
  const activeIdx = value === null ? -1 : options.findIndex((o) => o.value === value);
  const measure = useCallback(() => {
    const el = activeIdx >= 0 ? refs.current[activeIdx] : null;
    if (!el || !el.offsetWidth) { setThumb(null); return; }
    setThumb((p) => (p && p.x === el.offsetLeft && p.y === el.offsetTop && p.w === el.offsetWidth && p.h === el.offsetHeight ? p : { x: el.offsetLeft, y: el.offsetTop, w: el.offsetWidth, h: el.offsetHeight }));
  }, [activeIdx]);
  useLayoutEffect(() => { measure(); }, [measure, options.length]);
  useEffect(() => {
    const node = groupRef.current; if (!node || typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(measure); ro.observe(node); return () => ro.disconnect();
  }, [measure]);
  const onKeyDown = (index: number, e: React.KeyboardEvent) => {
    const delta = e.key === "ArrowRight" || e.key === "ArrowDown" ? 1 : e.key === "ArrowLeft" || e.key === "ArrowUp" ? -1 : 0;
    const enabled = delta ? options.map((opt, idx) => ({ opt, idx })).filter(({ opt }) => !opt.disabled) : [];
    if (!enabled.length) return;
    e.preventDefault();
    const target = enabled[(enabled.findIndex((x) => x.idx === index) + delta + enabled.length) % enabled.length];
    onChange(target.opt.value); refs.current[target.idx]?.focus();
  };
  return (
    <div ref={groupRef} role="radiogroup" aria-label={ariaLabel} className="relative flex flex-wrap max-w-full items-center gap-1 rounded-[7px] p-1 bg-subtle border border-hairline">
      <span aria-hidden="true" className="cloak-seg-indicator pointer-events-none absolute top-0 left-0 rounded-[5px] bg-cta shadow-[0_1px_2px_rgba(0,0,0,0.14)]" style={thumb ? { width: thumb.w, height: thumb.h, transform: `translate3d(${thumb.x}px, ${thumb.y}px, 0)`, opacity: 1 } : { width: 0, height: 0, opacity: 0 }} />
      {options.map((opt, idx) => {
        const sel = value === opt.value;
        return <button key={opt.value} ref={(el) => { refs.current[idx] = el; }} type="button" role="radio" aria-checked={sel} disabled={opt.disabled} tabIndex={sel || (value === null && idx === 0) ? 0 : -1} onKeyDown={(e) => onKeyDown(idx, e)} onClick={() => !opt.disabled && onChange(opt.value)} className={`relative z-10 flex-1 min-w-[78px] whitespace-nowrap rounded-[5px] px-2 sm:px-3 py-1.5 text-[12px] sm:text-[12.5px] font-medium ${DISABLED_BTN} ${sel ? (thumb ? "bg-transparent text-cta-text" : "bg-cta text-cta-text shadow-[0_1px_2px_rgba(0,0,0,0.12)]") : "bg-transparent text-sec"}`}>{opt.label}</button>;
      })}
    </div>
  );
}

export const Switch = ({ checked, onChange, label, disabled = false, id, testId }: { checked: boolean; onChange: (next: boolean) => void; label: string; disabled?: boolean; id?: string; testId?: string }) => (
  <button id={id} data-testid={testId} type="button" role="switch" aria-checked={checked} aria-label={label} disabled={disabled} onClick={() => !disabled && onChange(!checked)} className={`relative inline-flex h-[22px] w-[40px] shrink-0 items-center rounded-full ${DISABLED_BTN} ${checked ? "bg-ok" : "bg-strong"}`}>
    <span aria-hidden="true" className={`cloak-switch-thumb inline-block h-[16px] w-[16px] rounded-full bg-white shadow-xs transition-[transform,scale] ${EASE} cloak-reduce-no-transform ${checked ? "translate-x-[21px] rtl:-translate-x-[21px]" : "translate-x-[3px] rtl:-translate-x-[3px]"}`} />
  </button>
);

export function Disclosure({ title, subtitle, open, onToggle, children }: { title: string; subtitle?: string; open: boolean; onToggle: () => void; children: ReactNode }) {
  const panelId = useId();
  return (
    <div className="cloak-subtle">
      <button type="button" aria-expanded={open} aria-controls={panelId} onClick={onToggle} className="cloak-row-btn flex w-full items-center justify-between gap-2 px-3.5 py-2.5 text-start text-[13px] font-medium cursor-pointer rounded-[8px] active:scale-[0.99] text-ink">
        <span className="flex items-center gap-2 min-w-0"><ChevronRight aria-hidden="true" className={`h-4 w-4 shrink-0 text-muted transition-transform ${EASE} cloak-reduce-no-transform ${open ? "rotate-90" : "rtl:rotate-180"}`} /><span className="truncate" title={title}>{title}</span>{subtitle && <span className="hidden sm:inline truncate text-[12px] font-normal text-muted" title={subtitle}>{subtitle}</span>}</span>
      </button>
      {open && <div id={panelId} className="cloak-disclosure-panel px-3.5 pb-3.5 pt-2 space-y-3 border-t border-hairline">{children}</div>}
    </div>
  );
}

export function CopySnippet({ value, label, onCopied, multiline = false, autoFocus = false }: { value: string; label?: string; onCopied?: (msg: string) => void; multiline?: boolean; autoFocus?: boolean }) {
  const [copied, setCopied] = useState(false), Icon = copied ? Check : Copy;
  const copy = async () => { try { await navigator.clipboard.writeText(value); setCopied(true); onCopied?.(label ? `Copied ${label}` : "Copied to clipboard"); window.setTimeout(() => setCopied(false), 1600); } catch { onCopied?.("Select text to copy manually"); } };
  return (
    <div className={`flex justify-between gap-2 rounded-[6px] px-2.5 py-1.5 bg-input border border-hairline ${multiline ? "items-start" : "items-center"}`}>
      <code title={multiline ? undefined : value} className={`font-mono-cloak min-w-0 flex-1 text-[12px] select-all ${multiline ? "max-h-[8lh] overflow-y-auto whitespace-pre-wrap leading-[1.5] [overflow-wrap:anywhere]" : "truncate"}`}>{value}</code>
      <button type="button" autoFocus={autoFocus} onClick={copy} aria-label={label ? `Copy ${label}` : "Copy snippet"} className={`cloak-icon-btn inline-flex shrink-0 items-center gap-1 rounded-[5px] px-2 py-1 text-[11.5px] font-medium cursor-pointer ${copied ? "bg-ok-bg text-ok" : "bg-hover text-sec"}`}><Icon aria-hidden="true" className="h-3.5 w-3.5 shrink-0" /><span>{copied ? "Copied" : "Copy"}</span></button>
    </div>
  );
}

export const StatusPill = ({ tone, icon, title, children }: { tone: keyof typeof PILL_CLASS; icon?: ReactNode; title?: string; children: ReactNode }) => (
  <span title={title ?? (typeof children === "string" || typeof children === "number" ? String(children) : undefined)} className={`inline-flex max-w-[min(100%,240px)] min-w-0 shrink-0 items-center gap-1 rounded-full border px-2 py-0.5 text-[0.71875rem] font-semibold leading-tight ${PILL_CLASS[tone]}`}>{icon && <span className="shrink-0">{icon}</span>}<span className="truncate">{children}</span></span>
);

const CONTROL_SEL = "input:not([type='hidden']):not([type='submit']):not([type='button']), textarea, select";
function readControlVal(el: Element): string {
  if (el instanceof HTMLInputElement) return el.type === "checkbox" || el.type === "radio" ? String(el.checked) : el.value;
  if (el instanceof HTMLTextAreaElement || el instanceof HTMLSelectElement) return el.value;
  return "";
}

export function Modal({ open, title, subtitle, onClose, children, footer, maxWidth = "max-w-lg", id, hideHeader = false, bodyClassName, variant = "modal", titleIcon, headerActions, closeLabel = "Close dialog", editing = false, busy = false }: {
  open: boolean; title?: string; subtitle?: string; onClose: () => void; children: ReactNode; footer?: ReactNode; maxWidth?: string; id?: string;
  hideHeader?: boolean; bodyClassName?: string; variant?: "modal" | "drawer"; titleIcon?: ReactNode; headerActions?: ReactNode; closeLabel?: string; editing?: boolean; busy?: boolean;
}) {
  const titleId = useId(), dialogRef = useRef<HTMLDialogElement | null>(null);
  const baselinesRef = useRef<WeakMap<Element, string>>(new WeakMap());
  const [dirtyInputs, setDirtyInputs] = useState(false);
  const [nudging, setNudging] = useState(false);
  const nudgeTimerRef = useRef<number | null>(null);
  useEffect(() => () => { if (nudgeTimerRef.current !== null) window.clearTimeout(nudgeTimerRef.current); }, []);
  useEffect(() => {
    const d = dialogRef.current;
    if (!open || !d) return;
    setDirtyInputs(false);
    setNudging(false);
    baselinesRef.current = new WeakMap();
    const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    if (!d.open) d.showModal();
    d.querySelectorAll(CONTROL_SEL).forEach((el) => baselinesRef.current.set(el, readControlVal(el)));
    (d.querySelector<HTMLElement>("[data-autofocus]") ?? d).focus();
    return () => opener?.focus();
  }, [open]);
  const syncDirty = useCallback(() => {
    const d = dialogRef.current;
    if (!d) return;
    let dirty = false;
    d.querySelectorAll(CONTROL_SEL).forEach((el) => {
      const cur = readControlVal(el);
      if (!baselinesRef.current.has(el)) baselinesRef.current.set(el, "");
      if (cur !== baselinesRef.current.get(el)) dirty = true;
    });
    setDirtyInputs(dirty);
  }, []);
  const triggerNudge = useCallback(() => {
    setNudging(true);
    if (nudgeTimerRef.current !== null) window.clearTimeout(nudgeTimerRef.current);
    nudgeTimerRef.current = window.setTimeout(() => { setNudging(false); nudgeTimerRef.current = null; }, 1200);
  }, []);
  const attemptClose = useCallback((source: ModalDismissSource) => {
    if (shouldBlockModalDismiss({ source, busy, editing, dirtyInputs })) {
      triggerNudge();
      return;
    }
    onClose();
  }, [busy, editing, dirtyInputs, onClose, triggerNudge]);
  if (!open) return null;
  const drawer = variant === "drawer", stickyModal = !drawer && Boolean(footer);
  const frame = drawer ? `cloak-drawer m-0 ms-auto h-screen max-h-screen w-full ${maxWidth} overflow-hidden border-s p-0` : `cloak-modal m-auto w-[calc(100vw-2rem)] ${maxWidth} max-h-[85vh] ${stickyModal ? "overflow-hidden p-0" : `overflow-y-auto ${hideHeader ? "flex flex-col p-0" : "p-5"}`} overscroll-contain rounded-[12px] border`;
  return (
    <dialog id={id} ref={dialogRef} aria-labelledby={hideHeader ? undefined : titleId} tabIndex={-1}
      data-nudge={nudging ? "true" : undefined}
      onCancel={(e) => { e.preventDefault(); attemptClose("escape"); }}
      onInput={syncDirty} onChange={syncDirty}
      onKeyDown={(e) => { if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === "w") { e.preventDefault(); e.stopPropagation(); attemptClose("escape"); } }}
      onMouseDown={(e) => { if (isOutsideModalClick(e.target === e.currentTarget, e.clientX, e.clientY, e.currentTarget.getBoundingClientRect())) attemptClose("backdrop"); }}
      className={`${frame} bg-card text-ink border-strong shadow-[var(--shadow-float)] backdrop:bg-[rgba(10,10,10,0.45)] backdrop:backdrop-blur-[3px]`}>
      <div className={drawer ? "flex h-full flex-col" : stickyModal ? "flex max-h-[85vh] flex-col" : ""}>
        {!hideHeader && (
          <div className={`flex items-start justify-between gap-3 border-b border-hairline ${drawer || stickyModal ? "px-5 py-3.5 shrink-0" : "pb-3"}`}>
            <div className="min-w-0 flex-1"><h2 id={titleId} dir="auto" className="flex items-center gap-2 text-[15px] font-semibold tracking-tight [overflow-wrap:anywhere]">{titleIcon}<span className="min-w-0">{title}</span></h2>{subtitle && <p dir="auto" className="mt-0.5 text-[12px] text-sec [overflow-wrap:anywhere]">{subtitle}</p>}</div>
            <div className="flex shrink-0 items-center gap-1.5">
              {nudging && <StatusPill tone="amber">{busy ? "In progress" : "Editing"}</StatusPill>}
              {headerActions}
              <button type="button" disabled={busy} onClick={() => attemptClose("close-button")} aria-label={closeLabel} className="cloak-icon-btn inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-[6px] cursor-pointer disabled:opacity-45 disabled:cursor-not-allowed text-sec bg-hover"><X aria-hidden="true" className="h-4 w-4" /></button>
            </div>
          </div>
        )}
        <div className={bodyClassName ?? (drawer || stickyModal ? "min-h-0 flex-1 overflow-y-auto overscroll-contain px-5 py-4" : hideHeader ? "" : "pt-4")}>{children}</div>
        {footer && <div className="shrink-0 border-t border-hairline bg-card px-5 py-3">{footer}</div>}
      </div>
    </dialog>
  );
}

export const ConfirmModal = ({ open, title, body, confirmLabel, busyLabel, cancelLabel = "Cancel", busy = false, danger = false, onConfirm, onClose }: {
  open: boolean; title: string; body: ReactNode; confirmLabel: string; busyLabel?: string; cancelLabel?: string; busy?: boolean; danger?: boolean; onConfirm: () => void; onClose: () => void;
}) => (
  <Modal open={open} title={title} busy={busy} onClose={() => !busy && onClose()} maxWidth="max-w-md">
    <div className="space-y-4">
      <div className="text-[13px] text-sec leading-relaxed">{body}</div>
      <div className="flex justify-end gap-2"><button type="button" className="cloak-btn-secondary" disabled={busy} onClick={onClose}>{cancelLabel}</button><button type="button" className={danger ? "cloak-btn-danger" : "cloak-btn-primary"} disabled={busy} onClick={onConfirm}>{busy ? (busyLabel ?? `${confirmLabel}…`) : confirmLabel}</button></div>
    </div>
  </Modal>
);

export const ExternalBrowserConfirmModal = ({ url, onClose }: { url: string | null; onClose: () => void }) => (
  <Modal open={url !== null} title="Open in default web browser?" onClose={onClose} maxWidth="max-w-md">
    {url && (
      <div className="space-y-4">
        <p className="text-[13px] text-ink leading-relaxed break-all">
          Open <span className="font-mono-cloak font-medium">{url}</span> in your default web browser?
        </p>
        <p className="text-[12px] text-sec">Your browser will connect directly outside Cloak.</p>
        <div className="flex justify-end">
          <a href={url} target="_blank" rel="noreferrer" data-autofocus onClick={onClose} className="cloak-btn-primary inline-flex items-center no-underline">Yes</a>
        </div>
      </div>
    )}
  </Modal>
);

export function HoldToConfirmButton({ onConfirm, children, holdingLabel, durationMs = 1500, disabled = false, className = "cloak-btn-danger", testId }: {
  onConfirm: () => void | Promise<void>; children: ReactNode; holdingLabel?: ReactNode; durationMs?: number; disabled?: boolean; className?: string; testId?: string;
}) {
  const [holding, setHolding] = useState(false), timerRef = useRef<number | null>(null), confirmedRef = useRef(false);
  const cancel = () => { if (timerRef.current !== null) { window.clearTimeout(timerRef.current); timerRef.current = null; } setHolding(false); };
  useEffect(() => cancel, []); useEffect(() => { if (disabled) cancel(); }, [disabled]);
  const begin = () => { if (disabled || holding) return; confirmedRef.current = false; setHolding(true); timerRef.current = window.setTimeout(() => { timerRef.current = null; confirmedRef.current = true; setHolding(false); void onConfirm(); }, durationMs); };
  return (
    <button type="button" data-testid={testId} disabled={disabled} data-holding={holding ? "true" : undefined} aria-description={`Press and hold for ${(durationMs / 1000).toFixed(1)} seconds to confirm`} title={`Hold ${(durationMs / 1000).toFixed(1)}s to confirm`}
      onPointerDown={(e) => { if (e.button !== 0 && e.pointerType === "mouse") return; e.currentTarget.setPointerCapture?.(e.pointerId); begin(); }}
      onPointerUp={(e) => { e.currentTarget.releasePointerCapture?.(e.pointerId); cancel(); }} onPointerCancel={cancel} onLostPointerCapture={cancel} onBlur={cancel}
      onKeyDown={(e) => { if ((e.key === " " || e.key === "Enter") && !e.repeat) { e.preventDefault(); begin(); } }} onKeyUp={(e) => { if (e.key === " " || e.key === "Enter") { e.preventDefault(); cancel(); } }}
      onClick={(e) => { if (!confirmedRef.current) e.preventDefault(); }} className={`cloak-hold-btn ${className}`}>
      <span aria-hidden="true" className="cloak-hold-overlay" style={holding && durationMs !== 1500 ? { transitionDuration: `${durationMs}ms` } : undefined} />
      <span className="relative z-10 inline-flex items-center gap-1.5">{holding && holdingLabel ? holdingLabel : children}</span>
    </button>
  );
}

export function MonospaceLogCard({ headingId, title, subtitle, ariaLabel, text, emptyText, heightClass = "h-[140px]", headerActions, footer }: {
  headingId: string; title: string; subtitle?: string; ariaLabel: string; text: string | null; emptyText: string; heightClass?: string; headerActions?: ReactNode; footer?: ReactNode;
}) {
  const box = useRef<HTMLPreElement>(null);
  useEffect(() => { if (box.current) box.current.scrollTop = box.current.scrollHeight; }, [text]);
  return (
    <section aria-labelledby={headingId} className="cloak-card">
      <div className="space-y-3 p-4">
        <div className="flex items-start justify-between gap-4"><div><h2 id={headingId} className="text-[14px] font-semibold">{title}</h2>{subtitle && <p className="mt-1 text-[12.5px] text-sec">{subtitle}</p>}</div>{headerActions && <div className="flex shrink-0 items-center gap-2">{headerActions}</div>}</div>
        <pre ref={box} tabIndex={0} aria-label={ariaLabel} className={`font-mono-cloak ${heightClass} overflow-auto rounded-[8px] p-2.5 text-[11.5px] leading-[1.5] bg-input border border-hairline ${text ? "text-ink" : "text-sec"}`}>{text === null ? "" : text || emptyText}</pre>
        {footer}
      </div>
    </section>
  );
}
