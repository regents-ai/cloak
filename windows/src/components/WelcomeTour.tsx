import { useEffect, useState, type ReactNode } from "react";
import { Cable, CheckCircle2, Cloud, Command, Cpu, Laptop, ShieldCheck, Smartphone } from "lucide-react";
import {
  SECURITY_PROFILE_META, type AppStateSnapshot, type DetectedCodingTool,
  type DiscoveredLocalServerDto, type GgufCatalogSnapshotDto, type SecurityProfile,
} from "../types/cloak";
import { cloakIpc } from "../lib/ipc";
import { Modal, SegmentedControl, StatusPill } from "./Controls";
import { OutsideLink } from "./Feedback";

export type TourDestination = "apps" | "local" | "cloud";
const WALLET_GUIDE_URL = "https://regents.sh/docs/cloak/wallets";
const STEPS = 2;

const Row = ({ icon, title, badge, detail, action, boxed = false }: {
  icon: ReactNode; title: string; badge?: ReactNode; detail: string; action: ReactNode; boxed?: boolean;
}) => (
  <div className={`flex flex-wrap items-center gap-3 sm:flex-nowrap ${boxed ? "rounded-[10px] border border-hairline p-3.5" : "border-t border-hairline pt-3"}`}>
    <span className="shrink-0">{icon}</span>
    <div className="min-w-0 flex-1 space-y-1">
      <div className="flex flex-wrap items-center gap-2"><h3 className="text-[14px] font-semibold">{title}</h3>{badge}</div>
      <p className="text-[12.5px] text-sec">{detail}</p>
    </div>
    <div className="shrink-0">{action}</div>
  </div>
);

/** Two-step welcome tour matching `TourView.swift`, hosted in the shared `<Modal>` (`dialog#welcome-tour`). */
export function WelcomeTour({
  state, tools, localServers, boundless, onSelectProfile, onOpenLocalChat, onOpen, onOpenPhonePairing, onOpenQuickBar, onClose,
}: {
  state: AppStateSnapshot; tools: DetectedCodingTool[]; localServers: DiscoveredLocalServerDto[];
  boundless: boolean; onSelectProfile: (profile: SecurityProfile) => Promise<void>;
  onOpenLocalChat: () => void; onOpen: (destination: TourDestination) => void; onOpenPhonePairing?: () => void; onOpenQuickBar: () => void; onClose: () => void;
}) {
  const [step, setStep] = useState(0);
  const [catalog, setCatalog] = useState<GgufCatalogSnapshotDto | null>(null);
  useEffect(() => {
    let mounted = true;
    void cloakIpc.listGgufCatalog().then((next) => { if (mounted) setCatalog(next); }).catch(() => {});
    return () => { mounted = false; };
  }, []);

  const profile = state.securityProfile, cloudAllowed = profile !== "localOnly";
  const installed = catalog?.models.find((m) => m.installed), recommended = catalog?.models.find((m) => m.recommended);
  const server = localServers.find((s) => s.models.length > 0), ready = Boolean(installed || server);
  const providers = `${boundless ? "Boundless, " : ""}NEAR AI, Venice, and zkAPI`;
  const detected = [...new Set([...tools.map((t) => t.name), ...localServers.map((s) => s.kind)])].slice(0, 5);
  const toolNames = tools.slice(0, 4).map((t) => t.name).join(", ");

  return (
    <Modal open id="welcome-tour" hideHeader maxWidth="max-w-[640px]" bodyClassName="flex min-h-0 flex-1 flex-col p-0" onClose={onClose}>
      <div className="min-h-0 flex-1 overflow-y-auto overscroll-contain p-6">
        {step === 0 ? (
          <div className="space-y-4">
            <div className="space-y-1.5">
              <h2 className="text-[20px] font-semibold tracking-tight">Welcome</h2>
              <p className="text-[13px] text-sec">Pick how you want to start. You can switch or combine modes anytime.</p>
              {detected.length > 0 && <p className="flex items-center gap-1.5 text-[12px] text-sec"><CheckCircle2 aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-ok" /><span className="truncate">Detected on this PC: {detected.join(" · ")}</span></p>}
            </div>
            <Row boxed icon={<Laptop aria-hidden="true" className="h-5 w-5 text-ok" />} title="Offline Chat"
              badge={<StatusPill tone="green">{ready ? "Ready · Offline" : "Free · Offline"}</StatusPill>}
              detail={installed ? `${installed.name} is ready for offline chat. Ollama, LM Studio and other servers on this PC work too.`
                : server ? `${server.kind} on this PC is ready for offline chat.`
                : recommended ? `Download ${recommended.name} (${recommended.downloadGb} GB) once for offline chat with no account or crypto.`
                : "Download a model once for offline chat with no account or crypto."}
              action={<button type="button" className="cloak-btn-primary" onClick={ready ? onOpenLocalChat : () => onOpen("local")}>{ready ? "Open Local Chat" : "Local…"}</button>} />
            <Row boxed icon={<Cable aria-hidden="true" className="h-5 w-5 text-info" />} title="Coding Agents"
              badge={<StatusPill tone="neutral">127.0.0.1:{state.doorPort} · PII Redaction</StatusPill>}
              detail={toolNames ? `Route ${toolNames} and other tools through Cloak with pre-send secret blocking, PII redaction, and spend caps across local ($0) or cloud models.`
                : "Route Claude Code, OpenCode, Goose, and Grok Build through Cloak with secret blocking, PII redaction, and daily spend caps."}
              action={<button type="button" className="cloak-btn-secondary" onClick={() => onOpen("apps")}>Connect Apps…</button>} />
            {onOpenPhonePairing && (
              <Row boxed icon={<Smartphone aria-hidden="true" className="h-5 w-5 text-info" />} title="iPhone & regents.sh"
                badge={<StatusPill tone="neutral">Optional · Trio</StatusPill>}
                detail="Pair Regents Mobile on iPhone over Wi-Fi or Tailscale and optionally link regents.sh to stream desktop models, hand off chats, and co-sign with Face ID."
                action={<button type="button" className="cloak-btn-secondary" onClick={onOpenPhonePairing}>Pair iPhone…</button>} />
            )}
            <div className="space-y-3 rounded-[10px] p-3.5 bg-subtle border border-hairline">
              <div className="space-y-2">
                <p className="text-[13px] font-semibold">Allowed connections</p>
                <SegmentedControl<SecurityProfile> ariaLabel="Allowed connections" value={profile} onChange={(next) => void onSelectProfile(next)}
                  options={[{ value: "localOnly", label: "Local PC only" }, { value: "anonCloud", label: "zkAPI only" }, { value: "privateCloud", label: "Cloud allowed" }]} />
              </div>
              <Row icon={<Cloud aria-hidden="true" className="h-4 w-4 text-sec" />} title="Cloud & Credits"
                badge={<StatusPill tone="neutral">{cloudAllowed ? (profile === "anonCloud" ? "zkAPI Only" : `${boundless ? 4 : 3} Providers`) : "Cloud Disabled"}</StatusPill>}
                detail={cloudAllowed ? `Cloud models from ${providers}.` : `Turned off by ${SECURITY_PROFILE_META[profile].title}. Switch to zkAPI only or Cloud allowed.`}
                action={<button type="button" className="cloak-btn-secondary" disabled={!cloudAllowed} onClick={() => onOpen("cloud")}>Set Up…</button>} />
            </div>
          </div>
        ) : (
          <div className="space-y-4">
            <h2 className="text-[20px] font-semibold tracking-tight">Boundaries</h2>
            <div className="space-y-2.5">
              <Row boxed icon={<Cpu aria-hidden="true" className="h-5 w-5 text-ok" />} title="This PC" detail="Built-in models, Local Files, and Local Voice work offline on this PC." action={<button type="button" className="cloak-btn-secondary" onClick={() => onOpen("local")}>Local…</button>} />
              <Row boxed icon={<ShieldCheck aria-hidden="true" className="h-5 w-5 text-info" />} title="Privacy Shield" detail={`Secret Tripwire blocks leaked API keys, private words are masked, and you can review exact cloud prompts before sending to ${providers}.`} action={<button type="button" className="cloak-btn-secondary" disabled={!cloudAllowed} onClick={() => onOpen("cloud")}>Cloud &amp; Credits…</button>} />
              <Row boxed icon={<Command aria-hidden="true" className="h-5 w-5 text-sec" />} title="Quick Bar" detail={state.quickBarShortcut ? `Open Cloak over any app with ${state.quickBarShortcut}.` : "Open Cloak over any app."} action={<button type="button" className="cloak-btn-secondary" onClick={onOpenQuickBar}>Open Quick Bar</button>} />
            </div>
            <div className="flex flex-wrap items-center justify-between gap-2 pt-1">
              <p className="text-[12px] text-sec">Cloak is beta software. Keep cloud wallet balances small ($5–$20) and back up your keys.</p>
              <OutsideLink href={WALLET_GUIDE_URL} label="Wallet guide" />
            </div>
          </div>
        )}
      </div>

      <div className="flex items-center justify-between gap-3 px-5 py-3.5 border-t border-hairline shrink-0">
        <button type="button" className="cloak-btn-secondary" onClick={onClose}>Skip</button>
        <div className="flex items-center gap-0.5">
          {Array.from({ length: STEPS }, (_, index) => (
            <button key={index} type="button" aria-label={`Step ${index + 1} of ${STEPS}`} aria-current={index === step ? "step" : undefined} onClick={() => setStep(index)}
              className="inline-flex h-6 w-6 items-center justify-center rounded-full cursor-pointer hover:bg-hover">
              <span aria-hidden="true" className={`h-[7px] w-[7px] rounded-full ${index === step ? "bg-ink" : "bg-strong"}`} />
            </button>
          ))}
        </div>
        <div className="flex items-center gap-2">
          {step > 0 && <button type="button" className="cloak-btn-secondary" onClick={() => setStep(step - 1)}>Back</button>}
          <button type="button" data-autofocus className="cloak-btn-primary" onClick={() => (step < STEPS - 1 ? setStep(step + 1) : onClose())}>{step < STEPS - 1 ? "Next" : "Start Using Cloak"}</button>
        </div>
      </div>
    </Modal>
  );
}
