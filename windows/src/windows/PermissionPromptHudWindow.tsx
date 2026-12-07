import { useCallback, useEffect, useRef, useState } from "react";
import { Check, Clock, ShieldBan, ShieldCheck } from "lucide-react";
import {
  AI_PROFILE_CATEGORIES,
  type AiProfileCategory,
  type ContextPermissionDecision,
  type ContextPermissionPrompt,
} from "../types/cloak";
import { parityIpc } from "../lib/parityIpc";
import { isTauriRuntime } from "../lib/ipc";

const SAMPLE_PROMPT: ContextPermissionPrompt = {
  promptId: "preview-perm-1",
  appId: "app-claude-code",
  appName: "Claude Code",
  scope: "read_ai_profile",
  scopeTitle: "Read Portable AI Profile",
  detail: "Preview: requesting approved Portable AI Profile categories via MCP",
  timeoutSeconds: 25,
};

export function PermissionPromptHudWindow({
  initialPrompt,
  onResolvedBrowserPreview,
}: {
  initialPrompt?: ContextPermissionPrompt;
  onResolvedBrowserPreview?: (decision: ContextPermissionDecision) => void;
}) {
  const [prompt, setPrompt] = useState<ContextPermissionPrompt | null>(
    () => initialPrompt ?? (isTauriRuntime() ? null : SAMPLE_PROMPT)
  );
  const [selectedCategories, setSelectedCategories] = useState<AiProfileCategory[]>(
    AI_PROFILE_CATEGORIES.map((c) => c.id)
  );
  const [secondsLeft, setSecondsLeft] = useState(
    Math.max(5, initialPrompt?.timeoutSeconds ?? SAMPLE_PROMPT.timeoutSeconds)
  );
  const resolvedRef = useRef(false);
  const onResolvedRef = useRef(onResolvedBrowserPreview);
  onResolvedRef.current = onResolvedBrowserPreview;

  const decide = useCallback(
    async (decision: ContextPermissionDecision) => {
      if (!prompt || resolvedRef.current) return;
      resolvedRef.current = true;
      try {
        await parityIpc.respondPermissionPrompt(prompt.promptId, decision);
        if (isTauriRuntime()) {
          setPrompt(null);
        }
        onResolvedRef.current?.(decision);
      } catch {
        resolvedRef.current = false;
      }
    },
    [prompt]
  );

  // Fetch any active prompt on mount + subscribe to live prompts
  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | undefined;
    if (isTauriRuntime()) {
      void parityIpc.getActivePermissionPrompt().then((current) => {
        if (active && current) {
          resolvedRef.current = false;
          setPrompt(current);
          setSecondsLeft(Math.max(5, current.timeoutSeconds));
        }
      });
    }
    void parityIpc
      .onPermissionPrompt((incoming) => {
        if (!active) return;
        resolvedRef.current = false;
        setPrompt(incoming);
        setSelectedCategories(AI_PROFILE_CATEGORIES.map((c) => c.id));
        setSecondsLeft(Math.max(5, incoming.timeoutSeconds));
      })
      .then((fn) => {
        if (active) unlisten = fn;
        else fn();
      });
    return () => {
      active = false;
      unlisten?.();
    };
  }, []);

  // Escape always fails closed -> Deny
  useEffect(() => {
    if (!prompt) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        void decide({ allowed: false, duration: null, allowedProfileCategories: [] });
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [prompt, decide]);

  // 25-second fail-closed countdown timer (updates React state once per whole second;
  // progress bar runs off-main-thread via GPU-composited `.cloak-countdown-bar`).
  useEffect(() => {
    if (!prompt) return;
    const startedAt = performance.now();
    const totalMs = Math.max(5, prompt.timeoutSeconds) * 1000;
    resolvedRef.current = false;
    setSecondsLeft(Math.ceil(totalMs / 1000));

    const timer = window.setInterval(() => {
      const left = Math.max(0, totalMs - (performance.now() - startedAt));
      const nextSec = Math.ceil(left / 1000);
      setSecondsLeft((prev) => (prev === nextSec ? prev : nextSec));
      if (left <= 0) {
        window.clearInterval(timer);
        void decide({ allowed: false, duration: null, allowedProfileCategories: [] });
      }
    }, 200);

    return () => window.clearInterval(timer);
  }, [prompt, decide]);

  if (!prompt) return null;

  const totalMs = Math.max(5, prompt.timeoutSeconds) * 1000;
  const isProfileScope = prompt.scope === "read_ai_profile";

  const toggleCategory = (id: AiProfileCategory) => {
    setSelectedCategories((prev) =>
      prev.includes(id) ? prev.filter((c) => c !== id) : [...prev, id]
    );
  };

  return (
    <div
      role="alertdialog"
      aria-label={`Permission request from ${prompt.appName}`}
      className="flex h-full w-full flex-col justify-between rounded-[12px] p-4 select-none"
      style={{
        background: "var(--bg-card)",
        border: "1px solid var(--border-strong)",
        boxShadow: "var(--shadow-float)",
      }}
    >
      <div className="space-y-2.5">
        <div className="flex items-start justify-between gap-2">
          <div className="flex items-start gap-2.5 min-w-0">
            <ShieldCheck
              aria-hidden="true"
              className="mt-0.5 h-4.5 w-4.5 shrink-0"
              style={{ color: "var(--status-blue)" }}
            />
            <div className="min-w-0">
              <p className="truncate text-[13.5px] font-semibold leading-tight">
                {prompt.appName} requests local context
              </p>
              <p className="truncate text-[12px] font-medium" style={{ color: "var(--status-blue)" }}>
                {prompt.scopeTitle}
              </p>
            </div>
          </div>
          <span
            className="tabular-nums shrink-0 rounded-full px-2 py-0.5 text-[11.5px] font-semibold"
            style={{
              color: "var(--status-amber)",
              background: "var(--status-amber-bg)",
            }}
          >
            {secondsLeft}s
          </span>
        </div>

        <p className="text-[11.5px] leading-snug" style={{ color: "var(--text-secondary)" }}>
          {prompt.detail}
        </p>

        {isProfileScope && (
          <fieldset className="space-y-1">
            <legend className="text-[11px] font-semibold" style={{ color: "var(--text-muted)" }}>
              Allowed Portable AI Profile categories
            </legend>
            <div className="flex flex-wrap gap-1.5">
              {AI_PROFILE_CATEGORIES.map((cat) => {
                const checked = selectedCategories.includes(cat.id);
                return (
                  <label
                    key={cat.id}
                    className="inline-flex items-center gap-1 rounded-[6px] px-2 py-1 text-[11px] cursor-pointer"
                    style={{
                      background: checked ? "var(--bg-active)" : "var(--bg-card-subtle)",
                      border: "1px solid var(--border-hairline)",
                    }}
                  >
                    <input
                      type="checkbox"
                      checked={checked}
                      onChange={() => toggleCategory(cat.id)}
                    />
                    <span>{cat.title}</span>
                  </label>
                );
              })}
            </div>
          </fieldset>
        )}
      </div>

      <div className="space-y-2.5">
        <div
          className="h-[3px] w-full overflow-hidden rounded-full"
          style={{ background: "var(--bg-hover)" }}
          aria-hidden="true"
        >
          <div
            key={prompt.promptId}
            className="cloak-countdown-bar h-full rounded-full"
            style={{ animationDuration: `${totalMs}ms`, background: "var(--status-blue)" }}
          />
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <button
            type="button"
            className="inline-flex items-center gap-1 rounded-[7px] px-3 py-1.5 text-[12px] font-semibold text-white cursor-pointer"
            style={{ background: "#c92a2a" }}
            onClick={() =>
              void decide({ allowed: false, duration: null, allowedProfileCategories: [] })
            }
          >
            <ShieldBan aria-hidden="true" className="h-3.5 w-3.5" />
            Deny (Esc)
          </button>
          <button
            type="button"
            className="cloak-btn-secondary inline-flex items-center gap-1 text-[12px]"
            disabled={isProfileScope && selectedCategories.length === 0}
            onClick={() =>
              void decide({
                allowed: true,
                duration: "once",
                allowedProfileCategories: isProfileScope ? selectedCategories : [],
              })
            }
          >
            <Check aria-hidden="true" className="h-3.5 w-3.5" />
            Allow once
          </button>
          <button
            type="button"
            className="cloak-btn-primary ml-auto inline-flex items-center gap-1 text-[12px]"
            disabled={isProfileScope && selectedCategories.length === 0}
            onClick={() =>
              void decide({
                allowed: true,
                duration: "one_hour",
                allowedProfileCategories: isProfileScope ? selectedCategories : [],
              })
            }
          >
            <Clock aria-hidden="true" className="h-3.5 w-3.5" />
            Allow 1 hour
          </button>
        </div>
      </div>
    </div>
  );
}
