import { useEffect, useState, type ReactNode } from "react";
import { Activity, Briefcase, Cable, CheckCircle2, Cloud, Compass, EyeOff, Laptop, Lock, ShieldAlert, ShieldCheck, Smartphone, Terminal, Wallet, X } from "lucide-react";
import { SECURITY_PROFILE_META, type AppStateSnapshot, type DetectedCodingTool, type DiscoveredLocalServerDto, type GgufCatalogSnapshotDto, type SecurityProfile } from "../types/cloak";
import { cloakIpc } from "../lib/ipc";
import { Modal, SegmentedControl, StatusPill } from "./Controls";

export type TourDestination = "apps" | "local" | "cloud";
type TourTrack = "getStarted" | "connectApps";
const TOTAL_STEPS = 3;

const TourRow = ({ icon, title, badge, detail }: { icon: ReactNode; title: string; badge?: ReactNode; detail: string }) => (
  <div className="flex items-start gap-3 rounded-[10px] border border-hairline bg-subtle/60 p-3">
    <span className="mt-0.5 inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-[7px] border border-hairline bg-card">{icon}</span>
    <div className="min-w-0 flex-1 space-y-0.5">
      <div className="flex flex-wrap items-center gap-2"><h3 className="text-[13px] font-semibold">{title}</h3>{badge}</div>
      <p className="text-[12px] leading-relaxed text-sec">{detail}</p>
    </div>
  </div>
);

/** Welcome sheet matching `TourView.swift`: both "Get started" and "Connect apps" open a focused 3-step guided tour. */
export function WelcomeTour({ state, tools, localServers, boundless, onSelectProfile, onOpenLocalChat, onOpenNearChat, onOpen, onOpenPhonePairing, onClose }: {
  state: AppStateSnapshot; tools: DetectedCodingTool[]; localServers: DiscoveredLocalServerDto[]; boundless: boolean;
  onSelectProfile: (profile: SecurityProfile) => Promise<void>; onOpenLocalChat: () => void; onOpenNearChat?: () => void; onOpen: (destination: TourDestination) => void;
  onOpenPhonePairing?: () => void; onOpenQuickBar?: () => void; onClose: () => void;
}) {
  const [track, setTrack] = useState<TourTrack | null>(null);
  const [step, setStep] = useState(0);
  const [catalog, setCatalog] = useState<GgufCatalogSnapshotDto | null>(null);
  useEffect(() => { void cloakIpc.listGgufCatalog().then(setCatalog).catch(() => {}); }, []);

  const profile = state.securityProfile;
  const installed = catalog?.models.find((m) => m.installed), fits = !catalog || catalog.memoryGb == null || catalog.models.some((m) => catalog.memoryGb! >= m.needsMemoryGb);
  const server = localServers.find((s) => s.models.length > 0), ready = Boolean(installed || server), nearAllowed = profile === "privateCloud";
  const detected = [...new Set([...tools.map((t) => t.name), ...localServers.map((s) => s.kind)])].slice(0, 5);
  const toolNames = tools.slice(0, 4).map((t) => t.name).join(" · ");
  const providers = `${boundless ? "Boundless, " : ""}NEAR AI, Venice, Surplus, and Anon Inference`;
  const caption = !fits ? (nearAllowed ? "This PC can't run a local model, so Cloak starts with NEAR TEE." : "This PC can't run a local model.") : null;
  const offlineDetail = !fits ? (nearAllowed ? "This PC can't fit a local model, so finishing starts Chat with NEAR TEE." : "This PC can't fit a local model.")
    : "Start by choosing recent AI models to download. These are used privately and never need an internet connection.";

  const finish = (active: TourTrack) => {
    if (active === "getStarted") {
      if (fits) onOpenLocalChat();
      else if (nearAllowed && onOpenNearChat) onOpenNearChat();
      else onOpen("cloud");
    } else onOpen("apps");
  };

  if (track === null) {
    return (
      <Modal open id="welcome-tour" hideHeader maxWidth="max-w-[440px]" bodyClassName="p-6" onClose={onClose}>
        <div className="space-y-5">
          <div className="flex items-start justify-between gap-2">
            <div className="w-6 shrink-0" />
            <div className="text-center space-y-1">
              <h2 className="text-[20px] font-semibold tracking-tight">Welcome</h2>
              <p className="text-[13px] text-sec">Private AI that runs on this PC.</p>
            </div>
            <button type="button" onClick={onClose} aria-label="Close welcome" className="cloak-icon-btn inline-flex h-6 w-6 shrink-0 items-center justify-center rounded-full bg-subtle text-sec hover:text-ink cursor-pointer">
              <X aria-hidden="true" className="h-3.5 w-3.5" />
            </button>
          </div>
          {detected.length > 0 && (
            <p className="flex items-center justify-center gap-1.5 text-[12px] text-sec">
              <CheckCircle2 aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-ok" />
              <span className="truncate">Detected: {detected.join(" · ")}</span>
            </p>
          )}
          <div className="space-y-2.5">
            <button type="button" data-autofocus onClick={() => { setTrack("getStarted"); setStep(0); }} className="cloak-btn-primary w-full py-2.5 text-[13.5px]">Get started</button>
            <button type="button" onClick={() => { setTrack("connectApps"); setStep(0); }} className="cloak-btn-secondary w-full py-2.5 text-[13.5px]">Connect apps</button>
            {onOpenPhonePairing && (
              <button type="button" onClick={onOpenPhonePairing} className="cloak-btn-secondary w-full inline-flex items-center justify-center gap-2 py-2.5 text-[13.5px]">
                <Smartphone aria-hidden="true" className="h-4 w-4" />Pair iPhone &amp; Web (Optional)
              </button>
            )}
          </div>
          {caption && <p className="text-center text-[12px] text-sec">{caption}</p>}
        </div>
      </Modal>
    );
  }

  const header = track === "getStarted"
    ? [
        { title: "Offline Local AI", sub: "Open-weight models run right on this PC at $0 — no account or internet required." },
        { title: "Cloud AI & Security Posture", sub: "Choose when Cloak is allowed to reach Private Cloud or API-key providers." },
        { title: "Quick Access, Funds & Work", sub: "Everything else in Cloak stays one click or shortcut away." },
      ][step]
    : [
        { title: "Local Firewall Proxy", sub: "Point your coding agents at Cloak on localhost — zero cloud middleman." },
        { title: "Secrets, PII & Spend Caps", sub: "Three local guardrails inspect every agent request before anything leaves this PC." },
        { title: "Connect & Inspect Live Traffic", sub: "Wire up your tools in Connected Apps and verify the firewall in seconds." },
      ][step];

  return (
    <Modal open id="welcome-tour" hideHeader maxWidth="max-w-[520px]" bodyClassName="flex min-h-0 flex-1 flex-col p-0" onClose={onClose}>
      <div className="flex items-start justify-between gap-3 border-b border-hairline px-6 py-4">
        <div className="space-y-1">
          <p className="text-[11px] font-semibold uppercase tracking-wide text-info">{track === "getStarted" ? "Get Started" : "Connect Apps"} · {step + 1} of {TOTAL_STEPS}</p>
          <h2 className="text-[18px] font-semibold tracking-tight">{header.title}</h2>
          <p className="text-[12.5px] text-sec">{header.sub}</p>
        </div>
        <button type="button" onClick={onClose} aria-label="Close tour" className="cloak-icon-btn inline-flex h-6 w-6 shrink-0 items-center justify-center rounded-full bg-subtle text-sec hover:text-ink cursor-pointer">
          <X aria-hidden="true" className="h-3.5 w-3.5" />
        </button>
      </div>

      <div className="min-h-[250px] flex-1 overflow-y-auto px-6 py-4 space-y-2.5">
        {track === "getStarted" && step === 0 && (
          <>
            <TourRow icon={<Laptop aria-hidden="true" className="h-4 w-4 text-ok" />} title="Best Local Models" badge={!fits ? <StatusPill tone="amber">Cloud fallback</StatusPill> : ready ? <StatusPill tone="green">Ready offline</StatusPill> : undefined} detail={offlineDetail} />
            <TourRow icon={<ShieldCheck aria-hidden="true" className="h-4 w-4 text-info" />} title="Local Library & Voice" detail="Search local folders and PDFs or record offline voice notes inside Local." />
            <TourRow icon={<Lock aria-hidden="true" className="h-4 w-4 text-sec" />} title="Zero Unintended Traffic" detail="Your files and prompts stay on this PC unless you choose a cloud model." />
          </>
        )}
        {track === "getStarted" && step === 1 && (
          <>
            <div className="space-y-2 rounded-[10px] border border-hairline bg-subtle p-3">
              <p className="text-[12px] font-semibold text-sec">Allowed connections</p>
              <SegmentedControl<SecurityProfile> ariaLabel="Allowed connections" value={profile} onChange={(next) => void onSelectProfile(next)} options={[{ value: "localOnly", label: "Local PC only" }, { value: "anonCloud", label: "zkAPI only" }, { value: "privateCloud", label: "Cloud allowed" }]} />
              <p className="text-[11.5px] text-sec">{SECURITY_PROFILE_META[profile].summary}</p>
            </div>
            <TourRow icon={<Cloud aria-hidden="true" className="h-4 w-4 text-info" />} title="Private Cloud & zkAPI" detail={`Use hardware-attested TEE, unlinkable ZK proofs over Tor, or zero-retention models (${providers}).`} />
            <TourRow icon={<ShieldAlert aria-hidden="true" className="h-4 w-4 text-warn" />} title="Pre-Send Privacy Shield" detail="Cloak blocks leaked secrets and masks sensitive PII locally before any cloud prompt is sent." />
          </>
        )}
        {track === "getStarted" && step === 2 && (
          <>
            <TourRow icon={<Compass aria-hidden="true" className="h-4 w-4 text-info" />} title="Tray & Command Wheel" detail={state.quickBarShortcut ? `Open Quick Bar with ${state.quickBarShortcut} or Command Wheel with Alt+Shift+Space.` : "Ask Cloak from the system tray or open Command Wheel with Alt+Shift+Space."} />
            <TourRow icon={<Briefcase aria-hidden="true" className="h-4 w-4 text-ok" />} title="Private Funds & Work" detail="Hold shielded EVM or Zcash balances in Private, and earn while idle in Work (Darkbloom & Taskmarket)." />
            <TourRow icon={<Cable aria-hidden="true" className="h-4 w-4 text-sec" />} title="Shield Coding Agents Later" detail="Open Apps anytime to route Claude Code, Codex, OpenCode, or Cursor through Cloak's firewall." />
          </>
        )}
        {track === "connectApps" && step === 0 && (
          <>
            <TourRow icon={<Cable aria-hidden="true" className="h-4 w-4 text-info" />} title="Loopback Endpoint" badge={<StatusPill tone="green">127.0.0.1:{state.doorPort}</StatusPill>} detail={`Your coding agents talk only to Cloak on this PC (http://127.0.0.1:${state.doorPort}/v1). Cloak enforces policy before forwarding.`} />
            <TourRow icon={<Terminal aria-hidden="true" className="h-4 w-4 text-ok" />} title={toolNames ? "Detected on This PC" : "Works With Your Coding Tools"} detail={toolNames ? `${toolNames} — plus any OpenAI or Anthropic-compatible agent.` : "Supports Claude Code, Codex, OpenCode, Cursor, Goose, Grok Build, and any OpenAI/Anthropic-compatible CLI."} />
            <TourRow icon={<Laptop aria-hidden="true" className="h-4 w-4 text-sec" />} title="Local ($0) or Cloud Routing" detail="Route connected apps to your local models for free, or forward to Private Cloud with Tor and firewall rules." />
          </>
        )}
        {track === "connectApps" && step === 1 && (
          <>
            <TourRow icon={<ShieldAlert aria-hidden="true" className="h-4 w-4 text-warn" />} title="Private Data Mask" detail="Rewrites personal details into placeholders before cloud upload and rehydrates them locally in replies, while catching API keys and .env secrets pre-send. Easy to toggle off anytime." />
            <TourRow icon={<EyeOff aria-hidden="true" className="h-4 w-4 text-info" />} title="PII Redaction & Instant Pause" detail="Masks sensitive details locally. Click Pause apps in the tray anytime to freeze all agent traffic immediately." />
            <TourRow icon={<Wallet aria-hidden="true" className="h-4 w-4 text-ok" />} title="Daily Spend Caps" detail="Set a hard local USD spend limit per day so autonomous agents can never run up an unexpected bill." />
          </>
        )}
        {track === "connectApps" && step === 2 && (
          <>
            <TourRow icon={<Terminal aria-hidden="true" className="h-4 w-4 text-info" />} title="1. Wire Up Your Tool" detail="Pick your agent inside Connected Apps for one-click setup or copy the single-line environment snippet." />
            <TourRow icon={<ShieldCheck aria-hidden="true" className="h-4 w-4 text-ok" />} title="2. Run the Synthetic Secret Check" detail="Trigger the built-in fake-key test to confirm Cloak blocks secrets locally before your first real run." />
            <TourRow icon={<Activity aria-hidden="true" className="h-4 w-4 text-sec" />} title="3. Watch Live Traffic & Receipts" detail="Inspect every request, blocked secret, redacted field, and spend receipt live in the Activity tab." />
          </>
        )}
      </div>

      <div className="flex items-center justify-between gap-3 border-t border-hairline px-5 py-3.5 shrink-0">
        <button type="button" onClick={() => (step > 0 ? setStep(step - 1) : setTrack(null))} className="cloak-btn-secondary">Back</button>
        <div className="flex items-center gap-0.5">
          {Array.from({ length: TOTAL_STEPS }, (_, i) => (
            <button key={i} type="button" aria-label={`Step ${i + 1} of ${TOTAL_STEPS}`} aria-current={i === step ? "step" : undefined} onClick={() => setStep(i)} className="inline-flex h-6 w-6 items-center justify-center rounded-full cursor-pointer hover:bg-hover">
              <span aria-hidden="true" className={`h-[7px] w-[7px] rounded-full ${i === step ? "bg-ink" : "bg-strong"}`} />
            </button>
          ))}
        </div>
        <button type="button" data-autofocus className="cloak-btn-primary" onClick={() => (step < TOTAL_STEPS - 1 ? setStep(step + 1) : finish(track))}>
          {step < TOTAL_STEPS - 1 ? "Next" : track === "getStarted" ? "Start Chatting" : "Open Connected Apps"}
        </button>
      </div>
    </Modal>
  );
}
