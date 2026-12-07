import { useCallback, useRef, useState } from "react";
import { Eraser, Hand, Laptop, ShieldAlert } from "lucide-react";
import type { TripwireDecision, TripwirePromptEvent } from "../types/cloak";
import { cloakIpc, isTauriRuntime } from "../lib/ipc";
import { useTauriEvent } from "../lib/hooks";
import { FailClosedHudShell } from "./FailClosedHudShell";

const DEFAULT_SAMPLE_PROMPT: TripwirePromptEvent = {
  id: "preview-sample", appName: "Claude Code", destination: "Direct Venice",
  secretKinds: ["OpenAI API Key", "Env Secret"], canRerouteLocal: true, timeoutSeconds: 8,
};

export function TripwireHudWindow({
  initialPrompt, onResolvedBrowserPreview,
}: { initialPrompt?: TripwirePromptEvent; onResolvedBrowserPreview?: (decision: TripwireDecision) => void }) {
  const [prompt, setPrompt] = useState<TripwirePromptEvent | null>(() => initialPrompt ?? (isTauriRuntime() ? null : DEFAULT_SAMPLE_PROMPT));
  const resolvedRef = useRef(false);

  const decide = useCallback(async (decision: TripwireDecision) => {
    if (!prompt || resolvedRef.current) return;
    resolvedRef.current = true;
    try {
      await cloakIpc.resolveTripwireDecision(prompt.id, decision);
      if (isTauriRuntime()) setPrompt(null);
      onResolvedBrowserPreview?.(decision);
    } catch { resolvedRef.current = false; }
  }, [prompt, onResolvedBrowserPreview]);

  useTauriEvent(cloakIpc.onTripwirePrompt, (incoming) => { resolvedRef.current = false; setPrompt(incoming); });
  const failClosed = useCallback(() => { void decide("block"); }, [decide]);

  if (!prompt) return null;
  return (
    <FailClosedHudShell
      promptKey={prompt.id} ariaLabel={`Secret detected in ${prompt.appName}`} timeoutSeconds={prompt.timeoutSeconds}
      borderClass="border-warn-border" barColorVar="var(--status-amber)" onFailClosed={failClosed}
      icon={<ShieldAlert aria-hidden="true" className="mt-0.5 h-4.5 w-4.5 shrink-0 text-warn" />}
      title={`Secret Detected · ${prompt.appName}`}
      subtitle={`Outbound to ${prompt.destination} paused by Cloak Privacy Shield`}
      body={
        <div className="flex flex-wrap items-center gap-1.5">
          {prompt.secretKinds.slice(0, 3).map((kind) => (
            <span key={kind} className="rounded-full px-2 py-0.5 text-[11px] font-semibold text-err bg-err-bg border border-err-border">{kind}</span>
          ))}
          {prompt.secretKinds.length > 3 && <span className="text-[11px] text-muted">+{prompt.secretKinds.length - 3}</span>}
        </div>
      }
      actions={
        <>
          <button type="button" onClick={() => void decide("block")}
            className="inline-flex items-center gap-1.5 rounded-[7px] bg-[#c92a2a] px-3 py-1.5 text-[12px] font-semibold text-white cursor-pointer">
            <Hand aria-hidden="true" className="h-3.5 w-3.5" />Block
          </button>
          <button type="button" onClick={() => void decide("scrubAndSend")} className="cloak-btn-secondary inline-flex items-center gap-1.5 text-[12px]">
            <Eraser aria-hidden="true" className="h-3.5 w-3.5" />Scrub &amp; Send
          </button>
          {prompt.canRerouteLocal && (
            <button type="button" onClick={() => void decide("rerouteLocal")}
              className="inline-flex items-center gap-1.5 rounded-[7px] px-2.5 py-1.5 text-[12px] font-semibold text-ok bg-ok-bg border border-ok-border cursor-pointer">
              <Laptop aria-hidden="true" className="h-3.5 w-3.5" />Reroute Local
            </button>
          )}
        </>
      }
    />
  );
}
