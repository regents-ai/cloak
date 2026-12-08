import { lazy, Suspense, useCallback, useEffect, useState, type ReactNode } from "react";
import { CheckCircle2, Command, Info, Laptop, Play, ShieldAlert, ShieldCheck, Slash, SlidersHorizontal, Square, Trash2, X } from "lucide-react";
import WindowsUpdates from "../components/WindowsUpdates";
import { CoverLog, SessionLog, StartedCommands } from "../components/DiagnosticsLogs";
import { Feedback } from "../components/Feedback";
import {
  FIREWALL_PRESET_META, SECURITY_PROFILE_META, type AppSettingsPatch, type AppStateSnapshot,
  type EncryptedKvCacheStatusDto, type FirewallPreset, type FirewallRulePatch, type FreeMemory,
  type MemoryDto, type OfflineVoiceStatusDto, type Phase3RuntimeStatusDto, type ProofFreshness,
  type SecurityProfile, type StartupCheck,
} from "../types/cloak";
import { ConfirmModal, Disclosure, SegmentedControl, StatusPill, Switch } from "../components/Controls";
import { ProgressBar, SectionCard, SubtlePanel, ToggleRow } from "../components/primitives";
import { PhoneCompanionCard } from "../components/PhoneCompanionCard";
import { RegentsAccountCard } from "../components/RegentsAccountCard";
import { errText } from "../lib/format";
import { useAsyncAction, useTauriEvent } from "../lib/hooks";
import { cloakIpc, plural } from "../lib/ipc";
import { SETTINGS_TABS, type SettingsTab } from "../lib/navigation";
import { deviceNoun, platformLabel, secretAccountLabel, systemTrayLabel } from "../lib/platform";

const CreditsDialog = lazy(() => import("../components/CreditsDialog"));
const TrustProofsDialog = lazy(() => import("../components/TrustProofsDialog"));
const SHORTCUT_PRESETS = ["Alt+Space", "Ctrl+Shift+K"];
const FREE_MEMORY_OPTIONS: Array<{ value: FreeMemory; label: string }> = [
  { value: "twoMinutes", label: "2 min" }, { value: "fiveMinutes", label: "5 min" },
  { value: "fifteenMinutes", label: "15 min" }, { value: "oneHour", label: "1 hour" }, { value: "never", label: "Never" },
];
const PROOF_FRESHNESS: Array<{ value: ProofFreshness; label: string }> = [
  { value: "everyMessage", label: "Every message" }, { value: "tenMinutes", label: "10 minutes" }, { value: "oneHour", label: "1 hour" },
];
const NAMED_KEYS: Record<string, string> = { Space: "Space", Enter: "Enter", Tab: "Tab", Backspace: "Backspace", Delete: "Delete", Insert: "Insert", Home: "Home", End: "End", PageUp: "PageUp", PageDown: "PageDown", ArrowUp: "Up", ArrowDown: "Down", ArrowLeft: "Left", ArrowRight: "Right", Escape: "Esc", Minus: "-", Equal: "=", BracketLeft: "[", BracketRight: "]", Backslash: "\\", Semicolon: ";", Quote: "'", Comma: ",", Period: ".", Slash: "/", Backquote: "`" };

const memoryText = (bytes: number) => {
  const u = bytes < 1024 ** 2 ? 0 : bytes < 1024 ** 3 ? 1 : 2;
  return `${(bytes / 1024 ** (u + 1)).toLocaleString(undefined, { maximumFractionDigits: u })} ${["KB", "MB", "GB"][u]}`;
};
const memoryDetail = (m: MemoryDto) =>
  `${m.parts.map((p) => `${p.name} ${p.bytes === null ? "cannot be read" : memoryText(p.bytes)}`).join(", ")}; ${m.total === null ? "no total, as a part cannot be read" : `${memoryText(m.total)} in all`}`;
const lastCheckText = (c: StartupCheck | null) =>
  !c ? "Not yet" : `${c.passed ? "Passed" : "Failed"} at ${new Date(c.at).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" })}`;

function shortcutFromKey(e: React.KeyboardEvent): string | null {
  if (!(e.ctrlKey || e.altKey) || e.metaKey) return null;
  const key = /^Key([A-Z])$/.exec(e.code)?.[1] ?? /^Digit(\d)$/.exec(e.code)?.[1] ?? (/^F([1-9]|1\d|2[0-4])$/.test(e.code) ? e.code : NAMED_KEYS[e.code]);
  return key ? [e.ctrlKey && "Ctrl", e.altKey && "Alt", e.shiftKey && "Shift", key].filter(Boolean).join("+") : null;
}

function ShortcutRecorder({ shortcut, refusal }: { shortcut: string | null; refusal: string | null }) {
  const [stage, setStage] = useState<"idle" | "recording" | "refused">("idle"), [failure, setFailure] = useState<string | null>(null), recording = stage !== "idle";
  const choose = async (next: string | null) => { setFailure(null); try { await cloakIpc.updateSettings({ quickBarShortcut: next }); } catch (err) { setFailure(String(err)); } };
  const take = (e: React.KeyboardEvent<HTMLButtonElement>) => {
    if (!recording) return; e.preventDefault(); e.stopPropagation();
    if (["Control", "Alt", "Shift", "Meta", "AltGraph"].includes(e.key)) return;
    const next = shortcutFromKey(e);
    if (next) { setStage("idle"); void choose(next); } else if (e.code === "Escape") setStage("idle"); else setStage("refused");
  };
  return (
    <div className="space-y-1.5">
      <div className="flex items-center justify-between gap-3">
        <span className="text-[12.5px] text-sec">Shortcut</span>
        <div className="flex shrink-0 items-center gap-1.5">
          {SHORTCUT_PRESETS.map((p) => <button key={p} type="button" disabled={p === shortcut && !refusal} onClick={() => void choose(p)} className="cloak-btn-secondary">Use {p}</button>)}
          <button type="button" aria-label={recording ? "Stop recording" : "Record a new shortcut"} onClick={() => setStage(recording ? "idle" : "recording")} onKeyDown={take} onBlur={() => setStage("idle")}
            className={`font-mono-cloak inline-flex min-w-[132px] items-center justify-center gap-1 rounded-[6px] px-2 py-1 text-[11.5px] font-semibold border ${recording ? "bg-hover border-ok" : "bg-subtle border-strong"}`}>
            <Command aria-hidden="true" className="h-3 w-3" />{recording ? "Press Keys…" : (shortcut ?? "Record Shortcut")}
          </button>
          <button type="button" aria-label="Clear Shortcut" title="Clear Shortcut" disabled={shortcut === null || recording} onClick={() => void choose(null)} className="inline-flex h-6 w-6 items-center justify-center rounded-full disabled:opacity-0 text-muted"><X aria-hidden="true" className="h-3.5 w-3.5" /></button>
        </div>
      </div>
      <p role="status" className="min-h-[18px] text-right text-[12px] text-err">{(stage === "refused" ? "Hold Ctrl or Alt with the key." : (failure ?? refusal)) ?? ""}</p>
    </div>
  );
}

function LaunchAtLogin({ stamp }: { stamp: AppStateSnapshot }) {
  const [on, setOn] = useState(false), [refusal, setRefusal] = useState<string | null>(null);
  useEffect(() => { let cur = true; void cloakIpc.getLaunchAtLogin().then((v) => { if (cur) setOn(v); }, () => {}); return () => { cur = false; }; }, [stamp]);
  return (
    <div className="space-y-1 p-4 border-t border-hairline">
      <div className="flex items-center justify-between gap-4">
        <div><label htmlFor="launch-login-switch" className="text-[13.5px] font-medium block">Launch at login</label><p className="mt-0.5 text-[12px] text-sec">Opens Cloak in the {systemTrayLabel(stamp.platform)} when you sign in. Local models load on demand, and Tor starts only when you pick a Tor route.</p></div>
        <Switch id="launch-login-switch" label="Launch at login" checked={on} onChange={(next) => void cloakIpc.setLaunchAtLogin(next).then((v) => { setOn(v); setRefusal(null); }, (e) => setRefusal(errText(e)))} />
      </div>
      <p role="status" className="min-h-[18px] text-right text-[12px] text-err">{refusal ?? ""}</p>
    </div>
  );
}

const SettingSwitchRow = ({ id, label, switchLabel, description, checked, disabled = false, bordered = true, onChange }: { id: string; label: ReactNode; switchLabel: string; description: ReactNode; checked: boolean; disabled?: boolean; bordered?: boolean; onChange: (next: boolean) => void }) => (
  <div className={`flex items-center justify-between gap-4 px-4 py-3 ${bordered ? "border-t border-hairline" : ""}`}>
    <div><label htmlFor={id} className="text-[13.5px] font-medium block">{label}</label><p className="mt-0.5 text-[12px] text-sec">{description}</p></div>
    <Switch id={id} label={switchLabel} checked={checked} disabled={disabled} onChange={onChange} />
  </div>
);

export function GeneralView({
  state, phase3Status, requestedTab, saveChatHistory, historyBusy, onStateUpdated, onPhase3StatusUpdated,
  onUpdateSettings, onUpdateRule, onChangeSaveChatHistory, onSelectProfile, onSelectPreset,
  onOpenAppsFirewall, onOpenQuickBar, onPreviewTripwire, onOpenTour, onRestoreDefaults, onAnnounce,
  checkUpdates, onUpdatesChecked, trustProofsRequestSeq = 0, phonePairRequestSeq = 0,
}: {
  state: AppStateSnapshot; phase3Status: Phase3RuntimeStatusDto | null;
  requestedTab?: { tab: SettingsTab; seq: number } | null;
  saveChatHistory: boolean; historyBusy: boolean;
  onStateUpdated: (next: AppStateSnapshot) => void;
  onPhase3StatusUpdated: (next: Phase3RuntimeStatusDto) => void;
  onUpdateSettings: (patch: AppSettingsPatch, msg?: string) => Promise<void>;
  onUpdateRule: (patch: FirewallRulePatch) => Promise<void>;
  onChangeSaveChatHistory: (v: boolean) => void; onSelectProfile: (profile: SecurityProfile) => Promise<void>;
  onSelectPreset: (preset: FirewallPreset) => Promise<void>; onOpenAppsFirewall: () => void;
  onOpenQuickBar: () => Promise<void>; onPreviewTripwire: () => Promise<void>; onOpenTour: () => void;
  onRestoreDefaults: () => Promise<void>; onAnnounce: (msg: string) => void; checkUpdates: boolean;
  onUpdatesChecked: () => void; trustProofsRequestSeq?: number; phonePairRequestSeq?: number;
}) {
  const [tab, setTab] = useState<SettingsTab>(requestedTab?.tab ?? "preferences");
  useEffect(() => { if (requestedTab) setTab(requestedTab.tab); }, [requestedTab]);
  const [modal, setModal] = useState<null | "credits" | "restore" | "trust">(null);
  const [technicalOpen, setTechnicalOpen] = useState(false);
  const [memory, setMemory] = useState<MemoryDto | null>(null);
  const [daemonBusy, setDaemonBusy] = useState<{ tor?: boolean; vm?: boolean }>({});
  const [kvCache, setKvCache] = useState<EncryptedKvCacheStatusDto | null>(null);
  const [kvBusy, setKvBusy] = useState(false);
  const [portDraft, setPortDraft] = useState(String(state.doorPort));
  const [portProblem, setPortProblem] = useState<string | null>(null);

  useEffect(() => { setPortDraft(String(state.doorPort)); setPortProblem(null); }, [state.doorPort]);
  useEffect(() => { if (trustProofsRequestSeq > 0) { setTab("status"); setModal("trust"); } }, [trustProofsRequestSeq]);
  useEffect(() => { if (phonePairRequestSeq > 0) setTab("preferences"); }, [phonePairRequestSeq]);
  useEffect(() => { if (checkUpdates) setTab("preferences"); }, [checkUpdates]);

  useEffect(() => {
    if (tab !== "status") return;
    let live = true, timer: number | undefined;
    const read = () => {
      cloakIpc.readMemory().then((m) => { if (live) setMemory(m); }, () => {})
        .finally(() => { if (live) timer = window.setTimeout(read, 3000); });
    };
    read();
    return () => { live = false; window.clearTimeout(timer); };
  }, [tab]);

  useEffect(() => {
    if (tab !== "advanced") return;
    let live = true;
    void cloakIpc.getKvCacheStatus().then((st) => { if (live) setKvCache(st); }, () => {});
    return () => { live = false; };
  }, [tab]);

  const closeModal = useCallback(() => setModal(null), []);
  const profileMeta = SECURITY_PROFILE_META[state.securityProfile];
  const activePreset: FirewallPreset | null = state.firewallLevel === "custom" ? null : state.firewallLevel;
  const presetMeta = activePreset ? FIREWALL_PRESET_META[activePreset] : null;
  const fw = state.firewallSnapshot;

  const handleToggleDaemon = async (kind: "tor" | "vm") => {
    const running = kind === "tor" ? phase3Status?.torState === "running" : phase3Status?.vmState === "running";
    setDaemonBusy((p) => ({ ...p, [kind]: true }));
    try {
      const next = kind === "tor" ? (running ? await cloakIpc.stopTorDaemon() : await cloakIpc.startTorDaemon()) : (running ? await cloakIpc.stopZkapiVm() : await cloakIpc.startZkapiVm());
      onPhase3StatusUpdated(next);
      onAnnounce(running ? (kind === "tor" ? "Tor stopped" : "Sealed VM stopped") : (kind === "tor" ? next.torSummary : next.vmSummary));
    } catch (err) { onAnnounce(errText(err)); } finally { setDaemonBusy((p) => ({ ...p, [kind]: false })); }
  };

  const handleShredKv = async () => {
    setKvBusy(true);
    try { const res = await cloakIpc.shredKvCache(); setKvCache(res.status); onAnnounce(`Shredded ${plural(res.shreddedCount, "KV cache entry", "KV cache entries")}`); }
    catch (err) { onAnnounce(errText(err)); } finally { setKvBusy(false); }
  };
  const handleToggleKvPersist = async (persistent: boolean) => {
    setKvBusy(true);
    try { setKvCache(await cloakIpc.setKvCachePersistent(persistent)); onAnnounce(persistent ? "KV prefix cache switched to OS-sealed persistent mode" : "KV prefix cache switched to ephemeral mode"); }
    catch (err) { onAnnounce(errText(err)); } finally { setKvBusy(false); }
  };
  const savePort = async () => {
    const text = portDraft.trim();
    if (text === String(state.doorPort)) return;
    const port = /^\d+$/.test(text) ? Number(text) : NaN;
    if (!(port >= 1024 && port <= 65535)) return setPortProblem("Use a number from 1024 to 65535.");
    try { onStateUpdated(await cloakIpc.setDoorPort(port)); onAnnounce(`Port ${port} saved. Connect your apps again.`); }
    catch (err) { setPortProblem(errText(err)); }
  };

  return (
    <div className="mx-auto max-w-[820px] space-y-5 pb-8">
      <header className="space-y-3">
        <h1 className="text-[22px] font-semibold tracking-tight">Settings</h1>
        <div className="max-w-[540px]">
          <SegmentedControl<SettingsTab>
            ariaLabel="Settings section"
            value={tab}
            onChange={setTab}
            options={SETTINGS_TABS.map((t) => ({ value: t.id, label: t.label }))}
          />
        </div>
      </header>

      {tab === "preferences" && (
        <div className="space-y-5">
          <section aria-labelledby="rule-1-heading" className="cloak-card p-5 space-y-4">
            <div className="flex items-center justify-between gap-2"><h2 id="rule-1-heading" className="text-[15px] font-semibold tracking-tight">Allowed connections</h2><StatusPill tone={state.securityProfile === "localOnly" ? "green" : "neutral"} icon={<Laptop aria-hidden="true" className="h-3 w-3" />}>{profileMeta.title}</StatusPill></div>
            <SegmentedControl<SecurityProfile> ariaLabel="Allowed connections" value={state.securityProfile} onChange={(next) => void onSelectProfile(next)} options={[{ value: "localOnly", label: "Local PC only" }, { value: "anonCloud", label: "zkAPI only" }, { value: "privateCloud", label: "Cloud allowed" }]} />
            <p className="text-[13px] leading-relaxed text-sec">{profileMeta.summary}</p>
            <SubtlePanel className="grid gap-3 p-3.5 sm:grid-cols-2">
              <div className="space-y-2"><p className="text-[11.5px] font-semibold text-sec">Allowed</p><ul className="space-y-1.5">{profileMeta.allowed.map((item) => <li key={item} className="flex items-start gap-2 text-[12.5px]"><CheckCircle2 aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0 text-ok" /><span>{item}</span></li>)}</ul></div>
              <div className="space-y-2"><p className="text-[11.5px] font-semibold text-sec">{state.securityProfile === "privateCloud" ? "Guardrails" : "Blocked"}</p><ul className="space-y-1.5">{profileMeta.blocked.map((item) => <li key={item} className="flex items-start gap-2 text-[12.5px] text-sec">{state.securityProfile === "privateCloud" ? <Info aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0" /> : <Slash aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0" />}<span>{item}</span></li>)}</ul></div>
            </SubtlePanel>
          </section>

          <section aria-labelledby="rule-2-heading" className="cloak-card p-5 space-y-4">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <h2 id="rule-2-heading" className="text-[15px] font-semibold tracking-tight">Cloak Firewall</h2>
              <div className="flex items-center gap-2">
                {state.firewallLevel === "custom" ? (<><StatusPill tone="amber" icon={<SlidersHorizontal aria-hidden="true" className="h-3 w-3" />}>Custom</StatusPill><button type="button" onClick={() => void onSelectPreset("standard")} className="cloak-btn-secondary">Reset</button></>) : <StatusPill tone="green" icon={<ShieldCheck aria-hidden="true" className="h-3 w-3" />}>{FIREWALL_PRESET_META[state.firewallLevel].title}</StatusPill>}
              </div>
            </div>
            <SegmentedControl<FirewallPreset> ariaLabel="Cloak Firewall preset" value={activePreset} onChange={(next) => void onSelectPreset(next)} options={[{ value: "standard", label: "Standard" }, { value: "strict", label: "Strict" }, { value: "paranoid", label: "Paranoid" }]} />
            <p className="text-[13px] leading-relaxed text-sec">{presetMeta ? presetMeta.summary : "Your own mix of rules. Pick a preset, or change single rules in Connected Apps."}</p>
            {presetMeta ? <ul className="space-y-1.5 rounded-[8px] bg-subtle border border-hairline p-3.5">{presetMeta.bullets.map((b) => <li key={b} className="flex items-start gap-2 text-[12.5px]"><ShieldCheck aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0 text-ok" /><span>{b}</span></li>)}</ul>
              : state.firewallCustomHighlights.length > 0 && <div className="flex flex-wrap items-center gap-1.5 rounded-[8px] p-3 text-[12px] cloak-tone-warn text-warn"><SlidersHorizontal aria-hidden="true" className="h-3.5 w-3.5 shrink-0" /><span className="font-medium">{state.firewallCustomHighlights.join(" · ")}</span></div>}
            <div className="flex flex-wrap items-center justify-between gap-3 pt-1"><p className="text-[12px] text-muted">Your local files and notes never leave this {deviceNoun(state.platform)}.</p><button type="button" onClick={onOpenAppsFirewall} className="cloak-btn-secondary">Firewall Rules…</button></div>
          </section>

          <RegentsAccountCard securityProfile={state.securityProfile} onAnnounce={onAnnounce} />
          <PhoneCompanionCard platform={state.platform} onAnnounce={onAnnounce} openPairModalSeq={phonePairRequestSeq} />

          <section aria-labelledby="prefs-heading" className="cloak-card divide-y divide-hairline">
            <div className="space-y-2.5 p-4">
              <div className="flex items-center justify-between gap-4">
                <div className="min-w-0"><h2 id="prefs-heading" className="text-[14px] font-semibold">Quick Bar</h2><p className="mt-0.5 text-[12.5px] text-sec">Ask Cloak from any app, or clean secrets out of pasted text before you share it.</p></div>
                <div className="flex shrink-0 items-center gap-2"><button type="button" onClick={() => void onOpenQuickBar()} className="cloak-btn-secondary">Open</button><button type="button" onClick={() => void onPreviewTripwire()} className="cloak-btn-secondary inline-flex items-center gap-1.5"><ShieldAlert aria-hidden="true" className="h-3.5 w-3.5" />Preview Alert</button></div>
              </div>
              <ShortcutRecorder shortcut={state.quickBarShortcut} refusal={state.quickBarRefusal} />
              {state.platform === "linux" && <p className="text-[11.5px] text-muted">On Wayland, you can also bind <code className="font-mono-cloak">cloak quickbar</code> in your desktop or compositor keyboard shortcuts.</p>}
            </div>
            <LaunchAtLogin stamp={state} />
            <SettingSwitchRow id="save-history-switch" label="Save chat history" switchLabel="Save chat history" description={`Save new chats on this ${deviceNoun(state.platform)}, encrypted for ${secretAccountLabel(state.platform)}. Blocked turns stay in memory. Turning this off deletes your saved chats.`} checked={saveChatHistory} disabled={historyBusy} onChange={onChangeSaveChatHistory} />
          </section>

          <section aria-labelledby="local-voice-heading" className="cloak-card">
            <h2 id="local-voice-heading" className="px-4 pt-4 text-[14px] font-semibold">Local Voice</h2>
            <SettingSwitchRow id="local-voice-switch" label="Read replies aloud automatically" switchLabel="Read replies aloud automatically" bordered={false} description={`Reads new answers aloud on this ${deviceNoun(state.platform)}. Dictation and read-aloud work offline.`} checked={state.localVoiceAutoSpeak} onChange={(v) => void onUpdateSettings({ localVoiceAutoSpeak: v }, v ? "New replies will be read aloud" : "New replies won’t be read aloud")} />
            <OfflineVoiceRow useDownloadedVoice={Boolean(state.localUseDownloadedVoice)} onAnnounce={onAnnounce} onStateUpdated={onStateUpdated} />
          </section>

          <WindowsUpdates checkNow={checkUpdates} onCheckStarted={onUpdatesChecked} onOpenSecuritySettings={() => document.getElementById("rule-1-heading")?.scrollIntoView({ behavior: "smooth", block: "start" })} checksAutomatically={state.checkUpdatesAutomatically} updateAvailable={state.updateAvailable} securityProfile={state.securityProfile} platform={state.platform} />
        </div>
      )}

      {tab === "status" && (
        <div className="space-y-5">
          <SectionCard headingId="runtime-status-heading" title="Runtime Status" subtitle="Tor and the local rewriter start automatically when you send a Tor chat." className="p-5 space-y-3">
            <div className="cloak-subtle divide-y divide-hairline">
              <div className="flex flex-wrap items-center justify-between gap-3 px-3.5 py-2.5">
                <div className="flex items-center gap-2"><span className="text-[13px] font-medium">Tor</span><StatusPill tone={phase3Status?.torState === "running" ? "green" : phase3Status?.torState === "error" ? "red" : "neutral"}>{phase3Status?.torState === "running" ? "Connected" : phase3Status?.torState === "bootstrapping" ? `Connecting ${phase3Status.torBootstrapPercent}%` : "Stopped"}</StatusPill></div>
                {state.securityProfile !== "localOnly" && (
                  <button type="button" disabled={Boolean(daemonBusy.tor)} onClick={() => void handleToggleDaemon("tor")} className="cloak-btn-secondary inline-flex items-center gap-1.5">
                    {phase3Status?.torState === "running" ? <><Square aria-hidden="true" className="h-3 w-3" />{daemonBusy.tor ? "Stopping…" : "Stop Tor"}</> : <><Play aria-hidden="true" className="h-3 w-3" />{daemonBusy.tor ? "Starting…" : "Start Tor"}</>}
                  </button>
                )}
              </div>
              <div className="flex flex-wrap items-center justify-between gap-3 px-3.5 py-2.5">
                <div className="flex items-center gap-2"><span className="text-[13px] font-medium">Sealed VM</span><StatusPill tone={phase3Status?.vmState === "running" ? "green" : phase3Status?.vmState === "error" ? "red" : "neutral"}>{phase3Status?.vmState === "running" ? "Running" : "Stopped"}</StatusPill></div>
                {state.securityProfile !== "localOnly" && (
                  <button type="button" disabled={Boolean(daemonBusy.vm) || (phase3Status?.vmState !== "running" && !phase3Status?.hypervPreflight?.ready)} onClick={() => void handleToggleDaemon("vm")} className="cloak-btn-secondary inline-flex items-center gap-1.5">
                    {phase3Status?.vmState === "running" ? <><Square aria-hidden="true" className="h-3 w-3" />{daemonBusy.vm ? "Stopping…" : "Stop VM"}</> : <><Play aria-hidden="true" className="h-3 w-3" />{daemonBusy.vm ? "Starting…" : "Start Sealed VM"}</>}
                  </button>
                )}
              </div>
              <div className="flex items-center justify-between gap-3 px-3.5 py-2.5 text-[13px]">
                <span className="text-sec">Connected Apps door</span>
                <span className="font-mono-cloak tabular-nums">{state.doorPaused ? "Paused" : state.door.state === "open" ? `127.0.0.1:${state.doorPort}` : state.door.state}</span>
              </div>
              <div className="flex items-center justify-between gap-3 px-3.5 py-2.5 text-[13px]">
                <span className="text-sec">Memory</span>
                <span className="tabular-nums font-medium">{memory ? (memory.total === null ? "Unknown" : memoryText(memory.total)) : "Measuring…"}</span>
              </div>
              <div className="flex items-center justify-between gap-3 px-3.5 py-2.5 text-[13px]">
                <span className="text-sec">Last check</span>
                <span className="tabular-nums">{lastCheckText(phase3Status?.vmLastCheck ?? null)}</span>
              </div>
            </div>
          </SectionCard>

          <section aria-labelledby="about-heading" className="cloak-card">
            <h2 id="about-heading" className="px-4 pt-4 text-[14px] font-semibold">Verification &amp; About</h2>
            <div className="flex items-center justify-between gap-4 px-4 py-3 text-[13px]"><span className="text-sec">Release</span><span className="font-mono-cloak tabular-nums">v0.9.4 · {platformLabel(state.platform)}</span></div>
            <div className="flex items-center justify-between gap-4 px-4 py-3 border-t border-hairline">
              <div><p className="text-[13.5px] font-medium">Trust &amp; Proofs</p><p className="mt-0.5 text-[12px] text-sec">Proof of what Cloak runs and sends (TEE attestation, manifest pins, 23 TLA+ &amp; Z3 formal proofs).</p></div>
              <button type="button" className="cloak-btn-primary inline-flex shrink-0 items-center gap-1.5" onClick={() => setModal("trust")}><ShieldCheck aria-hidden="true" className="h-3.5 w-3.5" />Open…</button>
            </div>
            <div className="flex items-center justify-between gap-4 px-4 py-3 border-t border-hairline">
              <p className="text-[13.5px] font-medium">Welcome Tour</p>
              <button type="button" className="cloak-btn-secondary" onClick={onOpenTour}>Open Tour…</button>
            </div>
            <div className="flex items-center justify-between gap-4 px-4 py-3 border-t border-hairline">
              <p className="text-[13.5px] font-medium">Credits &amp; Licenses</p>
              <button type="button" className="cloak-btn-secondary" onClick={() => setModal("credits")}>Open Credits…</button>
            </div>
          </section>

          {phase3Status && (
            <Disclosure title="Technical Details" open={technicalOpen} onToggle={() => setTechnicalOpen((v) => !v)}>
              <div className="space-y-1 font-mono-cloak text-[11.5px] text-muted select-text break-words">
                <p>Tor: {phase3Status.torSummary}</p>
                <p>Sealed VM: {phase3Status.vmSummary}</p>
                {memory && <p>Memory: {memoryDetail(memory)}</p>}
              </div>
            </Disclosure>
          )}
        </div>
      )}

      {tab === "advanced" && (
        <div className="space-y-5">
          <SectionCard headingId="adv-cover-heading" title="Cover Traffic" className="p-5 space-y-3">
            <ToggleRow
              title="Cover traffic"
              description={state.securityProfile === "anonCloud" ? "Always on under zkAPI only. Periodically fetches random public web pages over Tor to blur prompt timing." : state.securityProfile === "localOnly" ? "Off under Local PC only." : "Periodically fetches random public web pages over isolated Tor circuits to blur when your real prompts leave this PC."}
              checked={fw.cover}
              disabled={state.securityProfile !== "privateCloud"}
              onChange={(cover) => void onUpdateRule({ cover })}
            />
          </SectionCard>
          <CoverLog onAnnounce={onAnnounce} />

          <SectionCard headingId="adv-models-heading" title="Models &amp; Caching" className="p-5 space-y-3.5">
            <div className="flex flex-wrap items-center justify-between gap-3">
              <div><p className="text-[13px] font-medium">Free memory</p><p className="text-[12px] text-sec">Unloads the local model after idle time to free RAM.</p></div>
              <div className="w-[300px] max-w-full">
                <SegmentedControl<FreeMemory> ariaLabel="Free memory" value={state.freeMemory} onChange={(next) => void onUpdateSettings({ freeMemory: next })} options={FREE_MEMORY_OPTIONS} />
              </div>
            </div>
            <div className="flex flex-wrap items-center justify-between gap-3 border-t border-hairline pt-3">
              <div><label htmlFor="adv-near-freshness" className="text-[13px] font-medium block">NEAR hardware check</label><p className="text-[12px] text-sec">How long NEAR&apos;s hardware check stays valid before Cloak checks again.</p></div>
              <select id="adv-near-freshness" value={state.proofFreshness} disabled={state.securityProfile !== "privateCloud"} onChange={(e) => void onUpdateSettings({ proofFreshness: e.target.value as ProofFreshness })} className="cloak-input min-w-[150px]">{PROOF_FRESHNESS.map(({ value, label }) => <option key={value} value={value}>{label}</option>)}</select>
            </div>
            <ToggleRow bordered title="Venice Anonymous" description="Adds Venice's Anonymous models, run by third-party providers, next to its Private and secure-hardware models." disabled={state.securityProfile !== "privateCloud"} checked={state.veniceAllTiers} onChange={(veniceAllTiers) => void onUpdateSettings({ veniceAllTiers })} />
            {kvCache && (
              <div className="border-t border-hairline pt-3 space-y-2.5">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="min-w-0">
                    <p className="text-[13px] font-medium">Persist encrypted KV cache</p>
                    <p className="text-[12px] text-sec">Keep AEAD-encrypted prompt prefix caches across restarts ({kvCache.mode === "sealed" ? "OS-sealed persistent" : "ephemeral session key"} · {plural(kvCache.entryCount, "prefix", "prefixes")}).</p>
                  </div>
                  <div className="flex items-center gap-2">
                    <button type="button" disabled={kvBusy} onClick={() => void handleShredKv()} className="cloak-btn-secondary inline-flex items-center gap-1"><Trash2 aria-hidden="true" className="h-3.5 w-3.5" />{kvBusy ? "Shredding…" : "Shred Now"}</button>
                    <Switch label="Persist encrypted KV cache" checked={kvCache.mode === "sealed"} disabled={kvBusy} onChange={(on) => void handleToggleKvPersist(on)} />
                  </div>
                </div>
              </div>
            )}
          </SectionCard>

          <SectionCard headingId="adv-port-heading" title="Connected Apps Port" className="p-5 space-y-2">
            <div className="flex flex-wrap items-center justify-between gap-3">
              <div className="min-w-0">
                <label htmlFor="settings-door-port-input" className="text-[13px] font-medium block">Port</label>
                {portProblem ? <p role="alert" className="text-[12px] text-err">{portProblem}</p> : <p className="text-[12px] text-sec">The loopback port Connected Apps use. Only apps on this {deviceNoun(state.platform)} can connect.</p>}
              </div>
              <div className="flex items-center gap-1.5">
                <input id="settings-door-port-input" type="text" inputMode="numeric" value={portDraft} onChange={(e) => { setPortDraft(e.target.value); setPortProblem(null); }} onKeyDown={(e) => { if (e.key === "Enter") void savePort(); }} placeholder="8742" aria-invalid={portProblem !== null} className="cloak-input font-mono-cloak tabular-nums w-[82px] text-right" />
                <button type="button" disabled={portDraft.trim() === String(state.doorPort)} onClick={() => void savePort()} className="cloak-btn-secondary">Save</button>
              </div>
            </div>
          </SectionCard>

          <StartedCommands onAnnounce={onAnnounce} />
          <SessionLog onAnnounce={onAnnounce} />

          <section aria-labelledby="defaults-heading" className="cloak-card">
            <div className="flex items-center justify-between gap-4 p-4">
              <div><h2 id="defaults-heading" className="text-[14px] font-semibold">Defaults</h2><p className="text-[12px] text-sec">Resets preferences, shortcuts, and port. Wallets, keys, chats, and downloaded models stay.</p></div>
              <button type="button" className="cloak-btn-secondary shrink-0" onClick={() => setModal("restore")}>Restore Defaults…</button>
            </div>
          </section>
        </div>
      )}

      {tab === "feedback" && <Feedback onAnnounce={onAnnounce} platform={state.platform} />}

      <ConfirmModal open={modal === "restore"} title="Restore Defaults" confirmLabel="Restore" onClose={closeModal} body="Every setting and the port go back to their defaults, and approved folders are forgotten. Your wallets, keys, chats, connected apps, spending limits and downloaded models stay." onConfirm={() => { setModal(null); void onRestoreDefaults(); }} />
      {modal === "credits" && <Suspense fallback={<p role="status">Opening Credits…</p>}><CreditsDialog onClose={closeModal} /></Suspense>}
      {modal === "trust" && <Suspense fallback={<p role="status">Opening Trust &amp; Proofs…</p>}><TrustProofsDialog platform={state.platform} onClose={closeModal} onAnnounce={onAnnounce} /></Suspense>}
    </div>
  );
}

const formatVoiceMb = (bytes: number) => `${(bytes / 1_000_000).toFixed(1)} MB`;
function OfflineVoiceRow({ useDownloadedVoice, onAnnounce, onStateUpdated }: { useDownloadedVoice: boolean; onAnnounce: (msg: string) => void; onStateUpdated: (next: AppStateSnapshot) => void }) {
  const [status, setStatus] = useState<OfflineVoiceStatusDto | null>(null);
  const refresh = useCallback(async () => { try { setStatus(await cloakIpc.getOfflineVoiceStatus()); } catch { /* keep last */ } }, []);
  useEffect(() => { void refresh(); }, [refresh]);
  useTauriEvent(cloakIpc.onVoiceDownloadProgress, setStatus);
  const act = useAsyncAction(async (fn: () => Promise<void>) => fn());
  const state = status?.state ?? "notDownloaded", downloaded = status?.downloadedBytes ?? 0, total = status?.totalBytes ?? 398_653_248, pct = total > 0 ? Math.min(100, Math.round((downloaded / total) * 100)) : 0;
  const handleDownload = () => void act.run(async () => {
    try { const snap = await cloakIpc.downloadOfflineVoice(); setStatus(snap); if (snap.state === "installed") { onStateUpdated(await cloakIpc.updateSettings({ localUseDownloadedVoice: true })); onAnnounce("Supertonic 3 offline voice downloaded and verified"); } }
    catch (err) { await refresh(); throw err; }
  });
  const runVoice = (fn: () => Promise<OfflineVoiceStatusDto>, msg: string, reloadState = false) => void act.run(async () => { setStatus(await fn()); if (reloadState) onStateUpdated(await cloakIpc.getAppState()); onAnnounce(msg); });
  return (
    <div className="px-4 pb-4 pt-3 space-y-2.5 border-t border-hairline">
      <div className="flex items-start justify-between gap-4">
        <div className="min-w-0 flex-1"><label htmlFor="supertonic-voice-switch" className="text-[13.5px] font-medium block">Use downloaded neural voice (Supertonic 3)</label><p className="mt-0.5 text-[12px] text-sec">Natural offline 44.1 kHz voice (~{formatVoiceMb(total)} ONNX, pinned by SHA-256). Downloaded only when you click Download; never sends text off this PC.</p></div>
        <Switch id="supertonic-voice-switch" label="Use downloaded neural voice (Supertonic 3)" checked={useDownloadedVoice} disabled={state !== "installed" && !useDownloadedVoice} onChange={(enabled) => void act.run(async () => { onStateUpdated(await cloakIpc.updateSettings({ localUseDownloadedVoice: enabled })); onAnnounce(enabled ? "Switched read-aloud to Supertonic 3 offline voice" : "Switched read-aloud back to built-in system voice"); })} />
      </div>
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-2">
          {state === "installed" ? <StatusPill tone={useDownloadedVoice ? "green" : "neutral"}>{useDownloadedVoice ? "Active · Verified" : "Installed · Off"}</StatusPill>
            : state === "downloading" ? <StatusPill tone="amber">Downloading {pct}%</StatusPill> : state === "paused" ? <StatusPill tone="amber">Paused ({pct}%)</StatusPill>
            : state === "failed" ? <StatusPill tone="red">Failed</StatusPill> : <StatusPill tone="neutral">Not downloaded</StatusPill>}
          <span className="tabular-nums text-[11.5px] text-muted">{state === "downloading" || state === "paused" ? `${formatVoiceMb(downloaded)} / ${formatVoiceMb(total)}` : `Voice F1 · ${formatVoiceMb(total)}`}</span>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          {(state === "notDownloaded" || state === "failed") && <button type="button" disabled={act.busy} onClick={handleDownload} className="cloak-btn-secondary">{state === "failed" ? "Retry Download" : `Download ${formatVoiceMb(total)}`}</button>}
          {state === "paused" && (<><button type="button" disabled={act.busy} onClick={handleDownload} className="cloak-btn-primary">Resume</button><button type="button" disabled={act.busy} onClick={() => runVoice(() => cloakIpc.cancelOfflineVoiceDownload(), "Cancelled Supertonic 3 download")} className="cloak-btn-secondary">Cancel</button></>)}
          {state === "downloading" && (<><button type="button" onClick={() => runVoice(() => cloakIpc.pauseOfflineVoiceDownload(), "Paused Supertonic 3 download")} className="cloak-btn-secondary">Pause</button><button type="button" onClick={() => runVoice(() => cloakIpc.cancelOfflineVoiceDownload(), "Cancelled Supertonic 3 download")} className="cloak-btn-secondary">Cancel</button></>)}
          {state === "installed" && <button type="button" disabled={act.busy} onClick={() => runVoice(() => cloakIpc.removeOfflineVoice(), "Removed Supertonic 3 offline voice", true)} className="cloak-btn-secondary">Remove</button>}
        </div>
      </div>
      {(state === "downloading" || state === "paused") && <div className="space-y-1"><ProgressBar percent={pct} tone={state === "paused" ? "warn" : "cta"} height="h-1.5" />{status?.currentFile && <p className="font-mono-cloak text-[11px] text-muted">{status.currentFile}</p>}</div>}
      {(act.error || status?.error) && <p role="alert" className="text-[12px] text-err">{act.error ?? status?.error}</p>}
    </div>
  );
}
