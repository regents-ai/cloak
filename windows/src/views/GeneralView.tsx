import { lazy, Suspense, useCallback, useState } from "react";
import WindowsUpdates from "../components/WindowsUpdates";
import { Feedback } from "../components/Feedback";
import {
  CheckCircle2,
  Command,
  Info,
  Laptop,
  ShieldAlert,
  ShieldCheck,
  Slash,
  SlidersHorizontal,
  X,
} from "lucide-react";
import {
  FIREWALL_PRESET_META,
  SECURITY_PROFILE_META,
  type AppStateSnapshot,
  type FirewallPreset,
  type SecurityProfile,
} from "../types/cloak";
import { Modal, SegmentedControl, StatusPill, Switch } from "../components/Controls";
import { cloakIpc } from "../lib/ipc";
import {
  deviceNoun,
  secretAccountLabel,
  systemTrayLabel,
} from "../lib/platform";

const CreditsDialog = lazy(() => import("../components/CreditsDialog"));

/** The Mac's ⌥Space and ⌘⇧K, as Windows writes them. */
const SHORTCUT_PRESETS = ["Alt+Space", "Ctrl+Shift+K"];

const NAMED_KEYS: Record<string, string> = {
  Space: "Space",
  Enter: "Enter",
  Tab: "Tab",
  Backspace: "Backspace",
  Delete: "Delete",
  Insert: "Insert",
  Home: "Home",
  End: "End",
  PageUp: "PageUp",
  PageDown: "PageDown",
  ArrowUp: "Up",
  ArrowDown: "Down",
  ArrowLeft: "Left",
  ArrowRight: "Right",
  Escape: "Esc",
  Minus: "-",
  Equal: "=",
  BracketLeft: "[",
  BracketRight: "]",
  Backslash: "\\",
  Semicolon: ";",
  Quote: "'",
  Comma: ",",
  Period: ".",
  Slash: "/",
  Backquote: "`",
};

/** The shortcut a key press makes, as "Ctrl+Shift+K"; null without Ctrl or Alt, or for a key
 * a shortcut can't end with. */
function shortcutFromKey(e: React.KeyboardEvent): string | null {
  if (!(e.ctrlKey || e.altKey) || e.metaKey) return null;
  const key =
    /^Key([A-Z])$/.exec(e.code)?.[1] ??
    /^Digit(\d)$/.exec(e.code)?.[1] ??
    (/^F([1-9]|1\d|2[0-4])$/.test(e.code) ? e.code : NAMED_KEYS[e.code]);
  if (!key) return null;
  return [e.ctrlKey && "Ctrl", e.altKey && "Alt", e.shiftKey && "Shift", key]
    .filter(Boolean)
    .join("+");
}

/** The shortcut, or Record Shortcut. Pressed, it records: the next keys typed into it are the
 * shortcut. Escape, a second press or the keyboard going elsewhere stops it with nothing changed.
 * Keys without Ctrl or Alt are refused, with the words why (the Mac's `ShortcutRecorder`). */
function ShortcutRecorder({
  shortcut,
  refusal,
}: {
  shortcut: string | null;
  refusal: string | null;
}) {
  const [stage, setStage] = useState<"idle" | "recording" | "refused">("idle");
  const [failure, setFailure] = useState<string | null>(null);
  const recording = stage !== "idle";

  const choose = async (next: string | null) => {
    setFailure(null);
    try {
      await cloakIpc.setQuickBarShortcut(next);
    } catch (err) {
      setFailure(String(err));
    }
  };

  const take = (e: React.KeyboardEvent<HTMLButtonElement>) => {
    if (!recording) return;
    e.preventDefault();
    e.stopPropagation();
    if (["Control", "Alt", "Shift", "Meta", "AltGraph"].includes(e.key)) return;
    const next = shortcutFromKey(e);
    if (next) {
      setStage("idle");
      void choose(next);
    } else if (e.code === "Escape") {
      setStage("idle");
    } else {
      setStage("refused");
    }
  };

  const words = stage === "refused" ? "Hold Ctrl or Alt with the key." : (failure ?? refusal);

  return (
    <div className="space-y-1.5">
      <div className="flex items-center justify-between gap-3">
        <span className="text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
          Shortcut
        </span>
        <div className="flex shrink-0 items-center gap-1.5">
          {SHORTCUT_PRESETS.map((preset) => (
            <button
              key={preset}
              type="button"
              disabled={preset === shortcut && !refusal}
              onClick={() => void choose(preset)}
              className="cloak-btn-secondary"
            >
              Use {preset}
            </button>
          ))}
          <button
            type="button"
            aria-label={recording ? "Stop recording" : "Record a new shortcut"}
            onClick={() => setStage(recording ? "idle" : "recording")}
            onKeyDown={take}
            onBlur={() => setStage("idle")}
            className="font-mono-cloak inline-flex min-w-[132px] items-center justify-center gap-1 rounded-[6px] px-2 py-1 text-[11.5px] font-semibold"
            style={{
              background: recording ? "var(--bg-hover)" : "var(--bg-card-subtle)",
              border: `1px solid ${recording ? "var(--status-green)" : "var(--border-strong)"}`,
            }}
          >
            <Command aria-hidden="true" className="h-3 w-3" />
            {recording ? "Press Keys…" : (shortcut ?? "Record Shortcut")}
          </button>
          <button
            type="button"
            aria-label="Clear Shortcut"
            title="Clear Shortcut"
            disabled={shortcut === null || recording}
            onClick={() => void choose(null)}
            className="inline-flex h-6 w-6 items-center justify-center rounded-full disabled:opacity-0"
            style={{ color: "var(--text-muted)" }}
          >
            <X aria-hidden="true" className="h-3.5 w-3.5" />
          </button>
        </div>
      </div>
      {/* One line kept for the words, so they never move what is below. */}
      <p role="status" className="min-h-[18px] text-right text-[12px]" style={{ color: "var(--status-red)" }}>
        {words ?? ""}
      </p>
    </div>
  );
}

interface GeneralViewProps {
  state: AppStateSnapshot;
  launchAtLogin: boolean;
  saveChatHistory: boolean;
  historyBusy: boolean;
  onChangeLaunchAtLogin: (v: boolean) => void;
  onChangeSaveChatHistory: (v: boolean) => void;
  onChangeLocalVoiceAutoSpeak: (v: boolean) => void;
  onSelectProfile: (profile: SecurityProfile) => Promise<void>;
  onSelectPreset: (preset: FirewallPreset) => Promise<void>;
  onOpenAppsFirewall: () => void;
  onOpenQuickBar: () => Promise<void>;
  onPreviewTripwire: () => Promise<void>;
  onOpenTour: () => void;
  onRestoreDefaults: () => Promise<void>;
  onAnnounce: (msg: string) => void;
  /** The tray's Check for Updates… asked for a check. */
  checkUpdates: boolean;
  onUpdatesChecked: () => void;
}

export function GeneralView({
  state,
  launchAtLogin,
  saveChatHistory,
  historyBusy,
  onChangeLaunchAtLogin,
  onChangeSaveChatHistory,
  onChangeLocalVoiceAutoSpeak,
  onSelectProfile,
  onSelectPreset,
  onOpenAppsFirewall,
  onOpenQuickBar,
  onPreviewTripwire,
  onOpenTour,
  onRestoreDefaults,
  onAnnounce,
  checkUpdates,
  onUpdatesChecked,
}: GeneralViewProps) {
  const [creditsOpen, setCreditsOpen] = useState(false);
  const closeCredits = useCallback(() => setCreditsOpen(false), []);
  const [restoring, setRestoring] = useState(false);
  const closeRestore = useCallback(() => setRestoring(false), []);
  const restore = async () => {
    setRestoring(false);
    await onRestoreDefaults();
  };
  const profileMeta = SECURITY_PROFILE_META[state.securityProfile];
  const activePreset: FirewallPreset | null =
    state.firewallLevel === "custom" ? null : state.firewallLevel;
  const presetMeta = activePreset ? FIREWALL_PRESET_META[activePreset] : null;

  return (
    <div className="mx-auto max-w-[820px] space-y-5 pb-8">
      <header className="space-y-1">
        <h1 className="text-[22px] font-semibold tracking-tight">General</h1>
      </header>

      {/* Rule 1: Allowed connections */}
      <section aria-labelledby="rule-1-heading" className="cloak-card p-5 space-y-4">
        <div className="flex items-center justify-between gap-2">
          <div>
            <h2 id="rule-1-heading" className="text-[15px] font-semibold tracking-tight">
              Allowed connections
            </h2>
          </div>
          <StatusPill
            tone={state.securityProfile === "localOnly" ? "green" : "neutral"}
            icon={<Laptop aria-hidden="true" className="h-3 w-3" />}
          >
            {profileMeta.title}
          </StatusPill>
        </div>

        <SegmentedControl<SecurityProfile>
          ariaLabel="Allowed connections"
          value={state.securityProfile}
          onChange={(next) => {
            void onSelectProfile(next);
          }}
          options={[
            { value: "localOnly", label: "Local PC only" },
            { value: "anonCloud", label: "zkAPI only" },
            { value: "privateCloud", label: "Cloud allowed" },
          ]}
        />

        <p className="text-[13px] leading-relaxed" style={{ color: "var(--text-secondary)" }}>
          {profileMeta.summary}
        </p>

        <div
          className="grid gap-3 rounded-[8px] p-3.5 sm:grid-cols-2"
          style={{
            background: "var(--bg-card-subtle)",
            border: "1px solid var(--border-hairline)",
          }}
        >
          <div className="space-y-2">
            <p className="text-[11.5px] font-semibold" style={{ color: "var(--text-secondary)" }}>
              Allowed
            </p>
            <ul className="space-y-1.5">
              {profileMeta.allowed.map((item) => (
                <li key={item} className="flex items-start gap-2 text-[12.5px]">
                  <CheckCircle2
                    aria-hidden="true"
                    className="mt-0.5 h-3.5 w-3.5 shrink-0"
                    style={{ color: "var(--status-green)" }}
                  />
                  <span>{item}</span>
                </li>
              ))}
            </ul>
          </div>

          <div className="space-y-2">
            <p className="text-[11.5px] font-semibold" style={{ color: "var(--text-secondary)" }}>
              {state.securityProfile === "privateCloud" ? "Guardrails" : "Blocked"}
            </p>
            <ul className="space-y-1.5">
              {profileMeta.blocked.map((item) => (
                <li
                  key={item}
                  className="flex items-start gap-2 text-[12.5px]"
                  style={{ color: "var(--text-secondary)" }}
                >
                  {state.securityProfile === "privateCloud" ? (
                    <Info aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0" />
                  ) : (
                    <Slash aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0" />
                  )}
                  <span>{item}</span>
                </li>
              ))}
            </ul>
          </div>
        </div>
      </section>

      {/* Rule 2: Cloak Firewall */}
      <section aria-labelledby="rule-2-heading" className="cloak-card p-5 space-y-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <h2 id="rule-2-heading" className="text-[15px] font-semibold tracking-tight">
              Cloak Firewall
            </h2>
          </div>

          <div className="flex items-center gap-2">
            {state.firewallLevel === "custom" ? (
              <>
                <StatusPill
                  tone="amber"
                  icon={<SlidersHorizontal aria-hidden="true" className="h-3 w-3" />}
                >
                  Custom
                </StatusPill>
                <button
                  type="button"
                  onClick={() => void onSelectPreset("standard")}
                  className="cloak-btn-secondary"
                >
                  Reset
                </button>
              </>
            ) : (
              <StatusPill
                tone="green"
                icon={<ShieldCheck aria-hidden="true" className="h-3 w-3" />}
              >
                {FIREWALL_PRESET_META[state.firewallLevel].title}
              </StatusPill>
            )}
          </div>
        </div>

        <SegmentedControl<FirewallPreset>
          ariaLabel="Cloak Firewall preset"
          value={activePreset}
          onChange={(next) => {
            void onSelectPreset(next);
          }}
          options={[
            { value: "standard", label: "Standard" },
            { value: "strict", label: "Strict" },
            { value: "paranoid", label: "Paranoid" },
          ]}
        />

        <p className="text-[13px] leading-relaxed" style={{ color: "var(--text-secondary)" }}>
          {presetMeta
            ? presetMeta.summary
            : "Custom mix of firewall rules — pick a preset above or review individual toggles in Apps & Firewall."}
        </p>

        {presetMeta ? (
          <ul
            className="space-y-1.5 rounded-[8px] p-3.5"
            style={{
              background: "var(--bg-card-subtle)",
              border: "1px solid var(--border-hairline)",
            }}
          >
            {presetMeta.bullets.map((bullet) => (
              <li key={bullet} className="flex items-start gap-2 text-[12.5px]">
                <ShieldCheck
                  aria-hidden="true"
                  className="mt-0.5 h-3.5 w-3.5 shrink-0"
                  style={{ color: "var(--status-green)" }}
                />
                <span>{bullet}</span>
              </li>
            ))}
          </ul>
        ) : (
          state.firewallCustomHighlights.length > 0 && (
            <div
              className="flex flex-wrap items-center gap-1.5 rounded-[8px] p-3 text-[12px]"
              style={{
                background: "var(--status-amber-bg)",
                border: "1px solid var(--status-amber-border)",
                color: "var(--status-amber)",
              }}
            >
              <SlidersHorizontal aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />
              <span className="font-medium">
                {state.firewallCustomHighlights.join(" · ")}
              </span>
            </div>
          )
        )}

        <div className="flex flex-wrap items-center justify-between gap-3 pt-1">
          <p className="text-[12px]" style={{ color: "var(--text-muted)" }}>
            Your local files and notes never leave this {deviceNoun(state.platform)}.
          </p>
          <button
            type="button"
            onClick={onOpenAppsFirewall}
            className="cloak-btn-secondary"
          >
            Private words, spend cap &amp; rules…
          </button>
        </div>
      </section>

      {/* Windows Preferences & Quick Bar */}
      <section aria-labelledby="prefs-heading" className="cloak-card divide-y" style={{ borderColor: "var(--border-hairline)" }}>
        <div className="space-y-2.5 p-4">
          <div className="flex items-center justify-between gap-4">
            <div className="min-w-0">
              <h2 id="prefs-heading" className="text-[14px] font-semibold">
                Quick Bar
              </h2>
              <p className="mt-0.5 text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
                Ask Cloak from any app, or clean secrets out of pasted text before you share it.
              </p>
            </div>
            <div className="flex shrink-0 items-center gap-2">
              <button
                type="button"
                onClick={() => void onOpenQuickBar()}
                className="cloak-btn-secondary"
              >
                Open
              </button>
              <button
                type="button"
                onClick={() => void onPreviewTripwire()}
                className="cloak-btn-secondary inline-flex items-center gap-1.5"
              >
                <ShieldAlert aria-hidden="true" className="h-3.5 w-3.5" />
                Preview Alert
              </button>
            </div>
          </div>
          <ShortcutRecorder shortcut={state.quickBarShortcut} refusal={state.quickBarRefusal} />
          {state.platform === "linux" && (
            <p className="text-[11.5px]" style={{ color: "var(--text-muted)" }}>
              On Wayland, you can also bind <code className="font-mono-cloak">cloak quickbar</code> in your desktop or compositor keyboard shortcuts.
            </p>
          )}
        </div>

        <div
          className="flex items-center justify-between gap-4 p-4"
          style={{ borderTop: "1px solid var(--border-hairline)" }}
        >
          <div>
            <label htmlFor="launch-login-switch" className="text-[13.5px] font-medium block">
              Launch at login
            </label>
            <p className="mt-0.5 text-[12px]" style={{ color: "var(--text-secondary)" }}>
              Starts Regents Cloak in the {systemTrayLabel(state.platform)}. Local models load on demand, and Tor starts only when a Tor route is active.
            </p>
          </div>
          <Switch
            id="launch-login-switch"
            label="Launch at login"
            checked={launchAtLogin}
            onChange={onChangeLaunchAtLogin}
          />
        </div>

        <div
          className="flex items-center justify-between gap-4 p-4"
          style={{ borderTop: "1px solid var(--border-hairline)" }}
        >
          <div>
            <label htmlFor="save-history-switch" className="text-[13.5px] font-medium block">
              Save chat history
            </label>
            <p className="mt-0.5 text-[12px]" style={{ color: "var(--text-secondary)" }}>
              Save new chats on this {deviceNoun(state.platform)}, encrypted for {secretAccountLabel(state.platform)}. Blocked turns stay in memory. Turning this off deletes your saved chats.
            </p>
          </div>
          <Switch
            id="save-history-switch"
            disabled={historyBusy}
            label="Save chat history"
            checked={saveChatHistory}
            onChange={onChangeSaveChatHistory}
          />
        </div>
      </section>

      <section aria-labelledby="local-voice-heading" className="cloak-card">
        <h2 id="local-voice-heading" className="px-4 pt-4 text-[14px] font-semibold">
          Local Voice
        </h2>
        <div className="flex items-center justify-between gap-4 px-4 pb-4 pt-3">
          <div>
            <label htmlFor="local-voice-switch" className="text-[13.5px] font-medium block">
              Read replies aloud automatically
            </label>
            <p className="mt-0.5 text-[12px]" style={{ color: "var(--text-secondary)" }}>
              Reads new answers aloud on this {deviceNoun(state.platform)}. Dictation and read-aloud work offline.
            </p>
          </div>
          <Switch
            id="local-voice-switch"
            label="Read replies aloud automatically"
            checked={state.localVoiceAutoSpeak}
            onChange={onChangeLocalVoiceAutoSpeak}
          />
        </div>
      </section>
      <WindowsUpdates
        checkNow={checkUpdates}
        onCheckStarted={onUpdatesChecked}
        checksAutomatically={state.checkUpdatesAutomatically}
        updateAvailable={state.updateAvailable}
        platform={state.platform}
      />

      <section aria-labelledby="about-heading" className="cloak-card">
        <h2 id="about-heading" className="px-4 pt-4 text-[14px] font-semibold">
          About
        </h2>
        <div className="flex items-center justify-between gap-4 px-4 pb-3 pt-3">
          <p className="text-[13.5px] font-medium">Welcome Tour</p>
          <button type="button" className="cloak-btn-secondary" onClick={onOpenTour}>
            Open Tour…
          </button>
        </div>
        <div
          className="flex items-center justify-between gap-4 px-4 py-3"
          style={{ borderTop: "1px solid var(--border-hairline)" }}
        >
          <p className="text-[13.5px] font-medium">Credits &amp; Licenses</p>
          <button type="button" className="cloak-btn-secondary" onClick={() => setCreditsOpen(true)}>
            Open Credits…
          </button>
        </div>
      </section>

      <Feedback onAnnounce={onAnnounce} platform={state.platform} />

      <section aria-labelledby="defaults-heading" className="cloak-card">
        <div className="flex items-center justify-between gap-4 p-4">
          <h2 id="defaults-heading" className="text-[14px] font-semibold">
            Defaults
          </h2>
          <button type="button" className="cloak-btn-secondary" onClick={() => setRestoring(true)}>
            Restore Defaults…
          </button>
        </div>
      </section>

      <Modal open={restoring} title="Restore Defaults" onClose={closeRestore} maxWidth="max-w-sm">
        <p className="text-[13px]" style={{ color: "var(--text-secondary)" }}>
          Every setting and the port go back to their defaults, and approved folders are forgotten.
          Your wallets, keys, chats, connected apps, spending limits and downloaded models stay.
        </p>
        <div className="mt-4 flex justify-end gap-2">
          <button type="button" className="cloak-btn-secondary" onClick={closeRestore} data-autofocus>
            Cancel
          </button>
          <button type="button" className="cloak-btn-primary" onClick={() => void restore()}>
            Restore
          </button>
        </div>
      </Modal>

      {creditsOpen && (
        <Suspense fallback={<p role="status">Opening Credits…</p>}>
          <CreditsDialog onClose={closeCredits} />
        </Suspense>
      )}
    </div>
  );
}
