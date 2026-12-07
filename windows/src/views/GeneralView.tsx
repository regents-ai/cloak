import { lazy, Suspense, useCallback, useEffect, useState, type ReactNode } from "react";
import { CheckCircle2, Command, Info, Laptop, ShieldAlert, ShieldCheck, Slash, SlidersHorizontal, X } from "lucide-react";
import WindowsUpdates from "../components/WindowsUpdates";
import CoverLog from "../components/CoverLog";
import SessionLog from "../components/SessionLog";
import StartedCommands from "../components/StartedCommands";
import { Feedback } from "../components/Feedback";
import {
  FIREWALL_PRESET_META, SECURITY_PROFILE_META, type AppSettingsPatch, type AppStateSnapshot, type FirewallPreset,
  type OfflineVoiceStatusDto, type RagFolderDto, type SecurityProfile,
} from "../types/cloak";
import { ConfirmModal, Disclosure, SegmentedControl, StatusPill, Switch } from "../components/Controls";
import { ProgressBar, SubtlePanel } from "../components/primitives";
import { KnowledgeHistoryModal } from "../components/KnowledgeHistoryModal";
import { LocalMemoryModal } from "../components/LocalMemoryModal";
import { PhoneCompanionCard } from "../components/PhoneCompanionCard";
import { ProjectsModal } from "../components/ProjectsModal";
import { RegentsAccountCard } from "../components/RegentsAccountCard";
import { errText } from "../lib/format";
import { useAsyncAction, useTauriEvent } from "../lib/hooks";
import { cloakIpc } from "../lib/ipc";
import type { ShieldedWalletDevStatusDto } from "../types/shieldedWallet";
import { deviceNoun, secretAccountLabel, systemTrayLabel } from "../lib/platform";

const CreditsDialog = lazy(() => import("../components/CreditsDialog"));
const TrustProofsDialog = lazy(() => import("../components/TrustProofsDialog"));

const SHORTCUT_PRESETS = ["Alt+Space", "Ctrl+Shift+K"];
const NAMED_KEYS: Record<string, string> = {
  Space: "Space", Enter: "Enter", Tab: "Tab", Backspace: "Backspace", Delete: "Delete", Insert: "Insert",
  Home: "Home", End: "End", PageUp: "PageUp", PageDown: "PageDown",
  ArrowUp: "Up", ArrowDown: "Down", ArrowLeft: "Left", ArrowRight: "Right", Escape: "Esc",
  Minus: "-", Equal: "=", BracketLeft: "[", BracketRight: "]", Backslash: "\\",
  Semicolon: ";", Quote: "'", Comma: ",", Period: ".", Slash: "/", Backquote: "`",
};

function shortcutFromKey(e: React.KeyboardEvent): string | null {
  if (!(e.ctrlKey || e.altKey) || e.metaKey) return null;
  const key = /^Key([A-Z])$/.exec(e.code)?.[1] ?? /^Digit(\d)$/.exec(e.code)?.[1]
    ?? (/^F([1-9]|1\d|2[0-4])$/.test(e.code) ? e.code : NAMED_KEYS[e.code]);
  return key ? [e.ctrlKey && "Ctrl", e.altKey && "Alt", e.shiftKey && "Shift", key].filter(Boolean).join("+") : null;
}

function ShortcutRecorder({ shortcut, refusal }: { shortcut: string | null; refusal: string | null }) {
  const [stage, setStage] = useState<"idle" | "recording" | "refused">("idle");
  const [failure, setFailure] = useState<string | null>(null);
  const recording = stage !== "idle";

  const choose = async (next: string | null) => {
    setFailure(null);
    try { await cloakIpc.updateSettings({ quickBarShortcut: next }); } catch (err) { setFailure(String(err)); }
  };

  const take = (e: React.KeyboardEvent<HTMLButtonElement>) => {
    if (!recording) return;
    e.preventDefault(); e.stopPropagation();
    if (["Control", "Alt", "Shift", "Meta", "AltGraph"].includes(e.key)) return;
    const next = shortcutFromKey(e);
    if (next) { setStage("idle"); void choose(next); }
    else if (e.code === "Escape") setStage("idle");
    else setStage("refused");
  };

  return (
    <div className="space-y-1.5">
      <div className="flex items-center justify-between gap-3">
        <span className="text-[12.5px] text-sec">Shortcut</span>
        <div className="flex shrink-0 items-center gap-1.5">
          {SHORTCUT_PRESETS.map((preset) => (
            <button key={preset} type="button" disabled={preset === shortcut && !refusal} onClick={() => void choose(preset)} className="cloak-btn-secondary">Use {preset}</button>
          ))}
          <button type="button" aria-label={recording ? "Stop recording" : "Record a new shortcut"}
            onClick={() => setStage(recording ? "idle" : "recording")} onKeyDown={take} onBlur={() => setStage("idle")}
            className={`font-mono-cloak inline-flex min-w-[132px] items-center justify-center gap-1 rounded-[6px] px-2 py-1 text-[11.5px] font-semibold border ${recording ? "bg-hover border-ok" : "bg-subtle border-strong"}`}>
            <Command aria-hidden="true" className="h-3 w-3" />{recording ? "Press Keys…" : (shortcut ?? "Record Shortcut")}
          </button>
          <button type="button" aria-label="Clear Shortcut" title="Clear Shortcut" disabled={shortcut === null || recording}
            onClick={() => void choose(null)} className="inline-flex h-6 w-6 items-center justify-center rounded-full disabled:opacity-0 text-muted">
            <X aria-hidden="true" className="h-3.5 w-3.5" />
          </button>
        </div>
      </div>
      <p role="status" className="min-h-[18px] text-right text-[12px] text-err">{(stage === "refused" ? "Hold Ctrl or Alt with the key." : (failure ?? refusal)) ?? ""}</p>
    </div>
  );
}

function LaunchAtLogin({ stamp }: { stamp: AppStateSnapshot }) {
  const [on, setOn] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  useEffect(() => {
    let cur = true;
    void cloakIpc.getLaunchAtLogin().then((v) => { if (cur) setOn(v); }, () => {});
    return () => { cur = false; };
  }, [stamp]);
  return (
    <div className="space-y-1 p-4 border-t border-hairline">
      <div className="flex items-center justify-between gap-4">
        <div>
          <label htmlFor="launch-login-switch" className="text-[13.5px] font-medium block">Launch at login</label>
          <p className="mt-0.5 text-[12px] text-sec">Opens Cloak in the {systemTrayLabel(stamp.platform)} when you sign in. Local models load on demand, and Tor starts only when you pick a Tor route.</p>
        </div>
        <Switch id="launch-login-switch" label="Launch at login" checked={on}
          onChange={(next) => void cloakIpc.setLaunchAtLogin(next).then((v) => { setOn(v); setRefusal(null); }, (e) => setRefusal(errText(e)))} />
      </div>
      <p role="status" className="min-h-[18px] text-right text-[12px] text-err">{refusal ?? ""}</p>
    </div>
  );
}

function SettingSwitchRow({ id, label, switchLabel, description, checked, disabled = false, bordered = true, onChange }: {
  id: string; label: ReactNode; switchLabel: string; description: ReactNode; checked: boolean; disabled?: boolean; bordered?: boolean; onChange: (next: boolean) => void;
}) {
  return (
    <div className={`flex items-center justify-between gap-4 px-4 py-3 ${bordered ? "border-t border-hairline" : ""}`}>
      <div>
        <label htmlFor={id} className="text-[13.5px] font-medium block">{label}</label>
        <p className="mt-0.5 text-[12px] text-sec">{description}</p>
      </div>
      <Switch id={id} label={switchLabel} checked={checked} disabled={disabled} onChange={onChange} />
    </div>
  );
}

export function GeneralView({
  state, ragFolders, saveChatHistory, historyBusy, onStateUpdated, onUpdateSettings, onChangeSaveChatHistory,
  onSelectProfile, onSelectPreset, onOpenAppsFirewall, onOpenQuickBar, onPreviewTripwire, onOpenTour,
  onRestoreDefaults, onAnnounce, checkUpdates, onUpdatesChecked, trustProofsRequestSeq = 0, shieldedDev, onToggleShieldedDev,
}: {
  state: AppStateSnapshot; ragFolders: RagFolderDto[]; saveChatHistory: boolean; historyBusy: boolean;
  onStateUpdated: (next: AppStateSnapshot) => void; onUpdateSettings: (patch: AppSettingsPatch, msg?: string) => Promise<void>;
  onChangeSaveChatHistory: (v: boolean) => void; onSelectProfile: (profile: SecurityProfile) => Promise<void>;
  onSelectPreset: (preset: FirewallPreset) => Promise<void>; onOpenAppsFirewall: () => void;
  onOpenQuickBar: () => Promise<void>; onPreviewTripwire: () => Promise<void>; onOpenTour: () => void;
  onRestoreDefaults: () => Promise<void>; onAnnounce: (msg: string) => void; checkUpdates: boolean;
  onUpdatesChecked: () => void; trustProofsRequestSeq?: number; shieldedDev?: ShieldedWalletDevStatusDto | null;
  onToggleShieldedDev?: (enabled: boolean) => Promise<void>;
}) {
  const [modal, setModal] = useState<null | "credits" | "memory" | "projects" | "history" | "restore" | "trust">(null);
  const [inspectAdvancedOpen, setInspectAdvancedOpen] = useState(false);
  useEffect(() => { if (trustProofsRequestSeq > 0) setModal("trust"); }, [trustProofsRequestSeq]);
  const closeModal = useCallback(() => setModal(null), []);

  const activeProject = state.projectProfiles.find((p) => p.id === state.activeProjectId) ?? null;
  const profileMeta = SECURITY_PROFILE_META[state.securityProfile];
  const activePreset: FirewallPreset | null = state.firewallLevel === "custom" ? null : state.firewallLevel;
  const presetMeta = activePreset ? FIREWALL_PRESET_META[activePreset] : null;

  return (
    <div className="mx-auto max-w-[820px] space-y-5 pb-8">
      <header className="space-y-1"><h1 className="text-[22px] font-semibold tracking-tight">General</h1></header>

      <section aria-labelledby="rule-1-heading" className="cloak-card p-5 space-y-4">
        <div className="flex items-center justify-between gap-2">
          <h2 id="rule-1-heading" className="text-[15px] font-semibold tracking-tight">Allowed connections</h2>
          <StatusPill tone={state.securityProfile === "localOnly" ? "green" : "neutral"} icon={<Laptop aria-hidden="true" className="h-3 w-3" />}>{profileMeta.title}</StatusPill>
        </div>
        <SegmentedControl<SecurityProfile> ariaLabel="Allowed connections" value={state.securityProfile} onChange={(next) => void onSelectProfile(next)}
          options={[{ value: "localOnly", label: "Local PC only" }, { value: "anonCloud", label: "zkAPI only" }, { value: "privateCloud", label: "Cloud allowed" }]} />
        <p className="text-[13px] leading-relaxed text-sec">{profileMeta.summary}</p>
        <SubtlePanel className="grid gap-3 p-3.5 sm:grid-cols-2">
          <div className="space-y-2">
            <p className="text-[11.5px] font-semibold text-sec">Allowed</p>
            <ul className="space-y-1.5">
              {profileMeta.allowed.map((item) => <li key={item} className="flex items-start gap-2 text-[12.5px]"><CheckCircle2 aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0 text-ok" /><span>{item}</span></li>)}
            </ul>
          </div>
          <div className="space-y-2">
            <p className="text-[11.5px] font-semibold text-sec">{state.securityProfile === "privateCloud" ? "Guardrails" : "Blocked"}</p>
            <ul className="space-y-1.5">
              {profileMeta.blocked.map((item) => (
                <li key={item} className="flex items-start gap-2 text-[12.5px] text-sec">
                  {state.securityProfile === "privateCloud" ? <Info aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0" /> : <Slash aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0" />}
                  <span>{item}</span>
                </li>
              ))}
            </ul>
          </div>
        </SubtlePanel>
      </section>

      <section aria-labelledby="rule-2-heading" className="cloak-card p-5 space-y-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h2 id="rule-2-heading" className="text-[15px] font-semibold tracking-tight">Cloak Firewall</h2>
          <div className="flex items-center gap-2">
            {state.firewallLevel === "custom" ? (
              <>
                <StatusPill tone="amber" icon={<SlidersHorizontal aria-hidden="true" className="h-3 w-3" />}>Custom</StatusPill>
                <button type="button" onClick={() => void onSelectPreset("standard")} className="cloak-btn-secondary">Reset</button>
              </>
            ) : <StatusPill tone="green" icon={<ShieldCheck aria-hidden="true" className="h-3 w-3" />}>{FIREWALL_PRESET_META[state.firewallLevel].title}</StatusPill>}
          </div>
        </div>
        <SegmentedControl<FirewallPreset> ariaLabel="Cloak Firewall preset" value={activePreset} onChange={(next) => void onSelectPreset(next)}
          options={[{ value: "standard", label: "Standard" }, { value: "strict", label: "Strict" }, { value: "paranoid", label: "Paranoid" }]} />
        <p className="text-[13px] leading-relaxed text-sec">{presetMeta ? presetMeta.summary : "Your own mix of rules. Pick a preset, or change single rules in Apps & Firewall."}</p>
        {presetMeta ? (
          <ul className="space-y-1.5 rounded-[8px] bg-subtle border border-hairline p-3.5">
            {presetMeta.bullets.map((b) => <li key={b} className="flex items-start gap-2 text-[12.5px]"><ShieldCheck aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0 text-ok" /><span>{b}</span></li>)}
          </ul>
        ) : state.firewallCustomHighlights.length > 0 && (
          <div className="flex flex-wrap items-center gap-1.5 rounded-[8px] p-3 text-[12px] cloak-tone-warn text-warn">
            <SlidersHorizontal aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />
            <span className="font-medium">{state.firewallCustomHighlights.join(" · ")}</span>
          </div>
        )}
        <div className="flex flex-wrap items-center justify-between gap-3 pt-1">
          <p className="text-[12px] text-muted">Your local files and notes never leave this {deviceNoun(state.platform)}.</p>
          <button type="button" onClick={onOpenAppsFirewall} className="cloak-btn-secondary">Private words, spend cap &amp; rules…</button>
        </div>
      </section>

      <section aria-labelledby="prefs-heading" className="cloak-card divide-y divide-hairline">
        <div className="space-y-2.5 p-4">
          <div className="flex items-center justify-between gap-4">
            <div className="min-w-0">
              <h2 id="prefs-heading" className="text-[14px] font-semibold">Quick Bar</h2>
              <p className="mt-0.5 text-[12.5px] text-sec">Ask Cloak from any app, or clean secrets out of pasted text before you share it.</p>
            </div>
            <div className="flex shrink-0 items-center gap-2">
              <button type="button" onClick={() => void onOpenQuickBar()} className="cloak-btn-secondary">Open</button>
              <button type="button" onClick={() => void onPreviewTripwire()} className="cloak-btn-secondary inline-flex items-center gap-1.5">
                <ShieldAlert aria-hidden="true" className="h-3.5 w-3.5" />Preview Alert
              </button>
            </div>
          </div>
          <ShortcutRecorder shortcut={state.quickBarShortcut} refusal={state.quickBarRefusal} />
          {state.platform === "linux" && (
            <p className="text-[11.5px] text-muted">On Wayland, you can also bind <code className="font-mono-cloak">cloak quickbar</code> in your desktop or compositor keyboard shortcuts.</p>
          )}
        </div>
        <LaunchAtLogin stamp={state} />
        <SettingSwitchRow id="save-history-switch" label="Save chat history" switchLabel="Save chat history"
          description={`Save new chats on this ${deviceNoun(state.platform)}, encrypted for ${secretAccountLabel(state.platform)}. Blocked turns stay in memory. Turning this off deletes your saved chats.`}
          checked={saveChatHistory} disabled={historyBusy} onChange={onChangeSaveChatHistory} />
      </section>

      <section aria-labelledby="local-voice-heading" className="cloak-card">
        <h2 id="local-voice-heading" className="px-4 pt-4 text-[14px] font-semibold">Local Voice</h2>
        <SettingSwitchRow id="local-voice-switch" label="Read replies aloud automatically" switchLabel="Read replies aloud automatically" bordered={false}
          description={`Reads new answers aloud on this ${deviceNoun(state.platform)}. Dictation and read-aloud work offline.`}
          checked={state.localVoiceAutoSpeak} onChange={(v) => void onUpdateSettings({ localVoiceAutoSpeak: v }, v ? "New replies will be read aloud" : "New replies won’t be read aloud")} />
        <OfflineVoiceRow useDownloadedVoice={Boolean(state.localUseDownloadedVoice)} onAnnounce={onAnnounce} onStateUpdated={onStateUpdated} />
      </section>

      <section aria-labelledby="local-context-heading" className="cloak-card">
        <div className="flex flex-wrap items-center justify-between gap-2 px-4 pt-4 pb-3">
          <div>
            <h2 id="local-context-heading" className="text-[14px] font-semibold">Local Context</h2>
            <p className="mt-0.5 text-[12px] text-sec">Shared only with Local AI on this PC. Never sent to cloud providers.</p>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <button type="button" className="cloak-btn-secondary" onClick={() => setModal("memory")}>Edit Memory…</button>
            <button type="button" className="cloak-btn-secondary" onClick={() => setModal("history")}>Version History…</button>
            <button type="button" className="cloak-btn-secondary" onClick={() => setModal("projects")}>Projects…</button>
          </div>
        </div>
        <div className="flex items-center justify-between gap-4 px-4 py-3 border-t border-hairline">
          <div>
            <p className="text-[13.5px] font-medium">Active project</p>
            <p className="mt-0.5 text-[12px] text-sec">
              {activeProject ? `${activeProject.name} (${activeProject.approvedFolders.length || "All"} folder${activeProject.approvedFolders.length === 1 ? "" : "s"})` : "All folders (Default)"}
            </p>
          </div>
          <button type="button" className="cloak-btn-secondary" onClick={() => setModal("projects")}>Switch…</button>
        </div>
        <SettingSwitchRow id="local-memory-switch" label="Local memory (USER.md & MEMORY.md)" switchLabel="Local memory"
          description="Adds your local profile and notes to Local AI turns." checked={state.localUseMemory}
          onChange={(v) => void onUpdateSettings({ localUseMemory: v })} />
        <SettingSwitchRow id="local-ai-profile-switch" label="Portable AI Profile" switchLabel="Portable AI Profile"
          description="Includes approved categories from your Portable AI Profile in Local AI turns (never sent to cloud providers)."
          checked={state.localUseAiProfile ?? true} onChange={(v) => void onUpdateSettings({ localUseAiProfile: v })} />
        <SettingSwitchRow id="hermes-sync-switch" label="Sync with ~/.hermes" switchLabel="Sync with ~/.hermes"
          description="Mirrors USER.md and MEMORY.md with ~/.hermes/memories on this PC." checked={state.localSyncHermesMemory}
          onChange={(v) => void onUpdateSettings({ localSyncHermesMemory: v })} />
        <SettingSwitchRow id="pc-info-switch" label="Share basic PC info" switchLabel="Share basic PC info"
          description="Gives Local AI the time, this PC's model, chip, memory, Windows version and free disk space. Never usernames, serials or network addresses."
          checked={state.localShareMachineInfo} onChange={(v) => void onUpdateSettings({ localShareMachineInfo: v })} />
      </section>

      <PhoneCompanionCard platform={state.platform} onAnnounce={onAnnounce} />
      <RegentsAccountCard securityProfile={state.securityProfile} onAnnounce={onAnnounce} />
      <WindowsUpdates checkNow={checkUpdates} onCheckStarted={onUpdatesChecked} checksAutomatically={state.checkUpdatesAutomatically}
        updateAvailable={state.updateAvailable} platform={state.platform} />

      {shieldedDev?.devToggleAvailable && onToggleShieldedDev && (
        <section aria-labelledby="dev-preview-heading" className="cloak-card">
          <div className="flex items-center justify-between gap-4 px-4 py-4">
            <div>
              <h2 id="dev-preview-heading" className="text-[14px] font-semibold">Developer preview</h2>
              <label htmlFor="shielded-wallet-dev-switch" className="mt-1 text-[13.5px] font-medium block">Shielded Wallet (CLOAK_SHIELDED_WALLET_DEV)</label>
              <p className="mt-0.5 text-[12px] text-sec">Developer-gated RAILGUN shielded wallet powered by the local <code className="font-mono-cloak">cloak-wallet</code> engine. Hidden in standard release builds.</p>
            </div>
            <Switch id="shielded-wallet-dev-switch" label="Enable Shielded Wallet dev preview" checked={shieldedDev.enabled} onChange={(next) => void onToggleShieldedDev(next)} />
          </div>
        </section>
      )}

      <Disclosure title="Inspect & Advanced" subtitle="Trust & Proofs (19 TLA+ models), Cover Log, Commands, Session Log, Feedback & Defaults"
        open={inspectAdvancedOpen} onToggle={() => setInspectAdvancedOpen((v) => !v)}>
        <section aria-labelledby="about-heading" className="cloak-card">
          <h2 id="about-heading" className="px-4 pt-4 text-[14px] font-semibold">Verification &amp; About</h2>
          {[
            { title: "Trust & Proofs", desc: "Proof of what Cloak runs and sends (TEE attestation, manifest pins, 19 TLA+ & Z3 formal proofs).", btn: "Open…", onClick: () => setModal("trust") },
            { title: "Welcome Tour", desc: null, btn: "Open Tour…", onClick: onOpenTour },
            { title: "Credits & Licenses", desc: null, btn: "Open Credits…", onClick: () => setModal("credits") },
          ].map((row, idx) => (
            <div key={row.title} className={`flex items-center justify-between gap-4 px-4 py-3 ${idx > 0 ? "border-t border-hairline" : ""}`}>
              <div><p className="text-[13.5px] font-medium">{row.title}</p>{row.desc && <p className="mt-0.5 text-[12px] text-sec">{row.desc}</p>}</div>
              <button type="button" className="cloak-btn-secondary" onClick={row.onClick}>{row.btn}</button>
            </div>
          ))}
        </section>
        <Feedback onAnnounce={onAnnounce} platform={state.platform} />
        <CoverLog onAnnounce={onAnnounce} />
        <StartedCommands onAnnounce={onAnnounce} />
        <SessionLog onAnnounce={onAnnounce} />
        <section aria-labelledby="defaults-heading" className="cloak-card">
          <div className="flex items-center justify-between gap-4 p-4">
            <h2 id="defaults-heading" className="text-[14px] font-semibold">Defaults</h2>
            <button type="button" className="cloak-btn-secondary" onClick={() => setModal("restore")}>Restore Defaults…</button>
          </div>
        </section>
      </Disclosure>

      <ConfirmModal open={modal === "restore"} title="Restore Defaults" confirmLabel="Restore" onClose={closeModal}
        body="Every setting and the port go back to their defaults, and approved folders are forgotten. Your wallets, keys, chats, connected apps, spending limits and downloaded models stay."
        onConfirm={() => { setModal(null); void onRestoreDefaults(); }} />

      {modal === "credits" && <Suspense fallback={<p role="status">Opening Credits…</p>}><CreditsDialog onClose={closeModal} /></Suspense>}
      <LocalMemoryModal open={modal === "memory"} onAnnounce={onAnnounce} onClose={closeModal} />
      <KnowledgeHistoryModal open={modal === "history"} onClose={closeModal} onRestored={() => onAnnounce("Restored local knowledge snapshot.")} />
      <ProjectsModal open={modal === "projects"} state={state} ragFolders={ragFolders} onStateUpdated={onStateUpdated} onAnnounce={onAnnounce} onClose={closeModal} />
      {modal === "trust" && <Suspense fallback={<p role="status">Opening Trust &amp; Proofs…</p>}><TrustProofsDialog onClose={closeModal} onAnnounce={onAnnounce} /></Suspense>}
    </div>
  );
}

const formatVoiceMb = (bytes: number) => `${(bytes / 1_000_000).toFixed(1)} MB`;

function OfflineVoiceRow({ useDownloadedVoice, onAnnounce, onStateUpdated }: {
  useDownloadedVoice: boolean; onAnnounce: (msg: string) => void; onStateUpdated: (next: AppStateSnapshot) => void;
}) {
  const [status, setStatus] = useState<OfflineVoiceStatusDto | null>(null);
  const refresh = useCallback(async () => { try { setStatus(await cloakIpc.getOfflineVoiceStatus()); } catch { /* keep last known */ } }, []);
  useEffect(() => { void refresh(); }, [refresh]);
  useTauriEvent(cloakIpc.onVoiceDownloadProgress, setStatus);

  const act = useAsyncAction(async (fn: () => Promise<void>) => fn());
  const state = status?.state ?? "notDownloaded";
  const downloaded = status?.downloadedBytes ?? 0;
  const total = status?.totalBytes ?? 398_653_248;
  const pct = total > 0 ? Math.min(100, Math.round((downloaded / total) * 100)) : 0;

  const handleDownload = () => void act.run(async () => {
    try {
      const snap = await cloakIpc.downloadOfflineVoice();
      setStatus(snap);
      if (snap.state === "installed") {
        onStateUpdated(await cloakIpc.updateSettings({ localUseDownloadedVoice: true }));
        onAnnounce("Supertonic 3 offline voice downloaded and verified");
      }
    } catch (err) { await refresh(); throw err; }
  });

  const runVoice = (fn: () => Promise<OfflineVoiceStatusDto>, msg: string, reloadState = false) =>
    void act.run(async () => { setStatus(await fn()); if (reloadState) onStateUpdated(await cloakIpc.getAppState()); onAnnounce(msg); });

  return (
    <div className="px-4 pb-4 pt-3 space-y-2.5 border-t border-hairline">
      <div className="flex items-start justify-between gap-4">
        <div className="min-w-0 flex-1">
          <label htmlFor="supertonic-voice-switch" className="text-[13.5px] font-medium block">Use downloaded neural voice (Supertonic 3)</label>
          <p className="mt-0.5 text-[12px] text-sec">Natural offline 44.1 kHz voice (~{formatVoiceMb(total)} ONNX, pinned by SHA-256). Downloaded only when you click Download; never sends text off this PC.</p>
        </div>
        <Switch id="supertonic-voice-switch" label="Use downloaded neural voice (Supertonic 3)"
          checked={useDownloadedVoice} disabled={state !== "installed" && !useDownloadedVoice}
          onChange={(enabled) => void act.run(async () => {
            onStateUpdated(await cloakIpc.updateSettings({ localUseDownloadedVoice: enabled }));
            onAnnounce(enabled ? "Switched read-aloud to Supertonic 3 offline voice" : "Switched read-aloud back to built-in system voice");
          })} />
      </div>

      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-2">
          {state === "installed" ? <StatusPill tone={useDownloadedVoice ? "green" : "neutral"}>{useDownloadedVoice ? "Active · Verified" : "Installed · Off"}</StatusPill>
            : state === "downloading" ? <StatusPill tone="amber">Downloading {pct}%</StatusPill>
            : state === "paused" ? <StatusPill tone="amber">Paused ({pct}%)</StatusPill>
            : state === "failed" ? <StatusPill tone="red">Failed</StatusPill>
            : <StatusPill tone="neutral">Not downloaded</StatusPill>}
          <span className="tabular-nums text-[11.5px] text-muted">
            {state === "downloading" || state === "paused" ? `${formatVoiceMb(downloaded)} / ${formatVoiceMb(total)}` : `Voice F1 · ${formatVoiceMb(total)}`}
          </span>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          {(state === "notDownloaded" || state === "failed") && (
            <button type="button" disabled={act.busy} onClick={handleDownload} className="cloak-btn-secondary">
              {state === "failed" ? "Retry Download" : `Download ${formatVoiceMb(total)}`}
            </button>
          )}
          {state === "paused" && (
            <>
              <button type="button" disabled={act.busy} onClick={handleDownload} className="cloak-btn-primary">Resume</button>
              <button type="button" disabled={act.busy} onClick={() => runVoice(() => cloakIpc.cancelOfflineVoiceDownload(), "Cancelled Supertonic 3 download")} className="cloak-btn-secondary">Cancel</button>
            </>
          )}
          {state === "downloading" && (
            <>
              <button type="button" onClick={() => runVoice(() => cloakIpc.pauseOfflineVoiceDownload(), "Paused Supertonic 3 download")} className="cloak-btn-secondary">Pause</button>
              <button type="button" onClick={() => runVoice(() => cloakIpc.cancelOfflineVoiceDownload(), "Cancelled Supertonic 3 download")} className="cloak-btn-secondary">Cancel</button>
            </>
          )}
          {state === "installed" && (
            <button type="button" disabled={act.busy} onClick={() => runVoice(() => cloakIpc.removeOfflineVoice(), "Removed Supertonic 3 offline voice", true)} className="cloak-btn-secondary">Remove</button>
          )}
        </div>
      </div>

      {(state === "downloading" || state === "paused") && (
        <div className="space-y-1">
          <ProgressBar percent={pct} tone={state === "paused" ? "warn" : "cta"} height="h-1.5" />
          {status?.currentFile && <p className="font-mono-cloak text-[11px] text-muted">{status.currentFile}</p>}
        </div>
      )}
      {(act.error || status?.error) && <p role="alert" className="text-[12px] text-err">{act.error ?? status?.error}</p>}
    </div>
  );
}
