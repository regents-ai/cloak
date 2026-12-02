import { useEffect, useMemo, useRef, useState } from "react";
import {
  CheckCircle2,
  Cpu,
  Eraser,
  Lock,
  Send,
  ShieldAlert,
  ShieldCheck,
  Sparkles,
} from "lucide-react";
import {
  DOOR_ROUTE_META,
  formatMicroUsd,
  routeAllowedInProfile,
  type AppStateSnapshot,
  type ChatTurnResponse,
  type DoorRoute,
  type ScrubPreviewResult,
} from "../types/cloak";
import { cloakIpc } from "../lib/ipc";
import { CloakTileLogo } from "../components/BrandMark";
import { StatusPill } from "../components/Controls";

interface ChatMessage {
  id: string;
  role: "user" | "assistant";
  text: string;
  route: DoorRoute;
  model: string;
  blocked?: boolean;
  secretKinds?: string[];
  entitiesMasked?: number;
  costMicroUsd?: number;
  signatureStatus?: string | null;
  guarantees?: string[];
}

interface ChatViewProps {
  state: AppStateSnapshot;
  onRefreshState: () => Promise<void>;
  onOpenGeneral: () => void;
  onAnnounce: (msg: string) => void;
}

const CHAT_MODES: Array<{
  route: DoorRoute;
  label: string;
  model: string;
  phase3?: boolean;
}> = [
  { route: "local", label: "Local AI", model: "Inkling 2 Mini (2.6 bpw GGUF)" },
  { route: "near", label: "NEAR TEE", model: "Qwen/Qwen3.8-27B" },
  { route: "venice", label: "Direct Venice", model: "qwen3-235b-a22b" },
  { route: "zkapi", label: "zkAPI", model: "Hyper-V Phase 3", phase3: true },
];

const STARTER_PROMPTS = [
  {
    label: "Summarize locally",
    prompt: "Summarize the key differences between CUDA and Vulkan backends in llama.cpp on Windows 11.",
  },
  {
    label: "Test Privacy Shield secret block",
    prompt: "Check why this deploy failed with key sk-proj-test99887766554433221100 and email dev@acme-labs.example",
  },
  {
    label: "Test path & wallet masking",
    prompt: "Review C:\\Users\\dev\\repos\\vault\\config.ts for 0x71C7656EC7ab88b098defB751B7401B5f6d8976F before shipping.",
  },
];

export function ChatView({
  state,
  onRefreshState,
  onOpenGeneral,
  onAnnounce,
}: ChatViewProps) {
  const [route, setRoute] = useState<DoorRoute>(() =>
    routeAllowedInProfile(state.defaultRoute, state.securityProfile) &&
    state.defaultRoute !== "zkapi" &&
    state.defaultRoute !== "tempo"
      ? state.defaultRoute
      : "local"
  );
  const [prompt, setPrompt] = useState("");
  const [messages, setMessages] = useState<ChatMessage[]>([]);
  const [sending, setSending] = useState(false);
  const [preview, setPreview] = useState<ScrubPreviewResult | null>(null);
  const [error, setError] = useState<string | null>(null);
  const endRef = useRef<HTMLDivElement | null>(null);

  // Enforce SecurityProfile boundary automatically if user switches to Local PC only
  useEffect(() => {
    if (!routeAllowedInProfile(route, state.securityProfile)) {
      setRoute("local");
    }
  }, [route, state.securityProfile]);

  // Debounced live pre-send secret & entity scrub preview
  useEffect(() => {
    const trimmed = prompt.trim();
    if (!trimmed) {
      setPreview(null);
      return;
    }
    const timer = window.setTimeout(() => {
      void cloakIpc
        .scrubPreview(trimmed, state.firewallSnapshot.maskEntities)
        .then(setPreview)
        .catch(() => setPreview(null));
    }, 120);
    return () => window.clearTimeout(timer);
  }, [prompt, state.firewallSnapshot.maskEntities, state.privateWords]);

  useEffect(() => {
    endRef.current?.scrollIntoView({ behavior: "smooth" });
  }, [messages.length]);

  const activeMode = CHAT_MODES.find((m) => m.route === route) ?? CHAT_MODES[0];
  const activeModel =
    route === "local" ? state.defaultModel : activeMode.model;

  const guarantees = useMemo(() => {
    const fw = state.firewallSnapshot;
    if (route === "local") {
      return [
        { label: "Network egress", value: "0 bytes leave this PC", ok: true },
        { label: "Engine", value: "llama.cpp b12858 (CUDA / Vulkan / CPU)", ok: true },
        { label: "Cost", value: "$0.00 (offline)", ok: true },
        { label: "Files & notes", value: "Stay strictly on local disk", ok: true },
      ];
    }
    if (route === "near") {
      return [
        { label: "Encryption", value: "NEAR E2EE v3 per-field AEAD", ok: true },
        {
          label: "Attestation",
          value: fw.nearRequireSignature
            ? "Intel TDX + Ed25519 signature required"
            : "Intel TDX + GPU enclave verified",
          ok: true,
        },
        {
          label: "Transport",
          value: fw.nearTor ? "Routed through Tor" : "Direct HTTPS (fast)",
          ok: true,
        },
        {
          label: "Privacy Shield",
          value: fw.blockSecrets
            ? fw.maskEntities
              ? "Blocks secrets + masks details"
              : "Blocks secrets"
            : "Secret blocking off",
          ok: fw.blockSecrets,
        },
        {
          label: "Daily spend cap",
          value: state.spendPolicy.enabled
            ? `${formatMicroUsd(state.spendSnapshot.spentTodayMicroUsd)} / ${formatMicroUsd(state.spendPolicy.dailyLimitMicroUsd)}`
            : "Spend cap off",
          ok: state.spendPolicy.enabled,
        },
      ];
    }
    return [
      { label: "Provider", value: "Venice zero-retention inference", ok: true },
      {
        label: "Transport",
        value: fw.tokenTor ? "Routed through Tor (IP hidden)" : "Direct HTTPS",
        ok: fw.tokenTor,
      },
      {
        label: "Privacy Shield",
        value: fw.blockSecrets
          ? fw.maskEntities
            ? "Blocks secrets + masks details"
            : "Blocks secrets"
          : "Secret blocking off",
        ok: fw.blockSecrets,
      },
      {
        label: "Prompt rewriting",
        value:
          fw.rewriteMode === "automatic"
            ? "Automatic on-device"
            : fw.rewriteMode === "review"
              ? "Review before send"
              : "Off",
        ok: fw.rewriteMode !== "off",
      },
      {
        label: "Daily spend cap",
        value: state.spendPolicy.enabled
          ? `${formatMicroUsd(state.spendSnapshot.spentTodayMicroUsd)} / ${formatMicroUsd(state.spendPolicy.dailyLimitMicroUsd)}`
          : "Spend cap off",
        ok: state.spendPolicy.enabled,
      },
    ];
  }, [route, state]);

  const sendTurn = async (allowScrubAndSend: boolean) => {
    const trimmed = prompt.trim();
    if (!trimmed || sending) return;
    setSending(true);
    setError(null);

    const userMsg: ChatMessage = {
      id: `user-${Date.now()}`,
      role: "user",
      text: allowScrubAndSend && preview ? preview.scrubbed : trimmed,
      route,
      model: activeModel,
    };
    setMessages((prev) => [...prev, userMsg]);
    setPrompt("");
    setPreview(null);

    try {
      const resp: ChatTurnResponse = await cloakIpc.sendChatTurn({
        route,
        model: activeModel,
        prompt: trimmed,
        allowScrubAndSend,
      });

      setMessages((prev) => [
        ...prev,
        {
          id: resp.id,
          role: "assistant",
          text: resp.reply,
          route: resp.route,
          model: resp.model,
          blocked: resp.blocked,
          secretKinds: resp.secretKinds,
          entitiesMasked: resp.entitiesMasked,
          costMicroUsd: resp.costMicroUsd,
          signatureStatus: resp.signatureStatus,
          guarantees: resp.guarantees,
        },
      ]);
      await onRefreshState();
      if (resp.blocked) {
        onAnnounce("Secret blocked before cloud dispatch");
      }
    } catch (err) {
      setError(String(err));
    } finally {
      setSending(false);
    }
  };

  const hasCloudSecrets =
    route !== "local" &&
    state.firewallSnapshot.blockSecrets &&
    (preview?.secretCount ?? 0) > 0;

  return (
    <div className="flex h-full min-h-0 flex-col gap-4">
      {/* Top Mode Selector Bar */}
      <header
        className="flex flex-wrap items-center justify-between gap-3 pb-3"
        style={{ borderBottom: "1px solid var(--border-hairline)" }}
      >
        <div className="flex flex-wrap items-center gap-1.5" role="group" aria-label="Chat execution route">
          {CHAT_MODES.map((m) => {
            const allowed = !m.phase3 && routeAllowedInProfile(m.route, state.securityProfile);
            const selected = route === m.route;
            return (
              <button
                key={m.route}
                type="button"
                disabled={!allowed}
                aria-pressed={selected}
                onClick={() => allowed && setRoute(m.route)}
                className="inline-flex items-center gap-1.5 rounded-[7px] px-3 py-1.5 text-[12.5px] font-medium cursor-pointer transition-colors duration-150 disabled:opacity-45 disabled:cursor-not-allowed"
                style={
                  selected
                    ? {
                        background: "var(--cta-bg)",
                        color: "var(--cta-text)",
                      }
                    : {
                        background: "var(--bg-card)",
                        border: "1px solid var(--border-hairline)",
                        color: "var(--text-primary)",
                      }
                }
              >
                <span>{m.label}</span>
                {m.phase3 && (
                  <span
                    className="rounded px-1.5 py-0.5 text-[10px] font-semibold"
                    style={{
                      background: "var(--bg-hover)",
                      color: "var(--text-muted)",
                    }}
                  >
                    Phase 3 · Hyper-V
                  </span>
                )}
              </button>
            );
          })}
        </div>

        <div className="flex items-center gap-2 text-[12px]" style={{ color: "var(--text-secondary)" }}>
          <Cpu aria-hidden="true" className="h-3.5 w-3.5" />
          <span className="truncate max-w-[240px]">{activeModel}</span>
        </div>
      </header>

      {/* Main Split: Transcript + Active Guarantees Rail */}
      <div className="grid min-h-0 flex-1 gap-4 lg:grid-cols-[1fr_256px]">
        {/* Left: Transcript & Composer */}
        <div className="flex min-h-0 flex-col gap-3">
          <div
            className="cloak-card flex-1 overflow-y-auto overscroll-contain p-4 space-y-3"
            aria-label="Conversation transcript"
          >
            {messages.length === 0 ? (
              <div className="flex h-full flex-col items-center justify-center py-8 text-center space-y-4">
                <CloakTileLogo size={40} />
                <div className="space-y-1 max-w-md">
                  <h1 className="text-[17px] font-semibold tracking-tight">
                    Private Chat · {DOOR_ROUTE_META[route].label}
                  </h1>
                  <p className="text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
                    {route === "local"
                      ? "Runs 100% locally on this PC. Zero bytes leave your machine."
                      : "Cloak Privacy Shield scans every prompt locally before cloud dispatch."}
                  </p>
                </div>
                <div className="flex flex-wrap justify-center gap-2 max-w-lg">
                  {STARTER_PROMPTS.map((item) => (
                    <button
                      key={item.label}
                      type="button"
                      onClick={() => setPrompt(item.prompt)}
                      className="cloak-btn-secondary text-[12px]"
                    >
                      {item.label}
                    </button>
                  ))}
                </div>
              </div>
            ) : (
              <>
                {messages.map((msg) => (
                  <article
                    key={msg.id}
                    className={`rounded-[9px] p-3.5 space-y-2 ${
                      msg.role === "user" ? "ml-10" : "mr-6"
                    }`}
                    style={
                      msg.blocked
                        ? {
                            background: "var(--status-red-bg)",
                            border: "1px solid var(--status-red-border)",
                          }
                        : msg.role === "user"
                          ? {
                              background: "var(--bg-card-subtle)",
                              border: "1px solid var(--border-strong)",
                            }
                          : {
                              background: "var(--bg-card)",
                              border: "1px solid var(--border-hairline)",
                            }
                    }
                  >
                    <div className="flex flex-wrap items-center justify-between gap-2 text-[11.5px]">
                      <span className="font-semibold">
                        {msg.role === "user" ? "You" : `${DOOR_ROUTE_META[msg.route].label} · ${msg.model}`}
                      </span>
                      {msg.role === "assistant" && (
                        <div className="flex flex-wrap items-center gap-1.5">
                          {msg.blocked ? (
                            <StatusPill
                              tone="red"
                              icon={<ShieldAlert aria-hidden="true" className="h-3 w-3" />}
                            >
                              Blocked before send
                            </StatusPill>
                          ) : (
                            <StatusPill
                              tone="green"
                              icon={<ShieldCheck aria-hidden="true" className="h-3 w-3" />}
                            >
                              {msg.route === "local" ? "On-device" : msg.signatureStatus ?? "Scrubbed"}
                            </StatusPill>
                          )}
                          {msg.costMicroUsd !== undefined && msg.costMicroUsd > 0 && (
                            <span
                              className="tabular-nums"
                              style={{ color: "var(--text-muted)" }}
                            >
                              {formatMicroUsd(msg.costMicroUsd)}
                            </span>
                          )}
                        </div>
                      )}
                    </div>
                    <p className="whitespace-pre-wrap text-[13px] leading-relaxed">
                      {msg.text}
                    </p>
                    {msg.guarantees && msg.guarantees.length > 0 && (
                      <div className="flex flex-wrap gap-1.5 pt-1">
                        {msg.guarantees.map((g) => (
                          <span
                            key={g}
                            className="rounded-full px-2 py-0.5 text-[11px]"
                            style={{
                              background: "var(--bg-hover)",
                              color: "var(--text-secondary)",
                            }}
                          >
                            {g}
                          </span>
                        ))}
                      </div>
                    )}
                  </article>
                ))}
                <div ref={endRef} />
              </>
            )}
          </div>

          {/* Live Pre-Send Secret Scrub Preview Banner */}
          {preview && (preview.secretCount > 0 || preview.entityCount > 0) && (
            <div
              role="status"
              className="rounded-[9px] p-3 space-y-2 text-[12px]"
              style={
                preview.secretCount > 0
                  ? {
                      background: "var(--status-red-bg)",
                      border: "1px solid var(--status-red-border)",
                    }
                  : {
                      background: "var(--status-amber-bg)",
                      border: "1px solid var(--status-amber-border)",
                    }
              }
            >
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex items-center gap-1.5 font-semibold">
                  {preview.secretCount > 0 ? (
                    <ShieldAlert
                      aria-hidden="true"
                      className="h-4 w-4 shrink-0"
                      style={{ color: "var(--status-red)" }}
                    />
                  ) : (
                    <Sparkles
                      aria-hidden="true"
                      className="h-4 w-4 shrink-0"
                      style={{ color: "var(--status-amber)" }}
                    />
                  )}
                  <span>
                    {preview.secretCount > 0
                      ? `Live Privacy Shield: ${preview.secretCount} secret(s) detected (${preview.secretKinds.join(", ")})`
                      : `Live Privacy Shield: ${preview.entityCount} personal detail(s) will be masked`}
                  </span>
                </div>
                <button
                  type="button"
                  onClick={() => {
                    setPrompt(preview.scrubbed);
                    onAnnounce("Scrubbed prompt in place");
                  }}
                  className="cloak-btn-secondary inline-flex items-center gap-1 text-[11.5px]"
                >
                  <Eraser aria-hidden="true" className="h-3 w-3" />
                  Apply scrub
                </button>
              </div>
              <p
                className="font-mono-cloak rounded-[6px] px-2.5 py-1.5 text-[11.5px] break-words"
                style={{
                  background: "var(--bg-card)",
                  border: "1px solid var(--border-hairline)",
                }}
              >
                {preview.scrubbed}
              </p>
            </div>
          )}

          {error && (
            <p role="alert" className="text-[12.5px]" style={{ color: "var(--status-red)" }}>
              {error}
            </p>
          )}

          {/* Composer */}
          <form
            onSubmit={(e) => {
              e.preventDefault();
              void sendTurn(false);
            }}
            className="cloak-card p-3 space-y-2.5"
          >
            <label htmlFor="chat-composer" className="sr-only">
              Message prompt
            </label>
            <textarea
              id="chat-composer"
              rows={3}
              value={prompt}
              onChange={(e) => setPrompt(e.target.value)}
              onKeyDown={(e) => {
                if ((e.ctrlKey || e.metaKey) && e.key === "Enter") {
                  e.preventDefault();
                  void sendTurn(false);
                }
              }}
              placeholder={
                route === "local"
                  ? "Ask anything locally on this PC… (Ctrl+Enter to send)"
                  : `Message ${DOOR_ROUTE_META[route].label} behind Cloak Privacy Shield… (Ctrl+Enter to send)`
              }
              className="cloak-input w-full resize-none"
            />
            <div className="flex flex-wrap items-center justify-between gap-2">
              <span className="text-[11.5px]" style={{ color: "var(--text-muted)" }}>
                Pre-send secret scan runs 100% locally in 0ms.
              </span>
              <div className="flex items-center gap-2">
                {hasCloudSecrets && (
                  <button
                    type="button"
                    disabled={sending}
                    onClick={() => void sendTurn(true)}
                    className="cloak-btn-secondary inline-flex items-center gap-1.5"
                  >
                    <Eraser aria-hidden="true" className="h-3.5 w-3.5" />
                    Scrub &amp; Send
                  </button>
                )}
                <button
                  type="submit"
                  disabled={sending || !prompt.trim()}
                  className="cloak-btn-primary inline-flex items-center gap-1.5"
                >
                  <Send aria-hidden="true" className="h-3.5 w-3.5" />
                  {sending ? "Sending…" : hasCloudSecrets ? "Test Block" : "Send"}
                </button>
              </div>
            </div>
          </form>
        </div>

        {/* Right: Active Guarantees Rail */}
        <aside
          aria-label="Active privacy guarantees"
          className="cloak-card flex flex-col justify-between p-4 space-y-4 self-start"
        >
          <div className="space-y-3">
            <div className="flex items-center justify-between gap-2">
              <h2 className="text-[13px] font-semibold tracking-tight">
                Active Guarantees
              </h2>
              <Lock aria-hidden="true" className="h-3.5 w-3.5" style={{ color: "var(--status-green)" }} />
            </div>

            <ul className="space-y-2.5">
              {guarantees.map((item) => (
                <li
                  key={item.label}
                  className="rounded-[7px] p-2.5 space-y-0.5"
                  style={{
                    background: "var(--bg-card-subtle)",
                    border: "1px solid var(--border-hairline)",
                  }}
                >
                  <div className="flex items-center gap-1.5 text-[11px] font-medium" style={{ color: "var(--text-muted)" }}>
                    <CheckCircle2
                      aria-hidden="true"
                      className="h-3 w-3 shrink-0"
                      style={{
                        color: item.ok ? "var(--status-green)" : "var(--status-amber)",
                      }}
                    />
                    <span>{item.label}</span>
                  </div>
                  <p className="text-[12px] font-medium pl-4.5">{item.value}</p>
                </li>
              ))}
            </ul>
          </div>

          {state.securityProfile === "localOnly" && (
            <div
              className="rounded-[7px] p-2.5 space-y-2 text-[11.5px]"
              style={{
                background: "var(--bg-card-subtle)",
                border: "1px solid var(--border-hairline)",
              }}
            >
              <p style={{ color: "var(--text-secondary)" }}>
                Cloud routes are locked off by <strong>Local PC only</strong>.
              </p>
              <button
                type="button"
                onClick={onOpenGeneral}
                className="cloak-btn-secondary w-full"
              >
                Change in General
              </button>
            </div>
          )}
        </aside>
      </div>
    </div>
  );
}
