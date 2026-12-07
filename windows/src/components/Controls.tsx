import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import { Check, ChevronRight, Copy, X } from "lucide-react";

export interface SegmentedOption<T extends string> {
  value: T;
  label: string;
  disabled?: boolean;
}

/**
 * WAI-ARIA radiogroup segmented control with Left/Right arrow navigation.
 */
export function SegmentedControl<T extends string>({
  ariaLabel,
  options,
  value,
  onChange,
}: {
  ariaLabel: string;
  options: Array<SegmentedOption<T>>;
  value: T | null;
  onChange: (next: T) => void;
}) {
  const buttonsRef = useRef<Array<HTMLButtonElement | null>>([]);

  const handleKeyDown = (index: number, e: React.KeyboardEvent) => {
    const enabled = options
      .map((opt, idx) => ({ opt, idx }))
      .filter(({ opt }) => !opt.disabled);
    if (enabled.length === 0) return;

    const currentEnabledPos = enabled.findIndex((x) => x.idx === index);
    if (e.key === "ArrowRight" || e.key === "ArrowDown") {
      e.preventDefault();
      const next = enabled[(currentEnabledPos + 1) % enabled.length];
      onChange(next.opt.value);
      buttonsRef.current[next.idx]?.focus();
    } else if (e.key === "ArrowLeft" || e.key === "ArrowUp") {
      e.preventDefault();
      const prev =
        enabled[(currentEnabledPos - 1 + enabled.length) % enabled.length];
      onChange(prev.opt.value);
      buttonsRef.current[prev.idx]?.focus();
    }
  };

  return (
    <div
      role="radiogroup"
      aria-label={ariaLabel}
      className="flex max-w-full overflow-x-auto items-center gap-1 rounded-[7px] p-1"
      style={{
        background: "var(--bg-card-subtle)",
        border: "1px solid var(--border-hairline)",
      }}
    >
      {options.map((opt, idx) => {
        const selected = value === opt.value;
        const tabIndex =
          selected || (value === null && idx === 0) ? 0 : -1;
        return (
          <button
            key={opt.value}
            ref={(el) => {
              buttonsRef.current[idx] = el;
            }}
            type="button"
            role="radio"
            aria-checked={selected}
            disabled={opt.disabled}
            tabIndex={tabIndex}
            onKeyDown={(e) => handleKeyDown(idx, e)}
            onClick={() => !opt.disabled && onChange(opt.value)}
            className="flex-1 shrink-0 whitespace-nowrap rounded-[5px] px-3 py-1.5 text-[12.5px] font-medium cursor-pointer disabled:opacity-45 disabled:cursor-not-allowed"
            style={
              selected
                ? {
                    background: "var(--cta-bg)",
                    color: "var(--cta-text)",
                    boxShadow: "0 1px 2px rgba(0,0,0,0.12)",
                  }
                : {
                    background: "transparent",
                    color: "var(--text-secondary)",
                  }
            }
          >
            {opt.label}
          </button>
        );
      })}
    </div>
  );
}

/**
 * Accessible toggle switch (`role="switch"`).
 */
export function Switch({
  checked,
  onChange,
  label,
  disabled = false,
  id,
}: {
  checked: boolean;
  onChange: (next: boolean) => void;
  label: string;
  disabled?: boolean;
  id?: string;
}) {
  return (
    <button
      id={id}
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      disabled={disabled}
      onClick={() => !disabled && onChange(!checked)}
      className="relative inline-flex h-[22px] w-[40px] shrink-0 items-center rounded-full transition-colors duration-150 ease-[var(--ease-out)] cursor-pointer disabled:opacity-45 disabled:cursor-not-allowed"
      style={{
        background: checked ? "var(--status-green)" : "var(--border-strong)",
      }}
    >
      <span
        aria-hidden="true"
        className="inline-block h-[16px] w-[16px] rounded-full bg-white shadow-xs transition-transform duration-150 ease-[var(--ease-out)] cloak-reduce-no-transform"
        style={{
          transform: checked ? "translateX(21px)" : "translateX(3px)",
        }}
      />
    </button>
  );
}

/**
 * Progressive-disclosure accordion row matching Cloak v0.6.3 grouped forms.
 */
export function Disclosure({
  title,
  subtitle,
  open,
  onToggle,
  children,
}: {
  title: string;
  subtitle?: string;
  open: boolean;
  onToggle: () => void;
  children: ReactNode;
}) {
  const panelId = useId();
  return (
    <div
      className="rounded-[8px]"
      style={{
        border: "1px solid var(--border-hairline)",
        background: "var(--bg-card-subtle)",
      }}
    >
      <button
        type="button"
        aria-expanded={open}
        aria-controls={panelId}
        onClick={onToggle}
        className="flex w-full items-center justify-between gap-2 px-3.5 py-2.5 text-left text-[13px] font-medium cursor-pointer rounded-[8px] transition-colors duration-150"
        style={{ color: "var(--text-primary)" }}
      >
        <span className="flex items-center gap-2 min-w-0">
          <ChevronRight
            aria-hidden="true"
            className="h-4 w-4 shrink-0 transition-transform duration-150 ease-[var(--ease-out)] cloak-reduce-no-transform"
            style={{
              color: "var(--text-muted)",
              transform: open ? "rotate(90deg)" : "rotate(0deg)",
            }}
          />
          <span className="truncate">{title}</span>
          {subtitle && (
            <span
              className="hidden sm:inline truncate text-[12px] font-normal"
              style={{ color: "var(--text-muted)" }}
            >
              {subtitle}
            </span>
          )}
        </span>
      </button>
      {open && (
        <div
          id={panelId}
          className="cloak-disclosure-panel px-3.5 pb-3.5 pt-2 space-y-3"
          style={{ borderTop: "1px solid var(--border-hairline)" }}
        >
          {children}
        </div>
      )}
    </div>
  );
}

/**
 * Monospace copyable code snippet with visual checkmark feedback. A `multiline`
 * snippet wraps its lines instead of cutting one line off, and shows up to
 * eight lines, scrolling for more.
 */
export function CopySnippet({
  value,
  label,
  onCopied,
  multiline = false,
  autoFocus = false,
}: {
  value: string;
  label?: string;
  onCopied?: (msg: string) => void;
  multiline?: boolean;
  autoFocus?: boolean;
}) {
  const [copied, setCopied] = useState(false);

  const handleCopy = async () => {
    try {
      await navigator.clipboard.writeText(value);
      setCopied(true);
      onCopied?.(label ? `Copied ${label}` : "Copied to clipboard");
      window.setTimeout(() => setCopied(false), 1600);
    } catch {
      onCopied?.("Select text to copy manually");
    }
  };

  return (
    <div
      className={`flex justify-between gap-2 rounded-[6px] px-2.5 py-1.5 ${multiline ? "items-start" : "items-center"}`}
      style={{
        background: "var(--bg-input)",
        border: "1px solid var(--border-hairline)",
      }}
    >
      <code
        className={`font-mono-cloak min-w-0 flex-1 text-[12px] select-all ${
          multiline
            ? "max-h-[8lh] overflow-y-auto whitespace-pre-wrap leading-[1.5] [overflow-wrap:anywhere]"
            : "truncate"
        }`}
      >
        {value}
      </code>
      <button
        type="button"
        autoFocus={autoFocus}
        onClick={handleCopy}
        aria-label={label ? `Copy ${label}` : "Copy snippet"}
        className="inline-flex shrink-0 items-center gap-1 rounded-[5px] px-2 py-1 text-[11.5px] font-medium cursor-pointer transition-colors duration-150"
        style={{
          background: copied ? "var(--status-green-bg)" : "var(--bg-hover)",
          color: copied ? "var(--status-green)" : "var(--text-secondary)",
        }}
      >
        {copied ? (
          <>
            <Check aria-hidden="true" className="h-3.5 w-3.5" />
            <span>Copied</span>
          </>
        ) : (
          <>
            <Copy aria-hidden="true" className="h-3.5 w-3.5" />
            <span>Copy</span>
          </>
        )}
      </button>
    </div>
  );
}

/**
 * Status pill that always pairs an icon/dot and visible text (WCAG 1.4.1).
 */
export function StatusPill({
  tone,
  icon,
  children,
}: {
  tone: "green" | "amber" | "red" | "blue" | "neutral";
  icon?: ReactNode;
  children: ReactNode;
}) {
  const styles =
    tone === "green"
      ? {
          color: "var(--status-green)",
          background: "var(--status-green-bg)",
          borderColor: "var(--status-green-border)",
        }
      : tone === "amber"
        ? {
            color: "var(--status-amber)",
            background: "var(--status-amber-bg)",
            borderColor: "var(--status-amber-border)",
          }
        : tone === "red"
          ? {
              color: "var(--status-red)",
              background: "var(--status-red-bg)",
              borderColor: "var(--status-red-border)",
            }
          : tone === "blue"
            ? {
                color: "var(--status-blue)",
                background: "color-mix(in srgb, var(--status-blue) 12%, transparent)",
                borderColor: "color-mix(in srgb, var(--status-blue) 30%, transparent)",
              }
            : {
                color: "var(--text-secondary)",
                background: "var(--bg-hover)",
                borderColor: "var(--border-hairline)",
              };

  return (
    <span
      className="inline-flex shrink-0 whitespace-nowrap items-center gap-1 rounded-full border px-2 py-0.5 text-[11.5px] font-semibold leading-tight"
      style={styles}
    >
      {icon}
      <span>{children}</span>
    </span>
  );
}

/**
 * A modal dialog. The browser keeps the keyboard inside it and switches off the screen behind;
 * Escape, the close button and a press outside close it, and focus returns to where it was.
 * A field marked `data-autofocus` takes the keyboard when the dialog opens.
 */
export function Modal({
  open,
  title,
  subtitle,
  onClose,
  children,
  maxWidth = "max-w-lg",
}: {
  open: boolean;
  title: string;
  subtitle?: string;
  onClose: () => void;
  children: ReactNode;
  maxWidth?: string;
}) {
  const titleId = useId();
  const dialogRef = useRef<HTMLDialogElement | null>(null);

  useEffect(() => {
    const dialog = dialogRef.current;
    if (!open || !dialog) return;
    const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    if (!dialog.open) dialog.showModal();
    (dialog.querySelector<HTMLElement>("[data-autofocus]") ?? dialog).focus();
    return () => opener?.focus();
  }, [open]);

  if (!open) return null;

  return (
    <dialog
      ref={dialogRef}
      aria-labelledby={titleId}
      tabIndex={-1}
      onCancel={(e) => {
        e.preventDefault();
        onClose();
      }}
      onClose={onClose}
      onMouseDown={(e) => {
        // A press on the dimmed area lands on the dialog element, outside its box.
        const box = e.currentTarget.getBoundingClientRect();
        const outside = e.clientX < box.left || e.clientX > box.right || e.clientY < box.top || e.clientY > box.bottom;
        if (outside) onClose();
      }}
      className={`cloak-modal m-auto w-[calc(100vw-2rem)] ${maxWidth} max-h-[85vh] overflow-y-auto overscroll-contain rounded-[12px] p-5 backdrop:bg-[rgba(10,10,10,0.45)] backdrop:backdrop-blur-[3px]`}
      style={{
        background: "var(--bg-card)",
        color: "var(--text-primary)",
        border: "1px solid var(--border-strong)",
        boxShadow: "var(--shadow-float)",
      }}
    >
      <div className="flex items-start justify-between gap-3 pb-3" style={{ borderBottom: "1px solid var(--border-hairline)" }}>
        <div className="min-w-0">
          <h2 id={titleId} className="text-[15px] font-semibold tracking-tight">
            {title}
          </h2>
          {subtitle && (
            <p className="mt-0.5 text-[12px]" style={{ color: "var(--text-secondary)" }}>
              {subtitle}
            </p>
          )}
        </div>
        <button
          type="button"
          onClick={onClose}
          aria-label="Close dialog"
          className="inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-[6px] cursor-pointer"
          style={{ color: "var(--text-secondary)", background: "var(--bg-hover)" }}
        >
          <X aria-hidden="true" className="h-4 w-4" />
        </button>
      </div>
      <div className="pt-4">{children}</div>
    </dialog>
  );
}

/**
 * High-stakes destructive confirmation button with asymmetric press-and-hold timing:
 * slow linear `clip-path` fill while held (`durationMs`), snappy `200ms var(--ease-out)`
 * snap-back if released early. Supports both pointer hold and keyboard Space/Enter hold.
 */
export function HoldToConfirmButton({
  onConfirm,
  children,
  holdingLabel,
  durationMs = 1500,
  disabled = false,
  className = "cloak-btn-danger",
}: {
  onConfirm: () => void | Promise<void>;
  children: ReactNode;
  holdingLabel?: ReactNode;
  durationMs?: number;
  disabled?: boolean;
  className?: string;
}) {
  const [holding, setHolding] = useState(false);
  const timerRef = useRef<number | null>(null);
  const confirmedRef = useRef(false);

  const cancel = () => {
    if (timerRef.current !== null) {
      window.clearTimeout(timerRef.current);
      timerRef.current = null;
    }
    setHolding(false);
  };

  useEffect(() => cancel, []);

  useEffect(() => {
    if (disabled) cancel();
  }, [disabled]);

  const begin = () => {
    if (disabled || holding) return;
    confirmedRef.current = false;
    setHolding(true);
    timerRef.current = window.setTimeout(() => {
      timerRef.current = null;
      confirmedRef.current = true;
      setHolding(false);
      void onConfirm();
    }, durationMs);
  };

  return (
    <button
      type="button"
      disabled={disabled}
      data-holding={holding ? "true" : undefined}
      aria-description={`Press and hold for ${(durationMs / 1000).toFixed(1)} seconds to confirm`}
      title={`Hold ${(durationMs / 1000).toFixed(1)}s to confirm`}
      onPointerDown={(e) => {
        if (e.button !== 0 && e.pointerType === "mouse") return;
        e.currentTarget.setPointerCapture?.(e.pointerId);
        begin();
      }}
      onPointerUp={(e) => {
        e.currentTarget.releasePointerCapture?.(e.pointerId);
        cancel();
      }}
      onPointerCancel={cancel}
      onLostPointerCapture={cancel}
      onKeyDown={(e) => {
        if ((e.key === " " || e.key === "Enter") && !e.repeat) {
          e.preventDefault();
          begin();
        }
      }}
      onKeyUp={(e) => {
        if (e.key === " " || e.key === "Enter") {
          e.preventDefault();
          cancel();
        }
      }}
      onBlur={cancel}
      onClick={(e) => {
        // Prevent plain single clicks from bypassing the hold confirmation.
        if (!confirmedRef.current) e.preventDefault();
      }}
      className={`cloak-hold-btn ${className}`}
    >
      <span
        aria-hidden="true"
        className="cloak-hold-overlay"
        style={holding && durationMs !== 1500 ? { transitionDuration: `${durationMs}ms` } : undefined}
      />
      <span className="relative z-10 inline-flex items-center gap-1.5">
        {holding && holdingLabel ? holdingLabel : children}
      </span>
    </button>
  );
}
