import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import { Cable, CheckCircle2, Cloud, Command, Cpu, Laptop, ShieldCheck } from "lucide-react";
import {
  SECURITY_PROFILE_META,
  type AppStateSnapshot,
  type DetectedCodingTool,
  type DiscoveredLocalServerDto,
  type GgufCatalogSnapshotDto,
  type SecurityProfile,
} from "../types/cloak";
import { cloakIpc } from "../lib/ipc";
import { SegmentedControl, StatusPill } from "./Controls";
import { OutsideLink } from "./Feedback";

export type TourDestination = "apps" | "local" | "cloud";

interface WelcomeTourProps {
  state: AppStateSnapshot;
  tools: DetectedCodingTool[];
  localServers: DiscoveredLocalServerDto[];
  /** Boundless is offered, as in Chat's provider list. */
  boundless: boolean;
  onSelectProfile: (profile: SecurityProfile) => Promise<void>;
  onOpenLocalChat: () => void;
  onOpen: (destination: TourDestination) => void;
  onOpenQuickBar: () => void;
  onClose: () => void;
}

const WALLET_GUIDE_URL = "https://regents.sh/docs/cloak/wallets";
const STEPS = 2;

/**
 * The Mac's two-step welcome tour (`TourView.swift`). A native modal dialog keeps
 * focus inside it and leaves the screen behind it inert; Escape skips it.
 */
export function WelcomeTour({
  state,
  tools,
  localServers,
  boundless,
  onSelectProfile,
  onOpenLocalChat,
  onOpen,
  onOpenQuickBar,
  onClose,
}: WelcomeTourProps) {
  const dialogRef = useRef<HTMLDialogElement | null>(null);
  const primaryRef = useRef<HTMLButtonElement | null>(null);
  const titleId = useId();
  const [step, setStep] = useState(0);
  const [catalog, setCatalog] = useState<GgufCatalogSnapshotDto | null>(null);

  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) return;
    const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    if (!dialog.open) dialog.showModal();
    primaryRef.current?.focus();
    return () => opener?.focus();
  }, []);

  useEffect(() => {
    let mounted = true;
    void cloakIpc.listGgufCatalog().then((next) => {
      if (mounted) setCatalog(next);
    }).catch(() => {});
    return () => {
      mounted = false;
    };
  }, []);

  const profile = state.securityProfile;
  const cloudAllowed = profile !== "localOnly";
  const installed = catalog?.models.find((m) => m.installed);
  const recommended = catalog?.models.find((m) => m.recommended);
  const server = localServers.find((s) => s.models.length > 0);
  const ready = installed !== undefined || server !== undefined;
  const providers = `${boundless ? "Boundless, " : ""}NEAR AI, Venice, and zkAPI`;
  const detected = [...new Set([...tools.map((t) => t.name), ...localServers.map((s) => s.kind)])].slice(0, 5);
  const toolNames = tools.slice(0, 4).map((t) => t.name).join(", ");

  return (
    <dialog
      id="welcome-tour"
      ref={dialogRef}
      aria-labelledby={titleId}
      onCancel={(e) => {
        e.preventDefault();
        onClose();
      }}
      onClose={onClose}
      className="m-auto w-[min(640px,calc(100vw-2rem))] max-h-[90vh] overflow-hidden rounded-[12px] p-0 backdrop:bg-[rgba(10,10,10,0.45)] backdrop:backdrop-blur-[3px]"
      style={{
        background: "var(--bg-card)",
        color: "var(--text-primary)",
        border: "1px solid var(--border-strong)",
        boxShadow: "var(--shadow-float)",
      }}
    >
      <div className="flex max-h-[90vh] flex-col">
        <div className="min-h-0 flex-1 overflow-y-auto overscroll-contain p-6">
          {step === 0 ? (
            <div className="space-y-4">
              <div className="space-y-1.5">
                <h2 id={titleId} className="text-[20px] font-semibold tracking-tight">Welcome</h2>
                <p className="text-[13px]" style={{ color: "var(--text-secondary)" }}>
                  Pick how you want to start. You can switch or combine modes anytime.
                </p>
                {detected.length > 0 && (
                  <p className="flex items-center gap-1.5 text-[12px]" style={{ color: "var(--text-secondary)" }}>
                    <CheckCircle2 aria-hidden="true" className="h-3.5 w-3.5 shrink-0" style={{ color: "var(--status-green)" }} />
                    <span className="truncate">Detected on this PC: {detected.join(" · ")}</span>
                  </p>
                )}
              </div>

              <Row
                boxed
                icon={<Laptop aria-hidden="true" className="h-5 w-5" style={{ color: "var(--status-green)" }} />}
                title="Offline Chat"
                badge={<StatusPill tone="green">{ready ? "Ready · Offline" : "Free · Offline"}</StatusPill>}
                detail={
                  installed
                    ? `${installed.name} is ready for offline chat. Ollama, LM Studio and other servers on this PC work too.`
                    : server
                      ? `${server.kind} on this PC is ready for offline chat.`
                      : recommended
                      ? `Download ${recommended.name} (${recommended.downloadGb} GB) once for offline chat with no account or crypto.`
                      : "Download a model once for offline chat with no account or crypto."
                }
                action={
                  ready ? (
                    <button type="button" className="cloak-btn-primary" onClick={onOpenLocalChat}>
                      Open Local Chat
                    </button>
                  ) : (
                    <button type="button" className="cloak-btn-primary" onClick={() => onOpen("local")}>
                      Local Models…
                    </button>
                  )
                }
              />

              <Row
                boxed
                icon={<Cable aria-hidden="true" className="h-5 w-5" style={{ color: "var(--status-blue)" }} />}
                title="Coding Agents"
                badge={<StatusPill tone="neutral">127.0.0.1:{state.doorPort} · PII Redaction</StatusPill>}
                detail={
                  toolNames
                    ? `Route ${toolNames} and other tools through Cloak with pre-send secret blocking, PII redaction, and spend caps across local ($0) or cloud models.`
                    : "Route Claude Code, OpenCode, Goose, and Grok Build through Cloak with secret blocking, PII redaction, and daily spend caps."
                }
                action={
                  <button type="button" className="cloak-btn-secondary" onClick={() => onOpen("apps")}>
                    Connect Apps…
                  </button>
                }
              />

              <div
                className="space-y-3 rounded-[10px] p-3.5"
                style={{ background: "var(--bg-card-subtle)", border: "1px solid var(--border-hairline)" }}
              >
                <div className="space-y-2">
                  <p className="text-[13px] font-semibold">Allowed connections</p>
                  <SegmentedControl<SecurityProfile>
                    ariaLabel="Allowed connections"
                    value={profile}
                    onChange={(next) => void onSelectProfile(next)}
                    options={[
                      { value: "localOnly", label: "Local PC only" },
                      { value: "anonCloud", label: "zkAPI only" },
                      { value: "privateCloud", label: "Cloud allowed" },
                    ]}
                  />
                </div>
                <Row
                  icon={<Cloud aria-hidden="true" className="h-4 w-4" style={{ color: "var(--text-secondary)" }} />}
                  title="Private Cloud"
                  badge={
                    <StatusPill tone="neutral">
                      {cloudAllowed ? (profile === "anonCloud" ? "zkAPI Only" : `${boundless ? 4 : 3} Providers`) : "Cloud Disabled"}
                    </StatusPill>
                  }
                  detail={
                    cloudAllowed
                      ? `Cloud models from ${providers}.`
                      : `Turned off by ${SECURITY_PROFILE_META[profile].title}. Switch to zkAPI only or Cloud allowed.`
                  }
                  action={
                    <button type="button" className="cloak-btn-secondary" disabled={!cloudAllowed} onClick={() => onOpen("cloud")}>
                      Set Up…
                    </button>
                  }
                />
              </div>
            </div>
          ) : (
            <div className="space-y-4">
              <h2 id={titleId} className="text-[20px] font-semibold tracking-tight">Boundaries</h2>
              <div className="space-y-2.5">
                <Row
                  boxed
                  icon={<Cpu aria-hidden="true" className="h-5 w-5" style={{ color: "var(--status-green)" }} />}
                  title="This PC"
                  detail="Built-in models, Library folders and Local Voice work offline on this PC."
                  action={
                    <button type="button" className="cloak-btn-secondary" onClick={() => onOpen("local")}>
                      Local Models…
                    </button>
                  }
                />
                <Row
                  boxed
                  icon={<ShieldCheck aria-hidden="true" className="h-5 w-5" style={{ color: "var(--status-blue)" }} />}
                  title="Privacy Shield"
                  detail={`Secret Tripwire blocks leaked API keys, private words are masked, and you can review exact cloud prompts before sending to ${providers}.`}
                  action={
                    <button type="button" className="cloak-btn-secondary" disabled={!cloudAllowed} onClick={() => onOpen("cloud")}>
                      Private Cloud…
                    </button>
                  }
                />
                <Row
                  boxed
                  icon={<Command aria-hidden="true" className="h-5 w-5" style={{ color: "var(--text-secondary)" }} />}
                  title="Quick Bar"
                  detail={
                    state.quickBarShortcut
                      ? `Open Cloak over any app with ${state.quickBarShortcut}.`
                      : "Open Cloak over any app."
                  }
                  action={
                    <button type="button" className="cloak-btn-secondary" onClick={onOpenQuickBar}>
                      Open Quick Bar
                    </button>
                  }
                />
              </div>
              <div className="flex flex-wrap items-center justify-between gap-2 pt-1">
                <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                  Cloak is beta software — keep cloud wallet balances small ($5–$20) and back up keys with .cloakvault.
                </p>
                <OutsideLink href={WALLET_GUIDE_URL} label="Wallet guide" />
              </div>
            </div>
          )}
        </div>

        <div
          className="flex items-center justify-between gap-3 px-5 py-3.5"
          style={{ borderTop: "1px solid var(--border-hairline)" }}
        >
          <button type="button" className="cloak-btn-secondary" onClick={onClose}>
            Skip
          </button>
          <div className="flex items-center gap-0.5">
            {Array.from({ length: STEPS }, (_, index) => (
              <button
                key={index}
                type="button"
                aria-label={`Step ${index + 1} of ${STEPS}`}
                aria-current={index === step ? "step" : undefined}
                onClick={() => setStep(index)}
                className="inline-flex h-6 w-6 items-center justify-center rounded-full cursor-pointer hover:bg-[var(--bg-hover)]"
              >
                <span
                  aria-hidden="true"
                  className="h-[7px] w-[7px] rounded-full"
                  style={{ background: index === step ? "var(--text-primary)" : "var(--border-strong)" }}
                />
              </button>
            ))}
          </div>
          <div className="flex items-center gap-2">
            {step > 0 && (
              <button type="button" className="cloak-btn-secondary" onClick={() => setStep(step - 1)}>
                Back
              </button>
            )}
            <button
              ref={primaryRef}
              type="button"
              className="cloak-btn-primary"
              onClick={() => (step < STEPS - 1 ? setStep(step + 1) : onClose())}
            >
              {step < STEPS - 1 ? "Next" : "Start Using Cloak"}
            </button>
          </div>
        </div>
      </div>
    </dialog>
  );
}

function Row({
  icon,
  title,
  badge,
  detail,
  action,
  boxed = false,
}: {
  icon: ReactNode;
  title: string;
  badge?: ReactNode;
  detail: string;
  action: ReactNode;
  boxed?: boolean;
}) {
  return (
    <div
      className={`flex flex-wrap items-center gap-3 sm:flex-nowrap ${boxed ? "rounded-[10px] p-3.5" : "pt-3"}`}
      style={boxed ? { border: "1px solid var(--border-hairline)" } : { borderTop: "1px solid var(--border-hairline)" }}
    >
      <span className="shrink-0">{icon}</span>
      <div className="min-w-0 flex-1 space-y-1">
        <div className="flex flex-wrap items-center gap-2">
          <h3 className="text-[14px] font-semibold">{title}</h3>
          {badge}
        </div>
        <p className="text-[12.5px]" style={{ color: "var(--text-secondary)" }}>{detail}</p>
      </div>
      <div className="shrink-0">{action}</div>
    </div>
  );
}
