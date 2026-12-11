import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ArrowUpRight, CheckCircle2, FlaskConical, List, LoaderCircle, Shield, Terminal } from "lucide-react";
import type { AppStateSnapshot, DetectedCodingTool, SecretFirewallDemoResult } from "../types/cloak";
import { useKeyedAsync } from "../lib/hooks";
import { cloakIpc } from "../lib/ipc";
import { deviceNoun } from "../lib/platform";
import { QUICKSTART_STEPS, claudeCodeEnvSnippet, defaultQuickstartShell, openAICompatibleEnvSnippet, selectFeaturedCodingTools, syntheticSecretCheckSnippet, type QuickstartShell, type QuickstartStepId } from "../lib/codingAgentQuickstart";
import { Modal, StatusPill } from "./Controls";
import { CopyButton, SubtlePanel } from "./primitives";

interface CodingAgentQuickstartModalProps { open: boolean; state: AppStateSnapshot; onStateUpdated: (next: AppStateSnapshot) => void; onOpenConnectedApps: () => void; onOpenLiveTraffic: () => void; onAnnounce: (msg: string) => void; onClose: () => void }
const StepHeader = ({ n, title, desc }: { n: number; title: string; desc: string }) => (
  <div><p className="text-[10.5px] font-semibold uppercase tracking-wider text-info">Step {n}</p><h3 className="text-[15px] font-semibold">{title}</h3><p className="mt-0.5 text-[12.5px] text-sec">{desc}</p></div>
);
const SnippetBlock = ({ title, code, buttonLabel, announceMsg, caption, onAnnounce }: { title: string; code: string; buttonLabel: string; announceMsg: string; caption?: string; onAnnounce: (m: string) => void }) => (
  <SubtlePanel className="rounded-[10px] space-y-2">
    <div className="flex items-center justify-between gap-2">
      <span className="text-[12px] font-semibold text-sec">{title}</span>
      <CopyButton value={code} label={buttonLabel} onAnnounce={onAnnounce} announceMsg={announceMsg} className="cloak-btn-secondary text-[11.5px]" />
    </div>
    <pre className="overflow-x-auto rounded-[8px] bg-card border border-hairline p-2.5 font-mono-cloak text-[11.5px] leading-relaxed select-all text-ink">{code}</pre>
    {caption && <p className="text-[11px] text-muted">{caption}</p>}
  </SubtlePanel>
);

export function CodingAgentQuickstartModal({ open, state, onStateUpdated, onOpenConnectedApps, onOpenLiveTraffic, onAnnounce, onClose }: CodingAgentQuickstartModalProps) {
  const [step, setStep] = useState<QuickstartStepId>("connect"), [shell, setShell] = useState<QuickstartShell>(() => defaultQuickstartShell(state.platform));
  const [featuredTools, setFeaturedTools] = useState<DetectedCodingTool[]>([]), [wireMessage, setWireMessage] = useState<string | null>(null), [demoReport, setDemoReport] = useState<SecretFirewallDemoResult | null>(null);
  const contentRef = useRef<HTMLDivElement | null>(null), demoAutoRef = useRef(false), op = useKeyedAsync(), doorPort = state.doorPort || 8742, device = deviceNoun(state.platform);
  const scanTools = useCallback(() => void op.run("scan", async () => { try { setFeaturedTools(selectFeaturedCodingTools(await cloakIpc.detectCodingTools())); } catch { setFeaturedTools([]); } }), [op.run]);
  const runDemo = useCallback(() => void op.run("demo", async () => setDemoReport(await cloakIpc.runSecretFirewallDemo())), [op.run]);

  useEffect(() => { if (!open) { demoAutoRef.current = false; return; } setStep("connect"); setShell(defaultQuickstartShell(state.platform)); setWireMessage(null); op.clearError(); scanTools(); }, [open, state.platform, scanTools]);
  useEffect(() => { if (!open) return; contentRef.current?.closest("dialog")?.scrollTo({ top: 0 }); if ((step === "verifySecret" || step === "inspectOutbound") && !demoReport && !demoAutoRef.current && !op.isBusy("demo")) { demoAutoRef.current = true; runDemo(); } }, [open, step, demoReport, op.isBusy, runDemo]);

  const stepIndex = QUICKSTART_STEPS.findIndex((s) => s.id === step), currentStep = QUICKSTART_STEPS[stepIndex] ?? QUICKSTART_STEPS[0];
  const prevStep = stepIndex > 0 ? QUICKSTART_STEPS[stepIndex - 1] : null, nextStep = stepIndex < QUICKSTART_STEPS.length - 1 ? QUICKSTART_STEPS[stepIndex + 1] : null;
  const claudeSnippet = useMemo(() => claudeCodeEnvSnippet(doorPort, shell), [doorPort, shell]);
  const openAiSnippet = useMemo(() => openAICompatibleEnvSnippet(doorPort, shell), [doorPort, shell]);
  const secretSnippet = useMemo(() => syntheticSecretCheckSnippet(doorPort, shell), [doorPort, shell]);

  return (
    <Modal open={open} onClose={onClose} maxWidth="max-w-2xl" title="Coding-Agent Protection Quickstart" subtitle={`Route Claude Code, Antigravity, ChatGPT, OpenCode, Goose, or Grok through Cloak (127.0.0.1:${doorPort}) — no cloud account or VM required.`}>
      <div ref={contentRef} className="space-y-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2">{state.completedCodingAgentQuickstart ? <StatusPill tone="green">Completed</StatusPill> : <StatusPill tone="blue">Step {currentStep.stepNumber} of 3</StatusPill>}<StatusPill tone="neutral">127.0.0.1:{doorPort}</StatusPill></div>
          <div className="inline-flex rounded-[7px] bg-subtle border border-hairline p-0.5 text-[11px]" role="group" aria-label="Snippet shell format">{(["powershell", "bash"] as const).map((f) => <button key={f} type="button" aria-pressed={shell === f} onClick={() => setShell(f)} className={`rounded-[5px] px-2 py-0.5 font-medium cursor-pointer transition-colors ${shell === f ? "bg-cta text-cta-text" : "text-sec"}`}>{f === "powershell" ? "PowerShell" : "Bash / WSL"}</button>)}</div>
        </div>
        <nav aria-label="Quickstart steps" className="grid grid-cols-3 gap-2">
          {QUICKSTART_STEPS.map((item, idx) => {
            const active = item.id === step, prior = idx < stepIndex;
            return (
              <button key={item.id} type="button" aria-current={active ? "step" : undefined} onClick={() => setStep(item.id)}
                className={`flex items-center justify-center gap-2 rounded-[8px] border px-2.5 py-2 text-[12px] cursor-pointer transition-colors ${active ? "bg-[color-mix(in_srgb,var(--status-blue)_12%,var(--bg-card))] border-[color-mix(in_srgb,var(--status-blue)_38%,transparent)] text-ink" : "bg-subtle border-hairline text-sec"}`}>
                <span className={`inline-flex h-5 w-5 shrink-0 items-center justify-center rounded-full text-[11px] font-bold tabular-nums ${active ? "bg-info text-white" : prior ? "bg-ok-bg text-ok" : "bg-hover text-muted"}`}>{item.stepNumber}</span>
                <span className={active ? "font-semibold" : "font-medium"}>{item.shortTitle}</span>
              </button>
            );
          })}
        </nav>

        {step === "connect" && (
          <div className="space-y-3.5">
            <StepHeader n={1} title={`Connect Your Coding Agent (127.0.0.1:${doorPort})`} desc="Point your coding CLI at Cloak's localhost gateway so every outbound request goes through secret blocking and PII masking." />
            <SubtlePanel className="rounded-[10px] p-3.5 space-y-2.5">
              <div className="flex items-center justify-between gap-2"><span className="inline-flex items-center gap-1.5 text-[12px] font-semibold text-sec"><Terminal aria-hidden="true" className="h-3.5 w-3.5" />Detected Coding CLIs on PATH</span><button type="button" className="cloak-btn-secondary inline-flex items-center gap-1 text-[11.5px]" onClick={() => { onClose(); onOpenConnectedApps(); }}>Open Connected Apps<ArrowUpRight aria-hidden="true" className="h-3.5 w-3.5" /></button></div>
              {op.isBusy("scan") ? <p className="flex items-center gap-2 text-[12px] text-sec"><LoaderCircle aria-hidden="true" className="h-3.5 w-3.5 animate-spin" />Scanning PATH for claude, codex, opencode, goose, and grok…</p> : !featuredTools.length ? <p className="text-[12px] text-sec">No featured coding CLIs found on PATH yet (checked claude, codex, opencode, goose, grok). You can still copy an env snippet below or connect any app in Connected Apps.</p> : (
                <ul className="space-y-2">{featuredTools.map((t) => (
                  <li key={`${t.id}:${t.wsl}`} className="flex flex-wrap items-center justify-between gap-3 rounded-[8px] bg-card border border-hairline px-3 py-2">
                    <div className="min-w-0">
                      <p className="text-[12.5px] font-medium truncate">{t.name}{t.wsl ? " (WSL)" : ""}</p>
                      <p className="font-mono-cloak text-[11px] truncate text-muted" title={t.path}>{t.path}</p>
                    </div>
                    <div className="flex shrink-0 items-center gap-2">
                      <StatusPill tone={t.wired && !t.wsl ? "green" : "neutral"}>{t.wired && !t.wsl ? "Connected" : "Detected"}</StatusPill>
                      {t.wsl ? <span className="text-[12px] text-sec">WSL2 requires manual setup.</span>
                        : !t.wired && <button type="button" className="cloak-btn-secondary text-[11.5px]" disabled={op.isBusy(`wire:${t.id}`)} onClick={() => void op.run(`wire:${t.id}`, async () => { setWireMessage(null); const out = await cloakIpc.wireCodingTool(t.id); setWireMessage(out.summary); onAnnounce(`Connected ${t.name} through Cloak`); scanTools(); })}>{op.isBusy(`wire:${t.id}`) ? "Connecting…" : "Connect"}</button>}
                    </div>
                  </li>
                ))}</ul>
              )}
              {wireMessage && <p role="status" className="text-[12px] text-ok">{wireMessage}</p>}{op.error && <p role="alert" className="text-[12px] text-err">{op.error}</p>}
            </SubtlePanel>
            <SnippetBlock title="Claude Code (Anthropic Messages API)" code={claudeSnippet} buttonLabel="Copy Env Snippet" announceMsg="Copied Claude Code env snippet" onAnnounce={onAnnounce} />
            <SnippetBlock title="OpenAI-Compatible CLIs (ChatGPT, Antigravity, OpenCode, Goose, Grok)" code={openAiSnippet} buttonLabel="Copy Env Snippet" announceMsg="Copied OpenAI env snippet" onAnnounce={onAnnounce} />
          </div>
        )}

        {step === "verifySecret" && (
          <div className="space-y-3.5">
            <StepHeader n={2} title="Verify Secret Interception" desc="Run Cloak's local firewall check with sample Stripe and AWS keys, then optionally test your localhost gateway." />
            <SubtlePanel className="rounded-[10px] p-3.5 space-y-2.5">
              <div className="flex items-center justify-between gap-2">
                <div className="flex min-w-0 flex-wrap items-center gap-2"><FlaskConical aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-info" /><span className="text-[12.5px] font-semibold">In-App Secret Check · Zero Network</span>{demoReport ? <StatusPill tone={demoReport.secretBlocked && demoReport.bytesSent === 0 ? "green" : "red"}>{demoReport.secretBlocked && demoReport.bytesSent === 0 ? "Blocked · 0 bytes sent" : "Check failed"}</StatusPill> : <StatusPill tone="neutral">{op.isBusy("demo") ? "Running…" : "Ready"}</StatusPill>}</div>
                <button type="button" className="cloak-btn-secondary shrink-0 text-[11.5px]" disabled={op.isBusy("demo")} onClick={runDemo}>{op.isBusy("demo") ? "Running…" : demoReport ? "Run Again" : "Run Check"}</button>
              </div>
              {demoReport && <div role="status" className="rounded-[8px] bg-card border border-hairline p-3 space-y-2 text-[12px]"><div className="flex flex-wrap items-center gap-1.5"><span className="font-semibold text-sec">Detected:</span>{demoReport.detectedSecretKinds.map((k) => <StatusPill key={k} tone="red">{k}</StatusPill>)}<code className="font-mono-cloak text-[11px] ml-auto text-muted">secret_blocked</code></div><p className="text-[12px] text-sec">{demoReport.summary}</p></div>}
              {op.error && <p role="alert" className="text-[12px] text-err">{op.error}</p>}
            </SubtlePanel>
            <SnippetBlock title="Try Local Interception (Test Keys Only)" code={secretSnippet} buttonLabel={shell === "powershell" ? "Copy PowerShell Check" : "Copy curl Command"} announceMsg="Copied secret interception check" caption={`Sends sample Stripe and AWS keys in a simulated tool_result to 127.0.0.1:${doorPort}/v1/messages. Cloak refuses locally (secret_blocked, nothing sent upstream).`} onAnnounce={onAnnounce} />
          </div>
        )}

        {step === "inspectOutbound" && (
          <div className="space-y-3.5">
            <StepHeader n={3} title="Inspect What Was Sent Onward" desc={`Sensitive emails, local paths, private IPs, and private terms are replaced with reversible aliases before leaving this ${device}.`} />
            {demoReport ? (
              <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
                {([
                  ["Masked Outbound", `${demoReport.shieldedEntityCount} masked`, demoReport.maskedPiiOutput, true, "Raw contact, path, and private project terms never appear on the wire."],
                  ["Restored Locally", demoReport.piiRoundtripExact ? "Exact restore" : "Restored", demoReport.restoredPiiOutput, false, `Restored only in human-facing replies on this ${device}; tool-call arguments stay masked.`],
                ] as const).map(([h, b, body, mono, note]) => (
                  <SubtlePanel key={h} className="rounded-[10px] space-y-2">
                    <div className="flex items-center justify-between gap-2"><span className="text-[12px] font-semibold">{h}</span><StatusPill tone="green">{b}</StatusPill></div>
                    <p className={`rounded-[8px] bg-card border border-hairline p-2.5 leading-relaxed break-words ${mono ? "font-mono-cloak text-[11.5px] text-sec" : "text-[12px] text-ink"}`}>{body}</p>
                    <p className="text-[11px] text-muted">{note}</p>
                  </SubtlePanel>
                ))}
              </div>
            ) : <p className="flex items-center gap-2 text-[12px] text-sec"><LoaderCircle aria-hidden="true" className="h-3.5 w-3.5 animate-spin" />Running Privacy Shield verification…</p>}
            <SubtlePanel className="rounded-[10px] p-3.5 space-y-2.5">
              <div className="flex items-center gap-1.5 text-[12px] font-semibold"><List aria-hidden="true" className="h-3.5 w-3.5 text-sec" />Inspect Activity &amp; Receipts</div>
              <p className="text-[12px] text-sec">Open Activity to see blocked secrets, masked entity counts, and &ldquo;What Cloak sent&rdquo; receipts for connected agents.</p>
              <div className="flex flex-wrap gap-2"><button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5 text-[12px]" onClick={() => { onClose(); onOpenLiveTraffic(); }}><List aria-hidden="true" className="h-3.5 w-3.5" />Open Activity</button><button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5 text-[12px]" onClick={() => { onClose(); onOpenConnectedApps(); }}><Shield aria-hidden="true" className="h-3.5 w-3.5" />Connected Apps</button></div>
            </SubtlePanel>
          </div>
        )}

        <div className="flex items-center justify-between gap-2 pt-3 border-t border-hairline">
          <button type="button" className="cloak-btn-secondary" onClick={prevStep ? () => setStep(prevStep.id) : onClose}>{prevStep ? "Back" : "Not Now"}</button>
          {nextStep ? (
            <button type="button" data-autofocus="" className="cloak-btn-primary" onClick={() => setStep(nextStep.id)}>Next</button>
          ) : (
            <button type="button" data-autofocus="" className="cloak-btn-primary inline-flex items-center gap-1.5" disabled={op.isBusy("complete")}
              onClick={() => state.completedCodingAgentQuickstart ? onClose() : void op.run("complete", async () => { onStateUpdated(await cloakIpc.updateSettings({ completedCodingAgentQuickstart: true })); onAnnounce("Coding-Agent Protection Quickstart completed"); onClose(); })}>
              <CheckCircle2 aria-hidden="true" className="h-3.5 w-3.5" />
              {state.completedCodingAgentQuickstart ? "Done" : op.isBusy("complete") ? "Saving…" : "Mark Complete"}
            </button>
          )}
        </div>
      </div>
    </Modal>
  );
}
