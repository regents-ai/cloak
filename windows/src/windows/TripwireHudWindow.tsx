import { useEffect } from "react";
import { Eraser, Hand, Laptop, ShieldAlert } from "lucide-react";
import type { TripwireDecision, TripwirePromptEvent } from "../types/cloak";
import { formatInt } from "../lib/format";
import { cloakIpc, isTauriRuntime } from "../lib/ipc";
import { FailClosedHudShell, useHudPrompt } from "./FailClosedHudShell";

const DEFAULT_SAMPLE_PROMPT: TripwirePromptEvent = { id: "preview-sample", appName: "Claude Code", destination: "Direct Venice", secretKinds: ["OpenAI API Key", "Env Secret"], canRerouteLocal: true, timeoutSeconds: 8 };
const resolveTripwire = (p: TripwirePromptEvent, d: TripwireDecision) => cloakIpc.resolveTripwireDecision(p.id, d);

export function TripwireHudWindow({ initialPrompt, onResolvedBrowserPreview }: { initialPrompt?: TripwirePromptEvent; onResolvedBrowserPreview?: (decision: TripwireDecision) => void }) {
  const { prompt, acceptPrompt, decide, failClosed } = useHudPrompt({ initialPrompt, samplePrompt: DEFAULT_SAMPLE_PROMPT, subscribe: cloakIpc.onTripwirePrompt, resolveIpc: resolveTripwire, failClosedDecision: "block", windowLabel: "tripwire", onResolvedBrowserPreview });

  useEffect(() => {
    if (!isTauriRuntime()) return;
    let active = true;
    void cloakIpc.getActiveTripwirePrompt().then((cur) => { if (active && cur) acceptPrompt(cur); });
    return () => { active = false; };
  }, [acceptPrompt]);

  if (!prompt) return null;
  return (
    <FailClosedHudShell promptKey={prompt.id} ariaLabel={`Secret detected in ${prompt.appName}`} timeoutSeconds={prompt.timeoutSeconds} borderClass="border-warn-border" barColorVar="var(--status-amber)" onFailClosed={failClosed}
      icon={<ShieldAlert aria-hidden="true" className="mt-0.5 h-4.5 w-4.5 shrink-0 text-warn" />} title={`Credential Caught · ${prompt.appName}`} subtitle={`Outbound to ${prompt.destination} paused by Cloak Private Data Mask`}
      body={<div className="flex flex-wrap items-center gap-1.5">{prompt.secretKinds.slice(0, 3).map((k) => <span key={k} title={k} className="max-w-full truncate rounded-full px-2 py-0.5 text-[11px] font-semibold text-err bg-err-bg border border-err-border">{k}</span>)}{prompt.secretKinds.length > 3 && <span className="text-[11px] tabular-nums text-muted">+{formatInt(prompt.secretKinds.length - 3)}</span>}</div>}
      actions={<>
        <button type="button" onClick={failClosed} className="inline-flex items-center gap-1.5 rounded-[7px] bg-[#c92a2a] px-3 py-1.5 text-[12px] font-semibold text-white cursor-pointer"><Hand aria-hidden="true" className="h-3.5 w-3.5" />Block</button>
        <button type="button" onClick={() => void decide("scrubAndSend")} className="cloak-btn-secondary inline-flex items-center gap-1.5 text-[12px]"><Eraser aria-hidden="true" className="h-3.5 w-3.5" />Scrub &amp; Send</button>
        {prompt.canRerouteLocal && <button type="button" onClick={() => void decide("rerouteLocal")} className="inline-flex items-center gap-1.5 rounded-[7px] px-2.5 py-1.5 text-[12px] font-semibold text-ok bg-ok-bg border border-ok-border cursor-pointer"><Laptop aria-hidden="true" className="h-3.5 w-3.5" />Reroute Local</button>}
      </>}
    />
  );
}
