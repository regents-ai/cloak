import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Activity,
  ArrowUpRight,
  Check,
  CheckCircle2,
  Copy,
  FlaskConical,
  LoaderCircle,
  Shield,
  ShieldCheck,
  Terminal,
} from "lucide-react";
import type {
  AppStateSnapshot,
  DetectedCodingTool,
  SecretFirewallDemoResult,
} from "../types/cloak";
import { cloakIpc } from "../lib/ipc";
import { parityIpc } from "../lib/parityIpc";
import { deviceNoun } from "../lib/platform";
import {
  QUICKSTART_STEPS,
  claudeCodeEnvSnippet,
  defaultQuickstartShell,
  getQuickstartBadgeState,
  openAICompatibleEnvSnippet,
  selectFeaturedCodingTools,
  syntheticSecretCheckSnippet,
  type QuickstartShell,
  type QuickstartStepId,
} from "../lib/codingAgentQuickstart";
import { Modal, StatusPill } from "./Controls";

function usePrefersReducedMotion(): boolean {
  const [reduced, setReduced] = useState(() =>
    typeof window !== "undefined" && typeof window.matchMedia === "function"
      ? window.matchMedia("(prefers-reduced-motion: reduce)").matches
      : false
  );

  useEffect(() => {
    if (typeof window === "undefined" || typeof window.matchMedia !== "function") return;
    const mq = window.matchMedia("(prefers-reduced-motion: reduce)");
    const update = () => setReduced(mq.matches);
    update();
    mq.addEventListener?.("change", update);
    return () => mq.removeEventListener?.("change", update);
  }, []);

  return reduced;
}

/**
 * Subtle, non-blocking Chat-bar shield icon inviting the user to run the
 * 3-step Coding-Agent Protection Quickstart when they choose.
 *
 * - Incomplete + motion allowed: ambient blue halo + gentle periodic sheen sweep.
 * - Incomplete + reduced motion: static ambient halo with zero animation.
 * - Completed: shimmer completely off; settles into a quiet ShieldCheck icon.
 */
export function CodingAgentQuickstartButton({
  completed,
  onClick,
}: {
  completed: boolean;
  onClick: () => void;
}) {
  const reduceMotion = usePrefersReducedMotion();
  const badge = useMemo(
    () => getQuickstartBadgeState(completed, reduceMotion),
    [completed, reduceMotion]
  );

  return (
    <button
      type="button"
      onClick={onClick}
      title={badge.tooltip}
      aria-label={`Coding-Agent Protection Quickstart (${badge.accessibilityValue})`}
      data-testid="coding-agent-quickstart-button"
      data-active={badge.showsAccentHalo ? "true" : "false"}
      data-shimmer={badge.animatesShimmer ? "true" : "false"}
      className="cloak-quickstart-btn inline-flex h-[30px] items-center gap-1.5 px-2.5 text-[12px] font-medium cursor-pointer shrink-0"
    >
      {completed ? (
        <ShieldCheck
          aria-hidden="true"
          className="h-3.5 w-3.5 shrink-0"
          style={{ color: "var(--status-green)" }}
        />
      ) : (
        <Shield aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />
      )}
      <span className="hidden @[640px]:inline whitespace-nowrap">
        {completed ? "Agents protected" : "Protect agents"}
      </span>
    </button>
  );
}

interface CodingAgentQuickstartModalProps {
  open: boolean;
  state: AppStateSnapshot;
  onStateUpdated: (next: AppStateSnapshot) => void;
  onOpenConnectedApps: () => void;
  onOpenLiveTraffic: () => void;
  onAnnounce: (msg: string) => void;
  onClose: () => void;
}

/**
 * Compact 3-step Coding-Agent Protection Quickstart modal opened on demand
 * from the Chat toolbar (never forced on first launch).
 */
export function CodingAgentQuickstartModal({
  open,
  state,
  onStateUpdated,
  onOpenConnectedApps,
  onOpenLiveTraffic,
  onAnnounce,
  onClose,
}: CodingAgentQuickstartModalProps) {
  const [step, setStep] = useState<QuickstartStepId>("connect");
  const [shell, setShell] = useState<QuickstartShell>(() =>
    defaultQuickstartShell(state.platform)
  );
  const [scanningTools, setScanningTools] = useState(false);
  const [featuredTools, setFeaturedTools] = useState<DetectedCodingTool[]>([]);
  const [wiringToolId, setWiringToolId] = useState<string | null>(null);
  const [wireMessage, setWireMessage] = useState<string | null>(null);
  const [wireError, setWireError] = useState<string | null>(null);

  const [runningDemo, setRunningDemo] = useState(false);
  const [demoReport, setDemoReport] = useState<SecretFirewallDemoResult | null>(null);
  const [demoError, setDemoError] = useState<string | null>(null);

  const [copiedId, setCopiedId] = useState<string | null>(null);
  const [completing, setCompleting] = useState(false);
  const copyTimerRef = useRef<number | null>(null);
  const contentRef = useRef<HTMLDivElement | null>(null);

  const doorPort = state.doorPort || 8742;
  const device = deviceNoun(state.platform);

  const scanTools = useCallback(async () => {
    setScanningTools(true);
    try {
      const detected = await cloakIpc.detectCodingTools();
      setFeaturedTools(selectFeaturedCodingTools(detected));
    } catch {
      setFeaturedTools([]);
    } finally {
      setScanningTools(false);
    }
  }, []);

  const runDemo = useCallback(async () => {
    setRunningDemo(true);
    setDemoError(null);
    try {
      const res = await parityIpc.runSecretFirewallDemo();
      setDemoReport(res);
    } catch (err) {
      setDemoError(err instanceof Error ? err.message : String(err));
    } finally {
      setRunningDemo(false);
    }
  }, []);

  useEffect(() => {
    if (!open) return;
    setStep("connect");
    setShell(defaultQuickstartShell(state.platform));
    setWireMessage(null);
    setWireError(null);
    void scanTools();
  }, [open, state.platform, scanTools]);

  useEffect(() => {
    if (!open) return;
    contentRef.current?.closest("dialog")?.scrollTo({ top: 0 });
    if ((step === "verifySecret" || step === "inspectOutbound") && !demoReport && !runningDemo) {
      void runDemo();
    }
  }, [open, step, demoReport, runningDemo, runDemo]);

  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current);
    };
  }, []);

  const copySnippet = useCallback(
    async (text: string, id: string, label: string) => {
      try {
        await navigator.clipboard.writeText(text);
        setCopiedId(id);
        onAnnounce(`Copied ${label}`);
        if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current);
        copyTimerRef.current = window.setTimeout(() => {
          setCopiedId((cur) => (cur === id ? null : cur));
        }, 1800);
      } catch {
        onAnnounce("Could not copy to clipboard");
      }
    },
    [onAnnounce]
  );

  const handleWireTool = useCallback(
    async (tool: DetectedCodingTool) => {
      setWiringToolId(tool.id);
      setWireError(null);
      setWireMessage(null);
      try {
        const outcome = await cloakIpc.wireCodingTool(tool.id);
        setWireMessage(outcome.summary);
        onAnnounce(`Connected ${tool.name} through Cloak`);
        await scanTools();
      } catch (err) {
        setWireError(err instanceof Error ? err.message : String(err));
      } finally {
        setWiringToolId(null);
      }
    },
    [onAnnounce, scanTools]
  );

  const handleComplete = useCallback(async () => {
    if (state.completedCodingAgentQuickstart) {
      onClose();
      return;
    }
    setCompleting(true);
    try {
      const updated = await cloakIpc.markCodingAgentQuickstartCompleted();
      onStateUpdated(updated);
      onAnnounce("Coding-Agent Protection Quickstart completed");
      onClose();
    } catch (err) {
      onAnnounce(err instanceof Error ? err.message : String(err));
    } finally {
      setCompleting(false);
    }
  }, [state.completedCodingAgentQuickstart, onStateUpdated, onAnnounce, onClose]);

  const stepIndex = QUICKSTART_STEPS.findIndex((s) => s.id === step);
  const currentStep = QUICKSTART_STEPS[stepIndex] ?? QUICKSTART_STEPS[0];
  const prevStep = stepIndex > 0 ? QUICKSTART_STEPS[stepIndex - 1] : null;
  const nextStep = stepIndex < QUICKSTART_STEPS.length - 1 ? QUICKSTART_STEPS[stepIndex + 1] : null;

  const claudeSnippet = useMemo(
    () => claudeCodeEnvSnippet(doorPort, shell),
    [doorPort, shell]
  );
  const openAiSnippet = useMemo(
    () => openAICompatibleEnvSnippet(doorPort, shell),
    [doorPort, shell]
  );
  const secretCheckSnippet = useMemo(
    () => syntheticSecretCheckSnippet(doorPort, shell),
    [doorPort, shell]
  );

  return (
    <Modal
      open={open}
      onClose={onClose}
      maxWidth="max-w-2xl"
      title="Coding-Agent Protection Quickstart"
      subtitle={`Route Claude Code, Codex, OpenCode, Goose, or Grok through CloakDoor (127.0.0.1:${doorPort}) — no cloud account or VM required.`}
    >
      <div ref={contentRef} className="space-y-4">
        {/* Status + 3-Step Bar */}
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2">
            {state.completedCodingAgentQuickstart ? (
              <StatusPill tone="green">Completed</StatusPill>
            ) : (
              <StatusPill tone="blue">Step {currentStep.stepNumber} of 3</StatusPill>
            )}
            <StatusPill tone="neutral">127.0.0.1:{doorPort}</StatusPill>
          </div>

          <div
            className="inline-flex rounded-[7px] p-0.5 text-[11px]"
            style={{
              background: "var(--bg-card-subtle)",
              border: "1px solid var(--border-hairline)",
            }}
            role="group"
            aria-label="Snippet shell format"
          >
            {(["powershell", "bash"] as const).map((flavor) => {
              const active = shell === flavor;
              return (
                <button
                  key={flavor}
                  type="button"
                  aria-pressed={active}
                  onClick={() => setShell(flavor)}
                  className="rounded-[5px] px-2 py-0.5 font-medium cursor-pointer transition-colors"
                  style={
                    active
                      ? { background: "var(--cta-bg)", color: "var(--cta-text)" }
                      : { color: "var(--text-secondary)" }
                  }
                >
                  {flavor === "powershell" ? "PowerShell" : "Bash / WSL"}
                </button>
              );
            })}
          </div>
        </div>

        <nav aria-label="Quickstart steps" className="grid grid-cols-3 gap-2">
          {QUICKSTART_STEPS.map((item, idx) => {
            const active = item.id === step;
            const prior = idx < stepIndex;
            return (
              <button
                key={item.id}
                type="button"
                aria-current={active ? "step" : undefined}
                onClick={() => setStep(item.id)}
                className="flex items-center justify-center gap-2 rounded-[8px] px-2.5 py-2 text-[12px] cursor-pointer transition-colors"
                style={{
                  background: active
                    ? "color-mix(in srgb, var(--status-blue) 12%, var(--bg-card))"
                    : "var(--bg-card-subtle)",
                  border: `1px solid ${
                    active
                      ? "color-mix(in srgb, var(--status-blue) 38%, transparent)"
                      : "var(--border-hairline)"
                  }`,
                  color: active ? "var(--text-primary)" : "var(--text-secondary)",
                }}
              >
                <span
                  className="inline-flex h-5 w-5 shrink-0 items-center justify-center rounded-full text-[11px] font-bold tabular-nums"
                  style={
                    active
                      ? { background: "var(--status-blue)", color: "#fff" }
                      : prior
                        ? { background: "var(--status-green-bg)", color: "var(--status-green)" }
                        : { background: "var(--bg-hover)", color: "var(--text-muted)" }
                  }
                >
                  {item.stepNumber}
                </span>
                <span className={active ? "font-semibold" : "font-medium"}>{item.shortTitle}</span>
              </button>
            );
          })}
        </nav>

        {/* STEP 1 — CONNECT */}
        {step === "connect" && (
          <div className="space-y-3.5">
            <div>
              <p
                className="text-[10.5px] font-semibold uppercase tracking-wider"
                style={{ color: "var(--status-blue)" }}
              >
                Step 1
              </p>
              <h3 className="text-[15px] font-semibold">
                Connect Your Coding Agent (127.0.0.1:{doorPort})
              </h3>
              <p className="mt-0.5 text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
                Point your coding CLI at CloakDoor&apos;s localhost gateway so every outbound
                request goes through secret blocking and PII masking.
              </p>
            </div>

            <section
              className="rounded-[10px] p-3.5 space-y-2.5"
              style={{
                background: "var(--bg-card-subtle)",
                border: "1px solid var(--border-hairline)",
              }}
            >
              <div className="flex items-center justify-between gap-2">
                <span
                  className="inline-flex items-center gap-1.5 text-[12px] font-semibold"
                  style={{ color: "var(--text-secondary)" }}
                >
                  <Terminal aria-hidden="true" className="h-3.5 w-3.5" />
                  Detected Coding CLIs on PATH
                </span>
                <button
                  type="button"
                  className="cloak-btn-secondary inline-flex items-center gap-1 text-[11.5px]"
                  onClick={() => {
                    onClose();
                    onOpenConnectedApps();
                  }}
                >
                  Open Connected Apps
                  <ArrowUpRight aria-hidden="true" className="h-3.5 w-3.5" />
                </button>
              </div>

              {scanningTools ? (
                <p
                  className="flex items-center gap-2 text-[12px]"
                  style={{ color: "var(--text-secondary)" }}
                >
                  <LoaderCircle aria-hidden="true" className="h-3.5 w-3.5 animate-spin" />
                  Scanning PATH for claude, codex, opencode, goose, and grok…
                </p>
              ) : featuredTools.length === 0 ? (
                <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                  No featured coding CLIs found on PATH yet (checked claude, codex, opencode,
                  goose, grok). You can still copy an env snippet below or connect any app in
                  Connected Apps.
                </p>
              ) : (
                <ul className="space-y-2">
                  {featuredTools.map((tool) => (
                    <li
                      key={tool.id}
                      className="flex items-center justify-between gap-3 rounded-[8px] px-3 py-2"
                      style={{
                        background: "var(--bg-card)",
                        border: "1px solid var(--border-hairline)",
                      }}
                    >
                      <div className="min-w-0">
                        <p className="text-[12.5px] font-medium truncate">
                          {tool.name}
                          {tool.wsl ? " (WSL)" : ""}
                        </p>
                        <p
                          className="font-mono-cloak text-[11px] truncate"
                          style={{ color: "var(--text-muted)" }}
                          title={tool.path}
                        >
                          {tool.path}
                        </p>
                      </div>
                      <div className="flex shrink-0 items-center gap-2">
                        <StatusPill tone={tool.wired ? "green" : "neutral"}>
                          {tool.wired ? "Connected" : "Detected"}
                        </StatusPill>
                        {!tool.wired && (
                          <button
                            type="button"
                            className="cloak-btn-secondary text-[11.5px]"
                            disabled={wiringToolId === tool.id}
                            onClick={() => void handleWireTool(tool)}
                          >
                            {wiringToolId === tool.id ? "Connecting…" : "Connect"}
                          </button>
                        )}
                      </div>
                    </li>
                  ))}
                </ul>
              )}

              {wireMessage && (
                <p role="status" className="text-[12px]" style={{ color: "var(--status-green)" }}>
                  {wireMessage}
                </p>
              )}
              {wireError && (
                <p role="alert" className="text-[12px]" style={{ color: "var(--status-red)" }}>
                  {wireError}
                </p>
              )}
            </section>

            <SnippetBlock
              title="Claude Code (Anthropic Messages API)"
              code={claudeSnippet}
              copied={copiedId === "claude-env"}
              buttonLabel="Copy Env Snippet"
              onCopy={() => void copySnippet(claudeSnippet, "claude-env", "Claude Code env snippet")}
            />

            <SnippetBlock
              title="OpenAI-Compatible CLIs (Codex, OpenCode, Goose, Grok)"
              code={openAiSnippet}
              copied={copiedId === "openai-env"}
              buttonLabel="Copy Env Snippet"
              onCopy={() => void copySnippet(openAiSnippet, "openai-env", "OpenAI env snippet")}
            />
          </div>
        )}

        {/* STEP 2 — INTERCEPT */}
        {step === "verifySecret" && (
          <div className="space-y-3.5">
            <div>
              <p
                className="text-[10.5px] font-semibold uppercase tracking-wider"
                style={{ color: "var(--status-blue)" }}
              >
                Step 2
              </p>
              <h3 className="text-[15px] font-semibold">Verify Secret Interception</h3>
              <p className="mt-0.5 text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
                Run Cloak&apos;s real in-memory Firewall check with synthetic Stripe and AWS keys,
                then optionally test your live localhost gateway.
              </p>
            </div>

            <section
              className="rounded-[10px] p-3.5 space-y-2.5"
              style={{
                background: "var(--bg-card-subtle)",
                border: "1px solid var(--border-hairline)",
              }}
            >
              <div className="flex items-center justify-between gap-2">
                <div className="flex min-w-0 flex-wrap items-center gap-2">
                  <FlaskConical
                    aria-hidden="true"
                    className="h-3.5 w-3.5 shrink-0"
                    style={{ color: "var(--status-blue)" }}
                  />
                  <span className="text-[12.5px] font-semibold">
                    In-App Secret Check · Zero Network
                  </span>
                  {demoReport ? (
                    <StatusPill
                      tone={
                        demoReport.secretBlocked && demoReport.bytesSent === 0 ? "green" : "red"
                      }
                    >
                      {demoReport.secretBlocked && demoReport.bytesSent === 0
                        ? "Blocked · 0 bytes sent"
                        : "Check failed"}
                    </StatusPill>
                  ) : (
                    <StatusPill tone="neutral">{runningDemo ? "Running…" : "Ready"}</StatusPill>
                  )}
                </div>

                <button
                  type="button"
                  className="cloak-btn-secondary shrink-0 text-[11.5px]"
                  disabled={runningDemo}
                  onClick={() => void runDemo()}
                >
                  {runningDemo ? "Running…" : demoReport ? "Run Again" : "Run Check"}
                </button>
              </div>

              {demoReport && (
                <div
                  role="status"
                  className="rounded-[8px] p-3 space-y-2 text-[12px]"
                  style={{
                    background: "var(--bg-card)",
                    border: "1px solid var(--border-hairline)",
                  }}
                >
                  <div className="flex flex-wrap items-center gap-1.5">
                    <span className="font-semibold" style={{ color: "var(--text-secondary)" }}>
                      Detected:
                    </span>
                    {demoReport.detectedSecretKinds.map((kind) => (
                      <StatusPill key={kind} tone="red">
                        {kind}
                      </StatusPill>
                    ))}
                    <code
                      className="font-mono-cloak text-[11px] ml-auto"
                      style={{ color: "var(--text-muted)" }}
                    >
                      secret_blocked
                    </code>
                  </div>
                  <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                    {demoReport.summary}
                  </p>
                </div>
              )}

              {demoError && (
                <p role="alert" className="text-[12px]" style={{ color: "var(--status-red)" }}>
                  {demoError}
                </p>
              )}
            </section>

            <SnippetBlock
              title="Try Live Local Interception (Synthetic Canaries Only)"
              code={secretCheckSnippet}
              copied={copiedId === "secret-check"}
              buttonLabel={shell === "powershell" ? "Copy PowerShell Check" : "Copy curl Command"}
              caption={`Sends synthetic Stripe and AWS keys in a simulated tool_result to 127.0.0.1:${doorPort}/v1/messages. CloakDoor refuses locally (secret_blocked, 0 bytes sent upstream).`}
              onCopy={() =>
                void copySnippet(secretCheckSnippet, "secret-check", "synthetic secret check")
              }
            />
          </div>
        )}

        {/* STEP 3 — INSPECT */}
        {step === "inspectOutbound" && (
          <div className="space-y-3.5">
            <div>
              <p
                className="text-[10.5px] font-semibold uppercase tracking-wider"
                style={{ color: "var(--status-blue)" }}
              >
                Step 3
              </p>
              <h3 className="text-[15px] font-semibold">Inspect What Was Sent Onward</h3>
              <p className="mt-0.5 text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
                Sensitive emails, local paths, private IPs, and private terms are replaced with
                reversible aliases before leaving this {device}.
              </p>
            </div>

            {demoReport ? (
              <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
                <section
                  className="rounded-[10px] p-3 space-y-2"
                  style={{
                    background: "var(--bg-card-subtle)",
                    border: "1px solid var(--border-hairline)",
                  }}
                >
                  <div className="flex items-center justify-between gap-2">
                    <span className="text-[12px] font-semibold">Masked Outbound</span>
                    <StatusPill tone="green">{demoReport.shieldedEntityCount} masked</StatusPill>
                  </div>
                  <p
                    className="rounded-[8px] p-2.5 font-mono-cloak text-[11.5px] leading-relaxed break-words"
                    style={{
                      background: "var(--bg-card)",
                      border: "1px solid var(--border-hairline)",
                      color: "var(--text-secondary)",
                    }}
                  >
                    {demoReport.maskedPiiOutput}
                  </p>
                  <p className="text-[11px]" style={{ color: "var(--text-muted)" }}>
                    Raw contact, path, and private project terms never appear on the wire.
                  </p>
                </section>

                <section
                  className="rounded-[10px] p-3 space-y-2"
                  style={{
                    background: "var(--bg-card-subtle)",
                    border: "1px solid var(--border-hairline)",
                  }}
                >
                  <div className="flex items-center justify-between gap-2">
                    <span className="text-[12px] font-semibold">Restored Locally</span>
                    <StatusPill tone="green">
                      {demoReport.piiRoundtripExact ? "Exact restore" : "Restored"}
                    </StatusPill>
                  </div>
                  <p
                    className="rounded-[8px] p-2.5 text-[12px] leading-relaxed break-words"
                    style={{
                      background: "var(--bg-card)",
                      border: "1px solid var(--border-hairline)",
                      color: "var(--text-primary)",
                    }}
                  >
                    {demoReport.restoredPiiOutput}
                  </p>
                  <p className="text-[11px]" style={{ color: "var(--text-muted)" }}>
                    Restored only in human-facing replies on this {device}; tool-call arguments stay
                    masked.
                  </p>
                </section>
              </div>
            ) : (
              <p
                className="flex items-center gap-2 text-[12px]"
                style={{ color: "var(--text-secondary)" }}
              >
                <LoaderCircle aria-hidden="true" className="h-3.5 w-3.5 animate-spin" />
                Running Privacy Shield verification…
              </p>
            )}

            <section
              className="rounded-[10px] p-3.5 space-y-2.5"
              style={{
                background: "var(--bg-card-subtle)",
                border: "1px solid var(--border-hairline)",
              }}
            >
              <div className="flex items-center gap-1.5 text-[12px] font-semibold">
                <Activity
                  aria-hidden="true"
                  className="h-3.5 w-3.5"
                  style={{ color: "var(--status-blue)" }}
                />
                Inspect Live Traffic &amp; Receipts
              </div>
              <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                Open Live Traffic to see blocked secrets, masked entity counts, and immutable
                &ldquo;What Cloak sent&rdquo; receipts for every connected agent.
              </p>
              <div className="flex flex-wrap gap-2">
                <button
                  type="button"
                  className="cloak-btn-secondary inline-flex items-center gap-1.5 text-[12px]"
                  onClick={() => {
                    onClose();
                    onOpenLiveTraffic();
                  }}
                >
                  <Activity aria-hidden="true" className="h-3.5 w-3.5" />
                  Open Live Traffic
                </button>
                <button
                  type="button"
                  className="cloak-btn-secondary inline-flex items-center gap-1.5 text-[12px]"
                  onClick={() => {
                    onClose();
                    onOpenConnectedApps();
                  }}
                >
                  <Shield aria-hidden="true" className="h-3.5 w-3.5" />
                  Connected Apps
                </button>
              </div>
            </section>
          </div>
        )}

        {/* Footer */}
        <div
          className="flex items-center justify-between gap-2 pt-3"
          style={{ borderTop: "1px solid var(--border-hairline)" }}
        >
          {prevStep ? (
            <button
              type="button"
              className="cloak-btn-secondary"
              onClick={() => setStep(prevStep.id)}
            >
              Back
            </button>
          ) : (
            <button type="button" className="cloak-btn-secondary" onClick={onClose}>
              Not Now
            </button>
          )}

          {nextStep ? (
            <button
              type="button"
              data-autofocus=""
              className="cloak-btn-primary"
              onClick={() => setStep(nextStep.id)}
            >
              Next
            </button>
          ) : (
            <button
              type="button"
              data-autofocus=""
              className="cloak-btn-primary inline-flex items-center gap-1.5"
              disabled={completing}
              onClick={() => void handleComplete()}
            >
              <CheckCircle2 aria-hidden="true" className="h-3.5 w-3.5" />
              {state.completedCodingAgentQuickstart
                ? "Done"
                : completing
                  ? "Saving…"
                  : "Mark Complete"}
            </button>
          )}
        </div>
      </div>
    </Modal>
  );
}

function SnippetBlock({
  title,
  code,
  copied,
  buttonLabel,
  caption,
  onCopy,
}: {
  title: string;
  code: string;
  copied: boolean;
  buttonLabel: string;
  caption?: string;
  onCopy: () => void;
}) {
  return (
    <section
      className="rounded-[10px] p-3 space-y-2"
      style={{
        background: "var(--bg-card-subtle)",
        border: "1px solid var(--border-hairline)",
      }}
    >
      <div className="flex items-center justify-between gap-2">
        <span className="text-[12px] font-semibold" style={{ color: "var(--text-secondary)" }}>
          {title}
        </span>
        <button
          type="button"
          className="cloak-btn-secondary inline-flex items-center gap-1 text-[11.5px]"
          onClick={onCopy}
        >
          {copied ? (
            <Check aria-hidden="true" className="h-3 w-3" style={{ color: "var(--status-green)" }} />
          ) : (
            <Copy aria-hidden="true" className="h-3 w-3" />
          )}
          {copied ? "Copied" : buttonLabel}
        </button>
      </div>
      <pre
        className="overflow-x-auto rounded-[8px] p-2.5 font-mono-cloak text-[11.5px] leading-relaxed select-all"
        style={{
          background: "var(--bg-card)",
          border: "1px solid var(--border-hairline)",
          color: "var(--text-primary)",
        }}
      >
        {code}
      </pre>
      {caption && (
        <p className="text-[11px]" style={{ color: "var(--text-muted)" }}>
          {caption}
        </p>
      )}
    </section>
  );
}
