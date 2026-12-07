import { useCallback, useEffect, useRef, useState } from "react";
import { Check, Clock, ShieldBan, ShieldCheck } from "lucide-react";
import { AI_PROFILE_CATEGORIES, type AiProfileCategory, type ContextPermissionDecision, type ContextPermissionPrompt } from "../types/cloak";
import { parityIpc } from "../lib/parityIpc";
import { isTauriRuntime } from "../lib/ipc";
import { useTauriEvent } from "../lib/hooks";
import { FailClosedHudShell } from "./FailClosedHudShell";

const SAMPLE_PROMPT: ContextPermissionPrompt = {
  promptId: "preview-perm-1", appId: "app-claude-code", appName: "Claude Code", scope: "read_ai_profile",
  scopeTitle: "Read Portable AI Profile", detail: "Preview: requesting approved Portable AI Profile categories via MCP", timeoutSeconds: 25,
};
const ALL_CATEGORIES = AI_PROFILE_CATEGORIES.map((c) => c.id);
const DENY_DECISION: ContextPermissionDecision = { allowed: false, duration: null, allowedProfileCategories: [] };

export function PermissionPromptHudWindow({
  initialPrompt, onResolvedBrowserPreview,
}: { initialPrompt?: ContextPermissionPrompt; onResolvedBrowserPreview?: (decision: ContextPermissionDecision) => void }) {
  const [prompt, setPrompt] = useState<ContextPermissionPrompt | null>(() => initialPrompt ?? (isTauriRuntime() ? null : SAMPLE_PROMPT));
  const [selectedCategories, setSelectedCategories] = useState<AiProfileCategory[]>(ALL_CATEGORIES);
  const resolvedRef = useRef(false);

  const decide = useCallback(async (decision: ContextPermissionDecision) => {
    if (!prompt || resolvedRef.current) return;
    resolvedRef.current = true;
    try {
      await parityIpc.respondPermissionPrompt(prompt.promptId, decision);
      if (isTauriRuntime()) setPrompt(null);
      onResolvedBrowserPreview?.(decision);
    } catch { resolvedRef.current = false; }
  }, [prompt, onResolvedBrowserPreview]);

  useEffect(() => {
    let active = true;
    if (isTauriRuntime()) {
      void parityIpc.getActivePermissionPrompt().then((cur) => {
        if (active && cur) { resolvedRef.current = false; setPrompt(cur); }
      });
    }
    return () => { active = false; };
  }, []);

  useTauriEvent(parityIpc.onPermissionPrompt, (incoming) => {
    resolvedRef.current = false; setPrompt(incoming); setSelectedCategories(ALL_CATEGORIES);
  });
  const failClosed = useCallback(() => { void decide(DENY_DECISION); }, [decide]);

  if (!prompt) return null;
  const isProfileScope = prompt.scope === "read_ai_profile";
  const allowDisabled = isProfileScope && selectedCategories.length === 0;
  const allow = (duration: "once" | "one_hour") =>
    void decide({ allowed: true, duration, allowedProfileCategories: isProfileScope ? selectedCategories : [] });

  return (
    <FailClosedHudShell
      promptKey={prompt.promptId} ariaLabel={`Permission request from ${prompt.appName}`}
      timeoutSeconds={prompt.timeoutSeconds} minSeconds={5} paddingClass="p-4"
      borderClass="border-strong" barColorVar="var(--status-blue)" onFailClosed={failClosed}
      icon={<ShieldCheck aria-hidden="true" className="mt-0.5 h-4.5 w-4.5 shrink-0 text-info" />}
      title={`${prompt.appName} requests local context`} subtitle={prompt.scopeTitle} subtitleClass="text-[12px] font-medium text-info"
      body={
        <>
          <p className="text-[11.5px] leading-snug text-sec">{prompt.detail}</p>
          {isProfileScope && (
            <fieldset className="space-y-1">
              <legend className="text-[11px] font-semibold text-muted">Allowed Portable AI Profile categories</legend>
              <div className="flex flex-wrap gap-1.5">
                {AI_PROFILE_CATEGORIES.map((cat) => {
                  const checked = selectedCategories.includes(cat.id);
                  return (
                    <label key={cat.id} className={`inline-flex items-center gap-1 rounded-[6px] px-2 py-1 text-[11px] cursor-pointer border border-hairline ${checked ? "bg-active" : "bg-subtle"}`}>
                      <input type="checkbox" checked={checked}
                        onChange={() => setSelectedCategories((p) => (p.includes(cat.id) ? p.filter((c) => c !== cat.id) : [...p, cat.id]))} />
                      <span>{cat.title}</span>
                    </label>
                  );
                })}
              </div>
            </fieldset>
          )}
        </>
      }
      actions={
        <>
          <button type="button" onClick={failClosed}
            className="inline-flex items-center gap-1 rounded-[7px] bg-[#c92a2a] px-3 py-1.5 text-[12px] font-semibold text-white cursor-pointer">
            <ShieldBan aria-hidden="true" className="h-3.5 w-3.5" />Deny (Esc)
          </button>
          <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1 text-[12px]" disabled={allowDisabled} onClick={() => allow("once")}>
            <Check aria-hidden="true" className="h-3.5 w-3.5" />Allow once
          </button>
          <button type="button" className="cloak-btn-primary ml-auto inline-flex items-center gap-1 text-[12px]" disabled={allowDisabled} onClick={() => allow("one_hour")}>
            <Clock aria-hidden="true" className="h-3.5 w-3.5" />Allow 1 hour
          </button>
        </>
      }
    />
  );
}
