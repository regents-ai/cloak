import { lazy, Suspense, useCallback, useEffect, useRef, useState } from "react";
import { AlertCircle, CheckCircle2, Command, Info, Lock, ShieldAlert, ShieldCheck, Slash, SlidersHorizontal, Trash2, X } from "lucide-react";
import WindowsUpdates from "../components/WindowsUpdates";
import { CoverLog, SessionLog, StartedCommands } from "../components/DiagnosticsLogs";
import { Feedback } from "../components/Feedback";
import { FIREWALL_PRESET_META, FREE_MEMORY_OPTS, PROOF_FRESHNESS_OPTS, SECURITY_PROFILE_META, type AppSettingsPatch, type AppStateSnapshot, type EncryptedKvCacheStatusDto, type FirewallPreset, type FirewallRulePatch, type FreeMemory, type MemoryDto, type OfflineVoiceStatusDto, type Phase3RuntimeStatusDto, type ProofFreshness, type SecurityProfile } from "../types/cloak";
import { ConfirmModal, SegmentedControl, StatusPill, Switch } from "../components/Controls";
import { CopyButton, DaemonToggleBtn, InlineSaveField, ItemRow, KvList, ProgressBar, SectionCard, SettingRow, StatusNote, SubtlePanel, TechDetailsDisclosure, ToggleRow } from "../components/primitives";
import { PhoneCompanionCard } from "../components/PhoneCompanionCard";
import { RegentsAccountCard } from "../components/RegentsAccountCard";
import { formatBytes, lastCheckText, memoryDetail } from "../lib/format";
import { useAppVersion, useAsyncAction, useKeyedAsync, usePolling, useTauriEvent } from "../lib/hooks";
import { cloakIpc, plural } from "../lib/ipc";
import { SETTINGS_TABS, type SettingsTab } from "../lib/navigation";
import { runPhase3DaemonOp } from "../lib/phase3Daemon";
import { deviceNoun, platformLabel, secretAccountLabel, systemTrayLabel, type CloakPlatform } from "../lib/platform";
import { rpc } from "../lib/rpc";
import { shieldedWalletIpc } from "../lib/shieldedWalletIpc";
import { settleAll } from "../lib/uiHelpers";
import type { ShieldedWalletStatusDto } from "../types/shieldedWallet";

const CreditsDialog = lazy(() => import("../components/CreditsDialog"));
const TrustProofsDialog = lazy(() => import("../components/TrustProofsDialog"));
const SHORTCUT_PRESETS = ["Alt+Space", "Ctrl+Shift+K"];
const NAMED_KEYS: Record<string, string> = { Space: "Space", Enter: "Enter", Tab: "Tab", Backspace: "Backspace", Delete: "Delete", Insert: "Insert", Home: "Home", End: "End", PageUp: "PageUp", PageDown: "PageDown", ArrowUp: "Up", ArrowDown: "Down", ArrowLeft: "Left", ArrowRight: "Right", Escape: "Esc", Minus: "-", Equal: "=", BracketLeft: "[", BracketRight: "]", Backslash: "\\", Semicolon: ";", Quote: "'", Comma: ",", Period: ".", Slash: "/", Backquote: "`" };

function shortcutFromKey(e: React.KeyboardEvent): string | null {
  if (!(e.ctrlKey || e.altKey) || e.metaKey) return null;
  const key = /^Key([A-Z])$/.exec(e.code)?.[1] ?? /^Digit(\d)$/.exec(e.code)?.[1] ?? (/^F([1-9]|1\d|2[0-4])$/.test(e.code) ? e.code : NAMED_KEYS[e.code]);
  return key ? [e.ctrlKey && "Ctrl", e.altKey && "Alt", e.shiftKey && "Shift", key].filter(Boolean).join("+") : null;
}

function ShortcutRecorder({ shortcut, refusal }: { shortcut: string | null; refusal: string | null }) {
  const [stage, setStage] = useState<"idle" | "recording" | "refused">("idle"), recording = stage !== "idle";
  const save = useAsyncAction((next: string | null) => cloakIpc.updateSettings({ quickBarShortcut: next }));
  const take = (e: React.KeyboardEvent<HTMLButtonElement>) => {
    if (!recording) return; e.preventDefault(); e.stopPropagation();
    if (["Control", "Alt", "Shift", "Meta", "AltGraph"].includes(e.key)) return;
    const next = shortcutFromKey(e); if (next) { setStage("idle"); void save.run(next); } else setStage(e.code === "Escape" ? "idle" : "refused");
  };
  return (
    <div className="space-y-1.5">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <span className="text-[12.5px] text-sec">Shortcut</span>
        <div className="flex flex-wrap shrink-0 items-center gap-1.5">
          {SHORTCUT_PRESETS.map((p) => <button key={p} type="button" disabled={p === shortcut && !refusal} onClick={() => void save.run(p)} className="cloak-btn-secondary">Use {p}</button>)}
          <button type="button" aria-label={recording ? "Stop recording" : "Record a new shortcut"} onClick={() => setStage(recording ? "idle" : "recording")} onKeyDown={take} onBlur={() => setStage("idle")} className={`font-mono-cloak inline-flex min-w-[132px] items-center justify-center gap-1 rounded-[6px] px-2 py-1 text-[11.5px] font-semibold border ${recording ? "bg-hover border-ok" : "bg-subtle border-strong"}`}><Command aria-hidden="true" className="h-3 w-3" />{recording ? "Press Keys…" : (shortcut ?? "Record Shortcut")}</button>
          <button type="button" aria-label="Clear Shortcut" title="Clear Shortcut" disabled={shortcut === null || recording} onClick={() => void save.run(null)} className="inline-flex h-6 w-6 items-center justify-center rounded-full disabled:opacity-0 text-muted"><X aria-hidden="true" className="h-3.5 w-3.5" /></button>
        </div>
      </div>
      <p role="status" className="min-h-[18px] text-right text-[12px] text-err">{(stage === "refused" ? "Hold Ctrl or Alt with the key." : (save.error ?? refusal)) ?? ""}</p>
    </div>
  );
}

function LaunchAtLogin({ stamp }: { stamp: AppStateSnapshot }) {
  const [on, setOn] = useState(false), toggle = useAsyncAction(async (next: boolean) => setOn(await cloakIpc.setLaunchAtLogin(next)));
  useEffect(() => { void cloakIpc.getLaunchAtLogin().then(setOn, () => {}); }, [stamp]);
  return (
    <div className="space-y-1 p-4">
      <ToggleRow title="Launch at login" checked={on} onChange={(next) => void toggle.run(next)} description={`Opens Cloak in the ${systemTrayLabel(stamp.platform)} when you sign in. Local models load on demand, and Tor starts only when you pick a Tor route.`} />
      <p role="status" className="min-h-[18px] text-right text-[12px] text-err">{toggle.error ?? ""}</p>
    </div>
  );
}

type BackupState = ["text-ok" | "text-warn" | "text-muted", string];

function WalletBackupsCard({ platform, securityProfile, credentialsLocked, onOpenFunds, onOpenPrivateFunds }: { platform: CloakPlatform; securityProfile: SecurityProfile; credentialsLocked?: boolean; onOpenFunds: () => void; onOpenPrivateFunds: (rail?: "evm" | "zcash") => void }) {
  const [status, setStatus] = useState<{ operating: boolean | null; evm: ShieldedWalletStatusDto | null; zcash: { hasWallet: boolean; isOpen?: boolean } | null } | null>(null), [error, setError] = useState<string | null>(null);
  useEffect(() => {
    void settleAll([["Operating wallets", cloakIpc.listVaultWallets()], ["Private Funds EVM", shieldedWalletIpc.status()], ["Private Funds Zcash", rpc<{ hasWallet: boolean; isOpen?: boolean }>("zcash_wallet_call", { op: "status" })]] as const)
      .then(({ values: [w, e, z], errors }) => { setError(errors.length ? errors.join(" · ") : null); setStatus({ operating: w ? w.length > 0 : null, evm: e, zcash: z }); });
  }, [credentialsLocked]);
  const pending: BackupState = ["text-muted", "Checking…"], unknown: BackupState = ["text-muted", "Unknown"], device = deviceNoun(platform);
  const rows: Array<{ title: string; caption: string; state: BackupState; label: string; ariaLabel: string; onClick: () => void; blocked: string | null }> = [
    { title: "Operating Wallets", caption: "Venice, Boundless, Surplus, Arc, Taskmarket · exported via encrypted .cloakvault backup.", state: !status ? pending : status.operating === null ? unknown : (status.operating ? ["text-ok", "Active"] : ["text-muted", "Not set up"]), label: "Back Up…", ariaLabel: "Back Up Operating Wallets", onClick: onOpenFunds, blocked: securityProfile === "localOnly" ? "Turn on Anonymous Cloud (Tor) or Cloud allowed above to back up." : null },
    { title: "Private Funds · EVM", caption: "Separate 12-word recovery phrase — not included in .cloakvault backups.", state: !status ? pending : !status.evm ? unknown : (status.evm.isOpen ? ["text-warn", "Active · 12-word"] : status.evm.hasWallet ? ["text-warn", "Locked · 12-word"] : ["text-muted", "Not created"]), label: "Open…", ariaLabel: "Open Private Funds · EVM", onClick: () => onOpenPrivateFunds("evm"), blocked: null },
    { title: "Private Funds · Zcash", caption: "Separate 24-word recovery phrase — back up in Private Funds.", state: !status ? pending : !status.zcash ? unknown : (status.zcash.isOpen ? ["text-warn", "Active · 24-word"] : status.zcash.hasWallet ? ["text-warn", "Locked · 24-word"] : ["text-muted", "Not created"]), label: "Open…", ariaLabel: "Open Private Funds · Zcash", onClick: () => onOpenPrivateFunds("zcash"), blocked: null },
  ];
  return (
    <SectionCard headingId="wallet-backups-heading" title="Wallet Backups" className="p-5 space-y-3">
      <div className="cloak-subtle divide-y divide-hairline">
        {rows.map((r) => (
          <ItemRow key={r.title} className="px-3.5 py-2.5" primary={r.title} secondary={<><p>{r.caption}</p>{r.blocked && <p className="text-warn">{r.blocked}</p>}</>} actions={<><span className={`text-[12px] font-medium ${r.state[0]}`}>{r.state[1]}</span><button type="button" aria-label={r.ariaLabel} disabled={r.blocked !== null} onClick={r.onClick} className="cloak-btn-secondary">{r.label}</button></>} />
        ))}
      </div>
      <StatusNote error={error} />
      <p className="text-[12px] text-muted">Cloak keeps keys strictly on this {device} with no cloud sync. Back up each active boundary before erasing or replacing your {device}.</p>
    </SectionCard>
  );
}

const DaemonStatusRow = ({ label, state, text, start, stop, blocked, busy, hideToggle, padded = false, onToggle }: {
  label: string; state: string | undefined; text: string; start: string; stop: string; blocked?: boolean; busy: boolean; hideToggle: boolean; padded?: boolean; onToggle: () => void;
}) => (
  <div className={`flex flex-wrap items-center justify-between gap-3 ${padded ? "px-3.5 py-2.5" : ""}`}>
    <div className="flex items-center gap-2"><span className="text-[13px] font-medium">{label}</span><StatusPill tone={state === "running" ? "green" : state === "error" ? "red" : "neutral"}>{text}</StatusPill></div>
    {!hideToggle && <DaemonToggleBtn primaryWhenStopped={false} running={state === "running"} busy={busy} disabled={busy || Boolean(blocked)} stopLabel={stop} startLabel={start} onClick={onToggle} />}
  </div>
);

export function GeneralView({
  state, phase3Status, requestedTab, saveChatHistory, historyBusy, onStateUpdated, onPhase3StatusUpdated,
  onUpdateSettings, onUpdateRule, onChangeSaveChatHistory, onSelectProfile, onToggleParanoidMode, onOpenLocalModels, onSelectPreset, onOpenAppsFirewall,
  onOpenQuickBar, onPreviewTripwire, onOpenTour, onRestoreDefaults, onOpenFunds, onOpenPrivateFunds, onAnnounce, checkUpdates, onUpdatesChecked,
  trustProofsRequestSeq = 0, phonePairRequestSeq = 0,
}: {
  state: AppStateSnapshot; phase3Status: Phase3RuntimeStatusDto | null; requestedTab?: { tab: SettingsTab; focus?: string; seq: number } | null;
  saveChatHistory: boolean; historyBusy: boolean; onStateUpdated: (next: AppStateSnapshot) => void; onPhase3StatusUpdated: (next: Phase3RuntimeStatusDto) => void;
  onUpdateSettings: (patch: AppSettingsPatch, msg?: string) => Promise<void>; onUpdateRule: (patch: FirewallRulePatch) => Promise<void>;
  onChangeSaveChatHistory: (v: boolean) => void; onSelectProfile: (profile: SecurityProfile) => Promise<void>;
  onToggleParanoidMode?: (enabled: boolean) => Promise<void>; onOpenLocalModels?: () => void;
  onSelectPreset: (preset: FirewallPreset) => Promise<void>; onOpenAppsFirewall: () => void; onOpenQuickBar: () => Promise<void>;
  onPreviewTripwire: () => Promise<void>; onOpenTour: () => void; onRestoreDefaults: () => Promise<void>; onOpenFunds: () => void; onOpenPrivateFunds: (rail?: "evm" | "zcash") => void; onAnnounce: (msg: string) => void;
  checkUpdates: boolean; onUpdatesChecked: () => void; trustProofsRequestSeq?: number; phonePairRequestSeq?: number;
}) {
  const [tab, setTab] = useState<SettingsTab>(requestedTab?.tab ?? "preferences"), [modal, setModal] = useState<null | "credits" | "restore" | "trust">(null);
  const [memory, setMemory] = useState<MemoryDto | null>(null), [kvCache, setKvCache] = useState<EncryptedKvCacheStatusDto | null>(null), [portDraft, setPortDraft] = useState(String(state.doorPort));
  const [paranoidChecks, setParanoidChecks] = useState<{ localReady: boolean; coverState: string } | null>(null);
  const appVersion = useAppVersion("0.11.0");
  const daemonAct = useKeyedAsync(onAnnounce), kvAct = useAsyncAction(async (fn: () => Promise<void>) => fn(), onAnnounce);
  const paranoidAct = useAsyncAction(async (enabled: boolean) => {
    if (onToggleParanoidMode) {
      await onToggleParanoidMode(enabled);
    } else {
      onStateUpdated(await cloakIpc.setParanoidMode(enabled));
      onAnnounce(enabled ? "Paranoid Mode enabled" : "Paranoid Mode disabled");
    }
  }, onAnnounce);
  const portAct = useAsyncAction(async () => {
    const t = portDraft.trim(); if (t === String(state.doorPort)) return;
    const port = /^\d+$/.test(t) ? Number(t) : NaN; if (!(port >= 1024 && port <= 65535)) throw new Error("Use a number from 1024 to 65535.");
    onStateUpdated(await cloakIpc.setDoorPort(port)); onAnnounce(`Port ${port} saved. Connect your apps again.`);
  });

  const focusSeqRef = useRef(0), highlightTimerRef = useRef<number | null>(null);
  const focusSection = useCallback((focusId: string) => {
    const el = document.getElementById(focusId);
    if (!el) return;
    if (highlightTimerRef.current !== null) window.clearTimeout(highlightTimerRef.current);
    el.scrollIntoView({ behavior: window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth", block: "center" });
    el.classList.remove("cloak-arrival-highlight"); void el.offsetWidth; el.classList.add("cloak-arrival-highlight");
    highlightTimerRef.current = window.setTimeout(() => { el.classList.remove("cloak-arrival-highlight"); highlightTimerRef.current = null; }, 1100);
  }, []);
  useEffect(() => () => { if (highlightTimerRef.current !== null) window.clearTimeout(highlightTimerRef.current); }, []);
  useEffect(() => { if (requestedTab) setTab(requestedTab.tab); }, [requestedTab]);
  useEffect(() => {
    const focusId = requestedTab?.focus, seq = requestedTab?.seq ?? 0;
    if (!focusId || seq <= focusSeqRef.current || !document.getElementById(focusId)) return;
    focusSeqRef.current = seq;
    focusSection(focusId);
  }, [requestedTab?.seq, requestedTab?.focus, tab, focusSection]);
  useEffect(() => { setPortDraft(String(state.doorPort)); portAct.clearError(); }, [state.doorPort]);
  useEffect(() => { if (trustProofsRequestSeq > 0) { setTab("status"); setModal("trust"); } }, [trustProofsRequestSeq]);
  useEffect(() => { if (phonePairRequestSeq > 0 || checkUpdates) setTab("preferences"); }, [phonePairRequestSeq, checkUpdates]);
  const readMem = useCallback(() => { void cloakIpc.readMemory().then(setMemory, () => {}); }, []);
  useEffect(() => { if (tab === "status") readMem(); else if (tab === "advanced") void cloakIpc.getKvCacheStatus().then(setKvCache, () => {}); }, [tab, readMem]);
  usePolling(tab === "status", 3000, readMem);
  useEffect(() => {
    if (!state.paranoidModeEnabled || tab !== "preferences") return;
    let active = true;
    void Promise.allSettled([cloakIpc.listGgufCatalog(), cloakIpc.getManagedLlamaStatus(), cloakIpc.getParanoidCoverStatus()]).then(([cat, managed, cover]) => {
      if (!active) return;
      const installedAny = cat.status === "fulfilled" && cat.value.models.some((m) => m.installed);
      const managedRunning = managed.status === "fulfilled" && managed.value.running;
      const localReady = Boolean(state.localServerUrl) || installedAny || managedRunning;
      const coverState = cover.status === "fulfilled" && typeof cover.value?.state === "string" ? cover.value.state : "off";
      setParanoidChecks({ localReady, coverState });
    });
    return () => { active = false; };
  }, [state.paranoidModeEnabled, state.localServerUrl, phase3Status?.torState, tab]);

  const closeModal = useCallback(() => setModal(null), []), profileMeta = SECURITY_PROFILE_META[state.securityProfile];
  const activePreset: FirewallPreset | null = state.firewallLevel === "custom" ? null : state.firewallLevel, presetMeta = activePreset ? FIREWALL_PRESET_META[activePreset] : null, fw = state.firewallSnapshot;
  const toggleDaemon = (kind: "tor" | "vm") => void daemonAct.run(kind, async () => {
    const running = kind === "tor" ? phase3Status?.torState === "running" : phase3Status?.vmState === "running";
    const res = await runPhase3DaemonOp(kind, running ? "stop" : "start");
    if (res.status) onPhase3StatusUpdated(res.status);
    onAnnounce(res.message);
  });
  const torPct = phase3Status && Number.isFinite(phase3Status.torBootstrapPercent) ? Math.max(0, Math.min(100, Math.round(phase3Status.torBootstrapPercent))) : 0;
  const vmUnsupported = state.platform === "linux";
  const torText = phase3Status?.torState === "running" ? "Connected" : phase3Status?.torState === "bootstrapping" ? `Connecting ${torPct}%` : "Stopped";
  const vmText = vmUnsupported ? "Unavailable" : phase3Status?.vmState === "running" ? "Running" : "Stopped";
  const vmBlocked = vmUnsupported || (phase3Status?.vmState !== "running" && !phase3Status?.hypervPreflight?.ready);
  const doorAddress = `127.0.0.1:${state.doorPort}`, doorStatusLabel = state.doorPaused ? "Paused" : state.door.state === "open" ? `Running (${doorAddress})` : state.door.state === "refused" ? (state.door.refusal.kind === "portTaken" ? `Port ${state.door.refusal.port} in use` : "Port unavailable") : "Stopped";

  return (
    <div className="mx-auto max-w-[820px] space-y-5 pb-8">
      <header className="space-y-3">
        <h1 className="text-[22px] font-semibold tracking-tight">Settings</h1>
        <div className="max-w-[540px]"><SegmentedControl<SettingsTab> ariaLabel="Settings section" value={tab} onChange={setTab} options={SETTINGS_TABS.map((t) => ({ value: t.id, label: t.label }))} /></div>
      </header>

      {tab === "preferences" && (
        <div className="space-y-5">
          <SectionCard id="settings-connections" headingId="rule-1-heading" title="Allowed connections" className="scroll-mt-4 p-5 space-y-4">
            <SegmentedControl<SecurityProfile>
              ariaLabel="Allowed connections"
              value={state.offlineSessionEnforced ? "localOnly" : state.securityProfile}
              onChange={(next) => void onSelectProfile(next)}
              options={[
                {
                  value: "localOnly",
                  label: "Local PC only",
                  disabled: Boolean(state.paranoidModeEnabled || state.offlineSessionEnforced),
                },
                { value: "anonCloud", label: "Anonymous Cloud (Tor)", disabled: Boolean(state.offlineSessionEnforced) },
                {
                  value: "privateCloud",
                  label: "Cloud allowed",
                  disabled: Boolean(state.paranoidModeEnabled || state.offlineSessionEnforced),
                },
              ]}
            />
            {state.paranoidModeEnabled && (
              <p className="flex items-center gap-1.5 text-[12px] text-sec">
                <Lock aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-warn" />
                <span>{state.offlineSessionEnforced ? "Strict Offline Session keeps network access off while Paranoid Mode is armed." : "Locked to Anonymous Cloud (Tor) while Paranoid Mode is on."}</span>
              </p>
            )}
            <p className="text-[13px] leading-relaxed text-sec">{profileMeta.summary}</p>
            <SubtlePanel className="grid gap-3 p-3.5 sm:grid-cols-2">
              {([["Allowed", profileMeta.allowed, false], [state.securityProfile === "privateCloud" ? "Guardrails" : "Blocked", profileMeta.blocked, true]] as const).map(([hdr, items, muted]) => (
                <div key={hdr} className="space-y-2"><p className="text-[11.5px] font-semibold text-sec">{hdr}</p><ul className="space-y-1.5">{items.map((i) => <li key={i} className={`flex items-start gap-2 text-[12.5px] ${muted ? "text-sec" : ""}`}>{!muted ? <CheckCircle2 aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0 text-ok" /> : state.securityProfile === "privateCloud" ? <Info aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0" /> : <Slash aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0" />}<span>{i}</span></li>)}</ul></div>
              ))}
            </SubtlePanel>
            <div className="border-t border-hairline pt-3.5 space-y-3">
              <ToggleRow
                title="Paranoid Mode"
                checked={Boolean(state.paranoidModeEnabled)}
                disabled={paranoidAct.busy}
                onChange={(next) => void paranoidAct.run(next)}
                description={`One-click high-security posture. Locks Anonymous Cloud (Tor), Cover Traffic, and mandatory Prompt Rewriting on. Keeps your files on this ${deviceNoun(state.platform)} and sends only one reviewed abstract question when needed.`}
              />
              {state.paranoidModeEnabled && (
                <SubtlePanel className="p-3.5 space-y-2.5 text-[12px]">
                  <p className="font-semibold text-sec">Automatic prerequisite checks</p>
                  <div className="divide-y divide-hairline">
                    <div className="flex flex-wrap items-center justify-between gap-2 py-1.5">
                      <span className="inline-flex items-center gap-1.5 font-medium">
                        {paranoidChecks?.localReady ? <CheckCircle2 aria-hidden="true" className="h-3.5 w-3.5 text-ok" /> : <AlertCircle aria-hidden="true" className="h-3.5 w-3.5 text-warn" />}
                        Local AI model
                      </span>
                      <div className="flex items-center gap-2">
                        <span className={paranoidChecks?.localReady ? "text-ok" : "text-warn"}>{paranoidChecks === null ? "Checking…" : paranoidChecks.localReady ? "Ready" : "Setup needed"}</span>
                        {paranoidChecks && !paranoidChecks.localReady && onOpenLocalModels && (
                          <button type="button" onClick={onOpenLocalModels} className="cloak-btn-secondary text-[11.5px]">Local Models…</button>
                        )}
                      </div>
                    </div>
                    <div className="flex flex-wrap items-center justify-between gap-2 py-1.5">
                      <span className="inline-flex items-center gap-1.5 font-medium">
                        {phase3Status?.torState === "running" ? <CheckCircle2 aria-hidden="true" className="h-3.5 w-3.5 text-ok" /> : <AlertCircle aria-hidden="true" className="h-3.5 w-3.5 text-warn" />}
                        Tor
                      </span>
                      <div className="flex items-center gap-2">
                        <span className={phase3Status?.torState === "running" ? "text-ok" : "text-warn"}>{torText}</span>
                        {phase3Status?.torState !== "running" && !state.offlineSessionEnforced && (
                          <button type="button" disabled={daemonAct.isBusy("tor")} onClick={() => toggleDaemon("tor")} className="cloak-btn-secondary text-[11.5px]">{daemonAct.isBusy("tor") ? "Starting…" : "Start Tor"}</button>
                        )}
                      </div>
                    </div>
                    <div className="flex flex-wrap items-center justify-between gap-2 py-1.5">
                      <span className="inline-flex items-center gap-1.5 font-medium">
                        {paranoidChecks?.coverState === "active" ? <CheckCircle2 aria-hidden="true" className="h-3.5 w-3.5 text-ok" /> : <AlertCircle aria-hidden="true" className="h-3.5 w-3.5 text-warn" />}
                        Cover traffic
                      </span>
                      <span className={paranoidChecks?.coverState === "active" ? "text-ok" : "text-sec"}>
                        {paranoidChecks?.coverState === "active"
                          ? "Active"
                          : phase3Status?.torState === "running"
                            ? ({
                                pausedCapReached: "Paused (cap reached)",
                                pausedTorDown: "Paused (Tor off)",
                                pausedWorkerStopped: "Paused",
                                stoppedSessionEnded: "Stopped",
                                off: "Off",
                              }[paranoidChecks?.coverState ?? ""] ?? "Starting…")
                            : "Waiting for Tor"}
                      </span>
                    </div>
                    <div className="flex flex-wrap items-center justify-between gap-2 py-1.5">
                      <span className="inline-flex items-center gap-1.5 font-medium">
                        <AlertCircle aria-hidden="true" className="h-3.5 w-3.5 text-warn" />
                        zkAPI / Anon route
                      </span>
                      <span className="text-warn">macOS only — no weaker substitute</span>
                    </div>
                  </div>
                  <p className="text-[11.5px] text-muted">zkAPI Sealed VM is currently available only on macOS. Cloak will not substitute an account-linked API on {platformLabel(state.platform)}, and never downloads models automatically. Turning Paranoid Mode off restores your previous settings.</p>
                </SubtlePanel>
              )}
            </div>
          </SectionCard>

          <SectionCard
            headingId="general-tor-heading"
            title="Tor"
            subtitle={
              state.securityProfile === "localOnly" || state.offlineSessionEnforced
                ? "Turn on Anonymous Cloud (Tor) or Cloud allowed above to use Tor."
                : "Tor routes cloud traffic; the local rewriter runs alongside Tor when rewriting is on."
            }
            className="p-5"
          >
            <DaemonStatusRow
              label="Tor"
              state={state.securityProfile === "localOnly" || state.offlineSessionEnforced ? undefined : phase3Status?.torState}
              text={state.securityProfile === "localOnly" || state.offlineSessionEnforced ? "Off" : torText}
              start="Start Tor"
              stop="Stop Tor"
              busy={daemonAct.isBusy("tor")}
              hideToggle={state.securityProfile === "localOnly" || Boolean(state.offlineSessionEnforced)}
              onToggle={() => toggleDaemon("tor")}
            />
          </SectionCard>

          <SectionCard headingId="rule-2-heading" title="Cloak Firewall" className="p-5 space-y-4" actions={state.firewallLevel === "custom" ? (<><StatusPill tone="amber" icon={<SlidersHorizontal aria-hidden="true" className="h-3 w-3" />}>Custom</StatusPill><button type="button" onClick={() => void onSelectPreset("standard")} className="cloak-btn-secondary">Reset</button></>) : undefined}>
            <SegmentedControl<FirewallPreset> ariaLabel="Cloak Firewall preset" value={activePreset} onChange={(next) => void onSelectPreset(next)} options={[{ value: "standard", label: "Standard" }, { value: "strict", label: "Strict" }, { value: "paranoid", label: "Paranoid" }]} />
            <p className="text-[13px] leading-relaxed text-sec">{presetMeta ? presetMeta.summary : "Your own mix of rules. Pick a preset, or change single rules in Connected Apps."}</p>
            {presetMeta ? <ul className="space-y-1.5 rounded-[8px] bg-subtle border border-hairline p-3.5">{presetMeta.bullets.map((b) => <li key={b} className="flex items-start gap-2 text-[12.5px]"><ShieldCheck aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0 text-ok" /><span>{b}</span></li>)}</ul> : state.firewallCustomHighlights.length > 0 && <div className="flex flex-wrap items-center gap-1.5 rounded-[8px] p-3 text-[12px] cloak-tone-warn text-warn"><SlidersHorizontal aria-hidden="true" className="h-3.5 w-3.5 shrink-0" /><span className="font-medium">{state.firewallCustomHighlights.join(" · ")}</span></div>}
            <div className="flex flex-wrap items-center justify-between gap-3 pt-1"><p className="text-[12px] text-muted">Your local files and notes never leave this {deviceNoun(state.platform)}.</p><button type="button" onClick={onOpenAppsFirewall} className="cloak-btn-secondary">Firewall Rules…</button></div>
          </SectionCard>

          <div id="settings-updates" className="scroll-mt-4 rounded-[10px]"><WindowsUpdates onStateUpdated={onStateUpdated} checkNow={checkUpdates} onCheckStarted={onUpdatesChecked} onOpenSecuritySettings={() => focusSection("settings-connections")} checksAutomatically={state.checkUpdatesAutomatically} updateAvailable={state.updateAvailable} securityProfile={state.securityProfile} offlineSessionEnforced={state.offlineSessionEnforced} platform={state.platform} /></div>
          <div id="settings-regents-account" className="scroll-mt-4 rounded-[10px]"><RegentsAccountCard securityProfile={state.securityProfile} offlineSessionEnforced={state.offlineSessionEnforced} onOpenConnections={() => focusSection("settings-connections")} onAnnounce={onAnnounce} /></div>
          <WalletBackupsCard platform={state.platform} securityProfile={state.securityProfile} credentialsLocked={state.credentialsLocked} onOpenFunds={onOpenFunds} onOpenPrivateFunds={onOpenPrivateFunds} />
          <div id="settings-phone-companion" className="scroll-mt-4 rounded-[10px]"><PhoneCompanionCard platform={state.platform} onAnnounce={onAnnounce} openPairModalSeq={phonePairRequestSeq} /></div>

          <section id="settings-quickbar" aria-labelledby="prefs-heading" className="cloak-card scroll-mt-4 divide-y divide-hairline">
            <div className="space-y-2.5 p-4">
              <div className="flex flex-wrap items-center justify-between gap-4">
                <div className="min-w-0"><h2 id="prefs-heading" className="text-[14px] font-semibold">Quick Bar</h2><p className="mt-0.5 text-[12.5px] text-sec">Ask Cloak from any app, or clean secrets out of pasted text before you share it.</p></div>
                <div className="flex flex-wrap shrink-0 items-center gap-2"><button type="button" onClick={() => void onOpenQuickBar()} className="cloak-btn-secondary">Open</button><button type="button" onClick={() => void onPreviewTripwire()} className="cloak-btn-secondary inline-flex items-center gap-1.5"><ShieldAlert aria-hidden="true" className="h-3.5 w-3.5" />Preview Alert</button></div>
              </div>
              <ShortcutRecorder shortcut={state.quickBarShortcut} refusal={state.quickBarRefusal} />
              {state.platform === "linux" && <div className="flex flex-wrap items-center justify-between gap-2 text-[11.5px] text-muted"><span>On Wayland, bind <code className="font-mono-cloak text-sec">cloak quickbar</code> in your desktop keyboard shortcuts.</span><CopyButton value="cloak quickbar" label="Copy command" size="sm" onAnnounce={onAnnounce} announceMsg="Copied cloak quickbar command" /></div>}
            </div>
            <LaunchAtLogin stamp={state} />
            <div className="px-4 py-3"><ToggleRow title="Save chat history" checked={saveChatHistory} disabled={historyBusy} onChange={onChangeSaveChatHistory} description={`Save new chats on this ${deviceNoun(state.platform)}, encrypted for ${secretAccountLabel(state.platform)}. Blocked turns stay in memory. Turning this off deletes your saved chats.`} /></div>
          </section>

          <SectionCard headingId="local-voice-heading" title="Local Voice" className="p-4 space-y-3">
            <ToggleRow title="Read replies aloud automatically" checked={state.localVoiceAutoSpeak} description={`Reads new answers aloud on this ${deviceNoun(state.platform)}. Dictation and read-aloud work offline.`} onChange={(v) => void onUpdateSettings({ localVoiceAutoSpeak: v }, v ? "New replies will be read aloud" : "New replies won’t be read aloud")} />
            <OfflineVoiceRow useDownloadedVoice={Boolean(state.localUseDownloadedVoice)} onAnnounce={onAnnounce} onStateUpdated={onStateUpdated} />
          </SectionCard>
        </div>
      )}

      {tab === "status" && (
        <div className="space-y-5">
          <SectionCard
            headingId="runtime-status-heading"
            title="Runtime Status"
            subtitle="Tor routes cloud traffic; the local rewriter runs alongside Tor when rewriting is on."
            className="p-5 space-y-3"
          >
            <div className="cloak-subtle divide-y divide-hairline">
              <DaemonStatusRow padded label="Sealed VM" state={phase3Status?.vmState} text={vmText} start="Start Sealed VM" stop="Stop VM" blocked={vmBlocked} busy={daemonAct.isBusy("vm")} hideToggle={state.securityProfile === "localOnly"} onToggle={() => toggleDaemon("vm")} />
              <div className="px-3.5 py-2.5"><KvList rows={[{ label: "Connected Apps door", value: doorStatusLabel, mono: !state.doorPaused && state.door.state === "open", actions: <CopyButton value={doorAddress} label="Copy address" size="sm" onAnnounce={onAnnounce} announceMsg="Copied local server address" /> }, { label: "Memory", value: memory ? (memory.total === null ? "Unknown" : formatBytes(memory.total)) : "Measuring…" }, { label: "Last check", value: lastCheckText(phase3Status?.vmLastCheck ?? null) }]} /></div>
            </div>
          </SectionCard>
          <SectionCard headingId="about-heading" title="Verification & About" className="p-5 space-y-3">
            <KvList className="divide-y divide-hairline [&>*]:py-2.5 [&>*:first-child]:pt-0 [&>*:last-child]:pb-0" rows={[
              { label: "Release", value: `v${appVersion} · ${platformLabel(state.platform)}`, mono: true },
              { label: <div><p className="text-[13.5px] font-medium text-ink">Trust &amp; Proofs</p><p className="text-[12px] text-sec" title="TEE attestation, manifest pins, TLA+ state-machine models, Z3 containment checks & Lean 4 theorems">Proof of what Cloak runs and sends (hardware checks, release verification, and automated safety checks).</p></div>, value: "", actions: <button type="button" className="cloak-btn-primary inline-flex shrink-0 items-center gap-1.5" onClick={() => setModal("trust")}><ShieldCheck aria-hidden="true" className="h-3.5 w-3.5" />Open…</button> },
              { label: <span className="text-[13.5px] font-medium text-ink">Welcome Tour</span>, value: "", actions: <button type="button" className="cloak-btn-secondary" onClick={onOpenTour}>Open Tour…</button> },
              { label: <span className="text-[13.5px] font-medium text-ink">Credits &amp; Licenses</span>, value: "", actions: <button type="button" className="cloak-btn-secondary" onClick={() => setModal("credits")}>Open Credits…</button> },
            ]} />
          </SectionCard>
          {phase3Status && <TechDetailsDisclosure title="Technical Details" rows={[["Tor", phase3Status.torSummary], ["Sealed VM", phase3Status.vmSummary], ...(memory ? [["Memory", memoryDetail(memory)] as [string, string]] : [])]} />}
        </div>
      )}

      {tab === "advanced" && (
        <div className="space-y-5">
          <SectionCard headingId="adv-cover-heading" title="Cover Traffic" className="p-5 space-y-3"><ToggleRow title="Cover traffic" checked={fw.cover} disabled={Boolean(state.paranoidModeEnabled) || state.securityProfile !== "privateCloud"} onChange={(cover) => void onUpdateRule({ cover })} description={state.paranoidModeEnabled ? "Locked on while Paranoid Mode is on. Periodically fetches random public web pages over Tor to blur prompt timing." : state.securityProfile === "anonCloud" ? "Always on under Anonymous Cloud (Tor). Periodically fetches random public web pages over Tor to blur prompt timing." : state.securityProfile === "localOnly" ? "Off under Local PC only." : "Periodically fetches random public web pages over isolated Tor circuits to blur when your real prompts leave this PC."} /></SectionCard>
          <CoverLog onAnnounce={onAnnounce} />
          <SectionCard headingId="adv-models-heading" title="Models & Caching" className="p-5 space-y-3.5">
            <SettingRow label="Free memory" desc="Unloads the local model after idle time to free RAM."><div className="w-[300px] max-w-full"><SegmentedControl<FreeMemory> ariaLabel="Free memory" value={state.freeMemory} onChange={(next) => void onUpdateSettings({ freeMemory: next })} options={FREE_MEMORY_OPTS} /></div></SettingRow>
            <SettingRow bordered id="adv-near-freshness" label="NEAR hardware check" desc="How long NEAR's hardware check stays valid before Cloak checks again.">
              <select id="adv-near-freshness" value={state.proofFreshness} disabled={state.securityProfile !== "privateCloud"} onChange={(e) => void onUpdateSettings({ proofFreshness: e.target.value as ProofFreshness })} className="cloak-input min-w-[150px]">{PROOF_FRESHNESS_OPTS.map(({ value, label }) => <option key={value} value={value}>{label}</option>)}</select>
            </SettingRow>
            <ToggleRow bordered title="Venice Anonymous" description="Adds Venice's Anonymous models, run by third-party providers, next to its Private and secure-hardware models." disabled={state.securityProfile !== "privateCloud"} checked={state.veniceAllTiers} onChange={(veniceAllTiers) => void onUpdateSettings({ veniceAllTiers })} />
            {kvCache && (
              <SettingRow bordered label="Persist encrypted KV cache" desc={`Keep encrypted prompt prefix caches across restarts (${kvCache.mode === "sealed" ? "Encrypted on this PC" : "Session only"} · ${plural(kvCache.entryCount, "prefix", "prefixes")}).`}>
                <div className="flex items-center gap-2">
                  <button type="button" disabled={kvAct.busy} onClick={() => void kvAct.run(async () => { const res = await cloakIpc.shredKvCache(); setKvCache(res.status); onAnnounce(`Shredded ${plural(res.shreddedCount, "KV cache entry", "KV cache entries")}`); })} className="cloak-btn-secondary inline-flex items-center gap-1"><Trash2 aria-hidden="true" className="h-3.5 w-3.5" />{kvAct.busy ? "Shredding…" : "Shred Now"}</button>
                  <Switch label="Persist encrypted KV cache" checked={kvCache.mode === "sealed"} disabled={kvAct.busy} onChange={(p) => void kvAct.run(async () => { setKvCache(await cloakIpc.setKvCachePersistent(p)); onAnnounce(p ? "Prompt cache set to encrypted on this PC" : "Prompt cache set to session only"); })} />
                </div>
              </SettingRow>
            )}
          </SectionCard>
          <SectionCard headingId="adv-port-heading" title="Connected Apps Port" className="p-5 space-y-2">
            <SettingRow id="settings-door-port-input" label="Port" desc={portAct.error ? <span role="alert" className="text-err">{portAct.error}</span> : `The loopback port Connected Apps use. Only apps on this ${deviceNoun(state.platform)} can connect.`}>
              <InlineSaveField buttonLabel="Save" busy={portAct.busy} disabled={portDraft.trim() === String(state.doorPort)} onSubmit={() => void portAct.run()}>
                <input id="settings-door-port-input" type="text" inputMode="numeric" value={portDraft} onChange={(e) => { setPortDraft(e.target.value); portAct.clearError(); }} placeholder="8742" aria-invalid={portAct.error !== null} className="cloak-input font-mono-cloak tabular-nums w-[82px] text-right" />
              </InlineSaveField>
            </SettingRow>
          </SectionCard>
          <StartedCommands onAnnounce={onAnnounce} />
          <SessionLog onAnnounce={onAnnounce} />
          <SectionCard headingId="defaults-heading" title="Defaults" subtitle="Resets preferences, shortcuts, and port. Wallets, keys, chats, and downloaded models stay." actions={<button type="button" className="cloak-btn-secondary shrink-0" onClick={() => setModal("restore")}>Restore Defaults…</button>}><></></SectionCard>
        </div>
      )}

      {tab === "feedback" && <Feedback onAnnounce={onAnnounce} platform={state.platform} />}

      <ConfirmModal open={modal === "restore"} title="Restore Defaults" confirmLabel="Restore" onClose={closeModal} body="Every setting and the port go back to their defaults, and approved folders are forgotten. Your wallets, keys, chats, connected apps, spending limits and downloaded models stay." onConfirm={() => { setModal(null); void onRestoreDefaults(); }} />
      {modal === "credits" && <Suspense fallback={<p role="status">Opening Credits…</p>}><CreditsDialog onClose={closeModal} /></Suspense>}
      {modal === "trust" && <Suspense fallback={<p role="status">Opening Trust &amp; Proofs…</p>}><TrustProofsDialog platform={state.platform} onClose={closeModal} onAnnounce={onAnnounce} /></Suspense>}
    </div>
  );
}

function OfflineVoiceRow({ useDownloadedVoice, onAnnounce, onStateUpdated }: { useDownloadedVoice: boolean; onAnnounce: (msg: string) => void; onStateUpdated: (next: AppStateSnapshot) => void }) {
  const [status, setStatus] = useState<OfflineVoiceStatusDto | null>(null), refresh = useCallback(async () => { try { setStatus(await cloakIpc.getOfflineVoiceStatus()); } catch { /* keep last */ } }, []);
  useEffect(() => { void refresh(); }, [refresh]);
  useTauriEvent(cloakIpc.onVoiceDownloadProgress, setStatus);
  const op = useKeyedAsync();
  const st = status?.state ?? "notDownloaded", downloaded = status?.downloadedBytes ?? 0, total = status?.totalBytes ?? 398_653_248, pct = total > 0 ? Math.min(100, Math.round((downloaded / total) * 100)) : 0;
  const dl = () => void op.run("dl", async () => { try { const snap = await cloakIpc.downloadOfflineVoice(); setStatus(snap); if (snap.state === "installed") { onStateUpdated(await cloakIpc.updateSettings({ localUseDownloadedVoice: true })); onAnnounce("Supertonic 3 offline voice downloaded and verified"); } } catch (err) { await refresh(); throw err; } });
  const runV = (key: string, fn: () => Promise<OfflineVoiceStatusDto>, msg: string, reload = false) => void op.run(key, async () => { setStatus(await fn()); if (reload) onStateUpdated(await cloakIpc.getAppState()); onAnnounce(msg); });
  const statusTone: ["text-ok" | "text-warn" | "text-err" | "text-muted", string] = st === "installed" ? [useDownloadedVoice ? "text-ok" : "text-muted", useDownloadedVoice ? "Active · Verified" : "Installed · Off"] : st === "downloading" ? ["text-warn", `Downloading ${pct}%`] : st === "paused" ? ["text-warn", `Paused (${pct}%)`] : st === "failed" ? ["text-err", "Failed"] : ["text-muted", "Not downloaded"];
  return (
    <div className="space-y-2.5 border-t border-hairline pt-3">
      <ToggleRow title="Use downloaded voice (Supertonic 3)" checked={useDownloadedVoice} disabled={op.isBusy("toggle") || (st !== "installed" && !useDownloadedVoice)} description={`Natural offline voice (~${formatBytes(total)}, local verified model). Downloaded only when you click Download; never sends text off this PC.`} onChange={(enabled) => void op.run("toggle", async () => { onStateUpdated(await cloakIpc.updateSettings({ localUseDownloadedVoice: enabled })); onAnnounce(enabled ? "Switched read-aloud to Supertonic 3 offline voice" : "Switched read-aloud back to built-in system voice"); })} />
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-2" title="44.1 kHz ONNX model, pinned by SHA-256"><span className={`text-[12px] font-medium ${statusTone[0]}`}>{statusTone[1]}</span><span className="tabular-nums text-[11.5px] text-muted">· {st === "downloading" || st === "paused" ? `${formatBytes(downloaded)} / ${formatBytes(total)}` : `Voice F1 · ${formatBytes(total)}`}</span></div>
        <div className="flex flex-wrap items-center gap-2">
          {(st === "notDownloaded" || st === "failed") && <button type="button" disabled={op.isBusy("dl") || op.isBusy("remove")} onClick={dl} className="cloak-btn-secondary">{st === "failed" ? "Retry Download" : `Download ${formatBytes(total)}`}</button>}
          {st === "paused" && (<><button type="button" disabled={op.isBusy("dl") || op.isBusy("cancel")} onClick={dl} className="cloak-btn-primary">Resume</button><button type="button" disabled={op.isBusy("cancel") || op.isBusy("dl")} onClick={() => runV("cancel", () => cloakIpc.cancelOfflineVoiceDownload(), "Cancelled Supertonic 3 download")} className="cloak-btn-secondary">Cancel</button></>)}
          {st === "downloading" && (<><button type="button" disabled={op.isBusy("pause") || op.isBusy("cancel")} onClick={() => runV("pause", () => cloakIpc.pauseOfflineVoiceDownload(), "Paused Supertonic 3 download")} className="cloak-btn-secondary">Pause</button><button type="button" disabled={op.isBusy("cancel") || op.isBusy("pause")} onClick={() => runV("cancel", () => cloakIpc.cancelOfflineVoiceDownload(), "Cancelled Supertonic 3 download")} className="cloak-btn-secondary">Cancel</button></>)}
          {st === "installed" && <button type="button" disabled={op.isBusy("remove") || op.isBusy("dl")} onClick={() => runV("remove", () => cloakIpc.removeOfflineVoice(), "Removed Supertonic 3 offline voice", true)} className="cloak-btn-secondary">Remove</button>}
        </div>
      </div>
      {(st === "downloading" || st === "paused") && <div className="space-y-1"><ProgressBar percent={pct} tone={st === "paused" ? "warn" : "cta"} height="h-1.5" />{status?.currentFile && <p className="font-mono-cloak truncate text-[11px] text-muted" title={status.currentFile}>{status.currentFile}</p>}</div>}
      <StatusNote error={op.error ?? status?.error} />
    </div>
  );
}
