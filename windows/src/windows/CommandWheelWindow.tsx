import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  Activity,
  AudioLines,
  BadgeCheck,
  BookOpen,
  Cable,
  Cloud,
  CreditCard,
  Eraser,
  EyeOff,
  FlaskConical,
  Globe,
  Laptop,
  LayoutGrid,
  Lock,
  MessageSquare,
  PauseCircle,
  PlayCircle,
  Settings,
  Shield,
  Zap,
  type LucideIcon,
} from "lucide-react";
import {
  COMMAND_WHEEL_GEOMETRY,
  COMMAND_WHEEL_QUADRANTS,
  QUADRANT_META,
  activeQuadrantFromHit,
  annularWedgePath,
  buildCommandWheelSnapshot,
  findCommandWheelItem,
  getCommandWheelItem,
  hitTestCommandWheel,
  hitsEqual,
  polarPoint,
  ring1RangeDegrees,
  ring2SliceAngles,
  type CommandWheelActionId,
  type CommandWheelHit,
  type CommandWheelItem,
  type CommandWheelQuadrant,
  type CommandWheelSnapshot,
} from "../lib/commandWheel";
import { cloakIpc, isTauriRuntime } from "../lib/ipc";
import { parityIpc } from "../lib/parityIpc";
import type { AppStateSnapshot } from "../types/cloak";

const QUADRANT_ICONS: Record<CommandWheelQuadrant, LucideIcon> = {
  north: MessageSquare,
  east: Shield,
  south: Lock,
  west: LayoutGrid,
};

function actionIcon(item: CommandWheelItem): LucideIcon {
  switch (item.id) {
    case "quickBar":
      return Zap;
    case "newLocalChat":
      return Laptop;
    case "newCloudChat":
      return Cloud;
    case "voiceNote":
      return AudioLines;
    case "profileLocalOnly":
      return Laptop;
    case "profileAnonOnly":
      return EyeOff;
    case "profileAllModes":
      return Globe;
    case "togglePauseApps":
      return item.isActive ? PlayCircle : PauseCircle;
    case "scrubClipboard":
      return Eraser;
    case "testSecretBlock":
      return FlaskConical;
    case "liveActivity":
      return Activity;
    case "trustProofs":
      return BadgeCheck;
    case "connectedApps":
      return Cable;
    case "cloudAndFunds":
      return CreditCard;
    case "library":
      return BookOpen;
    case "settings":
      return Settings;
  }
}

interface CommandWheelWindowProps {
  /** Provided when rendered as an in-app browser preview overlay instead of a native Tauri window. */
  onCloseBrowserPreview?: () => void;
  /** Optional browser-preview action handler executed directly inside MainShell. */
  onBrowserAction?: (actionId: CommandWheelActionId) => void | Promise<void>;
}

const DEFAULT_SNAPSHOT = buildCommandWheelSnapshot({
  profile: "privateCloud",
  localReady: true,
  connectedAppsCount: 0,
  appsPaused: false,
});

/**
 * Anywhere-on-desktop 2-ring Radial Command Wheel (`Alt+Shift+Space` hold-flick or click,
 * Tray Panel header button, system tray menu, or `cloak wheel` on Wayland).
 *
 * Parity with `app/Sources/RegentsCloak/CommandWheel.swift`:
 * - Zero-lag Ring 1 appearance (`ASK`, `POSTURE`, `PROTECT`, `OPEN`) around a live status hub.
 * - Moving outward into a quadrant fans out its 4 Ring-2 wedges with 12° angular hysteresis.
 * - Full keyboard navigation (`↑→↓←` / `WASD` + `1–4` + `Enter` + `Esc`) and reduced-motion /
 *   reduced-transparency respect.
 */
export function CommandWheelWindow({
  onCloseBrowserPreview,
  onBrowserAction,
}: CommandWheelWindowProps) {
  const [state, setState] = useState<AppStateSnapshot | null>(null);
  const [snapshot, setSnapshot] = useState<CommandWheelSnapshot>(DEFAULT_SNAPSHOT);
  const [hit, setHit] = useState<CommandWheelHit>({ kind: "center" });
  const [lockedQuadrant, setLockedQuadrant] = useState<CommandWheelQuadrant | null>(null);

  const svgRef = useRef<SVGSVGElement | null>(null);
  const stateRef = useRef<AppStateSnapshot | null>(null);
  const snapshotRef = useRef<CommandWheelSnapshot>(DEFAULT_SNAPSHOT);
  const hitRef = useRef<CommandWheelHit>({ kind: "center" });
  const lockedRef = useRef<CommandWheelQuadrant | null>(null);
  const holdModeRef = useRef(false);
  const openedAtRef = useRef(performance.now());

  stateRef.current = state;
  snapshotRef.current = snapshot;
  hitRef.current = hit;
  lockedRef.current = lockedQuadrant;

  const refreshSnapshot = useCallback(async () => {
    try {
      const [snap, connected, catalog, managed] = await Promise.all([
        cloakIpc.getAppState(),
        cloakIpc.listConnectedApps(),
        cloakIpc.listGgufCatalog().catch(() => null),
        cloakIpc.getManagedLlamaStatus().catch(() => null),
      ]);
      const localReady =
        Boolean(managed?.running) ||
        Boolean(snap.localServerUrl) ||
        Boolean(catalog?.models.some((m) => m.installed));
      const balanceSummary =
        snap.trayCreditGlance && snap.securityProfile !== "localOnly"
          ? snap.trayCreditGlance.headline
          : null;
      const next = buildCommandWheelSnapshot({
        profile: snap.securityProfile,
        localReady,
        connectedAppsCount: connected.length,
        appsPaused: snap.doorPaused,
        balanceSummary,
      });
      setState(snap);
      setSnapshot(next);
    } catch {
      // Preserve last known snapshot if IPC is momentarily unavailable.
    }
  }, []);

  const dismiss = useCallback(() => {
    holdModeRef.current = false;
    setHit({ kind: "center" });
    setLockedQuadrant(null);
    if (onCloseBrowserPreview) {
      onCloseBrowserPreview();
      return;
    }
    if (isTauriRuntime()) {
      void getCurrentWindow().hide();
    }
  }, [onCloseBrowserPreview]);

  const executeAction = useCallback(
    async (actionId: CommandWheelActionId) => {
      const item = findCommandWheelItem(snapshotRef.current, actionId);
      if (!item || !item.isEnabled) {
        return;
      }
      dismiss();
      if (onBrowserAction) {
        await onBrowserAction(actionId);
        return;
      }

      const currentState = stateRef.current;
      const profile = currentState?.securityProfile ?? "privateCloud";
      const paused = currentState?.doorPaused ?? false;

      try {
        switch (actionId) {
          case "quickBar":
            await cloakIpc.toggleQuickBar();
            break;
          case "newLocalChat":
            await cloakIpc.openNewChat("local");
            break;
          case "newCloudChat":
            if (profile === "localOnly") {
              await cloakIpc.openMainWindow("general");
            } else {
              await cloakIpc.openNewChat(profile === "anonCloud" ? "zkapi" : "near");
            }
            break;
          case "voiceNote":
            await cloakIpc.openMainWindow("voice");
            break;
          case "profileLocalOnly":
            await cloakIpc.setSecurityProfile("localOnly");
            break;
          case "profileAnonOnly":
            await cloakIpc.setSecurityProfile("anonCloud");
            break;
          case "profileAllModes":
            await cloakIpc.setSecurityProfile("privateCloud");
            break;
          case "togglePauseApps":
            await cloakIpc.setDoorPaused(!paused);
            break;
          case "scrubClipboard":
            await cloakIpc.scrubClipboardSecrets();
            break;
          case "testSecretBlock":
            await parityIpc.runSecretFirewallDemo();
            await cloakIpc.openMainWindow("activity");
            break;
          case "liveActivity":
            await cloakIpc.openMainWindow("activity");
            break;
          case "trustProofs":
            await cloakIpc.openMainWindow("trust-proofs");
            break;
          case "connectedApps":
            await cloakIpc.openMainWindow("apps");
            break;
          case "cloudAndFunds":
            await cloakIpc.openMainWindow("cloud");
            break;
          case "library":
            await cloakIpc.openMainWindow("library");
            break;
          case "settings":
            await cloakIpc.openMainWindow("general");
            break;
        }
      } catch {
        // Ignore transient hide/IPC cancellation errors.
      }
    },
    [dismiss, onBrowserAction],
  );

  // Initial load + live Tauri open/release/hide lifecycle events.
  useEffect(() => {
    void refreshSnapshot();
    if (!isTauriRuntime()) return;

    let active = true;
    const unlisteners: Array<() => void> = [];
    const track = (fn: () => void) => {
      if (active) unlisteners.push(fn);
      else fn();
    };

    void cloakIpc
      .onCommandWheelOpened(({ holdMode }) => {
        if (!active) return;
        holdModeRef.current = holdMode;
        openedAtRef.current = performance.now();
        setHit({ kind: "center" });
        setLockedQuadrant(null);
        void refreshSnapshot();
      })
      .then(track);

    void cloakIpc
      .onCommandWheelReleased(() => {
        if (!active || !holdModeRef.current) return;
        const currentHit = hitRef.current;
        if (currentHit.kind === "center" && performance.now() - openedAtRef.current < 220) {
          // Quick tap (< 220ms) while still in center converts to sticky click/keyboard mode.
          holdModeRef.current = false;
          return;
        }
        holdModeRef.current = false;
        if (currentHit.kind === "ring2") {
          const item = getCommandWheelItem(
            snapshotRef.current,
            currentHit.quadrant,
            currentHit.sliceIndex,
          );
          if (item?.isEnabled) {
            void executeAction(item.id);
            return;
          }
        }
        dismiss();
      })
      .then(track);

    void cloakIpc
      .onCommandWheelHidden(() => {
        if (!active) return;
        holdModeRef.current = false;
        setHit({ kind: "center" });
        setLockedQuadrant(null);
      })
      .then(track);

    return () => {
      active = false;
      unlisteners.forEach((stop) => stop());
    };
  }, [dismiss, executeAction, refreshSnapshot]);

  // Keyboard navigation matching macOS CommandWheel.swift (Esc, Arrows/WASD, 1–4, Enter).
  useEffect(() => {
    const selectQuadrant = (q: CommandWheelQuadrant) => {
      setLockedQuadrant(q);
      setHit({ kind: "ring1", quadrant: q });
    };

    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        dismiss();
        return;
      }
      if (e.altKey || e.ctrlKey || e.metaKey) return;

      const lower = e.key.toLowerCase();
      if (e.key === "ArrowUp" || lower === "w") {
        e.preventDefault();
        selectQuadrant("north");
        return;
      }
      if (e.key === "ArrowRight" || lower === "d") {
        e.preventDefault();
        selectQuadrant("east");
        return;
      }
      if (e.key === "ArrowDown" || lower === "s") {
        e.preventDefault();
        selectQuadrant("south");
        return;
      }
      if (e.key === "ArrowLeft" || lower === "a") {
        e.preventDefault();
        selectQuadrant("west");
        return;
      }
      if (lower === "1" || lower === "2" || lower === "3" || lower === "4") {
        const q = lockedRef.current;
        if (!q) return;
        const item = getCommandWheelItem(snapshotRef.current, q, Number(lower) - 1);
        if (item) {
          e.preventDefault();
          void executeAction(item.id);
        }
        return;
      }
      if (e.key === "Enter" && hitRef.current.kind === "ring2") {
        const item = getCommandWheelItem(
          snapshotRef.current,
          hitRef.current.quadrant,
          hitRef.current.sliceIndex,
        );
        if (item?.isEnabled) {
          e.preventDefault();
          void executeAction(item.id);
        }
      }
    };

    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [dismiss, executeAction]);

  const {
    panelDiameter,
    hubRadius,
    ring1InnerRadius,
    ring1OuterRadius,
    ring2InnerRadius,
    ring2OuterRadius,
  } = COMMAND_WHEEL_GEOMETRY;
  const center = panelDiameter / 2;

  const updateHitFromClientPoint = useCallback(
    (clientX: number, clientY: number) => {
      const svg = svgRef.current;
      if (!svg) return;
      const rect = svg.getBoundingClientRect();
      const scaleX = panelDiameter / Math.max(rect.width, 1);
      const scaleY = panelDiameter / Math.max(rect.height, 1);
      const dx = (clientX - rect.left) * scaleX - center;
      const dy = (clientY - rect.top) * scaleY - center;
      const dist = Math.hypot(dx, dy);

      if (dist > ring2OuterRadius + 8) {
        return;
      }

      const next = hitTestCommandWheel(dx, dy, lockedRef.current);
      if (!hitsEqual(next, hitRef.current)) {
        setHit(next);
        const nextQ = activeQuadrantFromHit(next);
        if (nextQ !== null) {
          setLockedQuadrant(nextQ);
        } else if (next.kind === "center") {
          setLockedQuadrant(null);
        }
      }
    },
    [center, panelDiameter, ring2OuterRadius],
  );

  const handleSvgPointerUp = useCallback(
    (e: React.PointerEvent<SVGSVGElement>) => {
      if (performance.now() - openedAtRef.current < 140) return;
      const svg = svgRef.current;
      if (!svg) return;
      const rect = svg.getBoundingClientRect();
      const scaleX = panelDiameter / Math.max(rect.width, 1);
      const scaleY = panelDiameter / Math.max(rect.height, 1);
      const dx = (e.clientX - rect.left) * scaleX - center;
      const dy = (e.clientY - rect.top) * scaleY - center;
      const dist = Math.hypot(dx, dy);

      if (dist > ring2OuterRadius + 8 || dist < hubRadius) {
        dismiss();
        return;
      }

      const next = hitTestCommandWheel(dx, dy, lockedRef.current);
      if (next.kind === "ring1") {
        setLockedQuadrant(next.quadrant);
        setHit(next);
        return;
      }
      if (next.kind === "ring2") {
        const item = getCommandWheelItem(snapshotRef.current, next.quadrant, next.sliceIndex);
        if (item?.isEnabled) {
          void executeAction(item.id);
        } else {
          dismiss();
        }
      }
    },
    [center, dismiss, executeAction, hubRadius, panelDiameter, ring2OuterRadius],
  );

  const activeQuadrant = lockedQuadrant ?? activeQuadrantFromHit(hit);
  const hoveredRing2Item = useMemo(() => {
    if (hit.kind !== "ring2") return null;
    return getCommandWheelItem(snapshot, hit.quadrant, hit.sliceIndex);
  }, [hit, snapshot]);

  const ring1MidRadius = (ring1InnerRadius + ring1OuterRadius) / 2;
  const ring2MidRadius = (ring2InnerRadius + ring2OuterRadius) / 2;

  const hubTitle = hoveredRing2Item
    ? hoveredRing2Item.title
    : activeQuadrant
      ? QUADRANT_META[activeQuadrant].title
      : snapshot.hubTitle;

  const hubSubtitle = hoveredRing2Item
    ? (hoveredRing2Item.disabledReason ?? "Click or release")
    : activeQuadrant
      ? "Flick outward · 1–4"
      : snapshot.hubSubtitle;

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label="Cloak Command Wheel"
      className="cloak-wheel-root flex h-full w-full select-none items-center justify-center"
    >
      <svg
        ref={svgRef}
        viewBox={`0 0 ${panelDiameter} ${panelDiameter}`}
        width={panelDiameter}
        height={panelDiameter}
        className="cloak-wheel-svg block max-h-full max-w-full overflow-visible"
        onPointerMove={(e) => updateHitFromClientPoint(e.clientX, e.clientY)}
        onPointerUp={handleSvgPointerUp}
      >
        {/* Ring 2 outer arc for active quadrant */}
        {activeQuadrant && (
          <g key={activeQuadrant} className="cloak-wheel-ring2" aria-label={`${QUADRANT_META[activeQuadrant].title} actions`}>
            {ring2SliceAngles(activeQuadrant).map((bounds, idx) => {
              const item = snapshot.items[activeQuadrant][idx];
              if (!item) return null;
              const isSelected =
                hit.kind === "ring2" &&
                hit.quadrant === activeQuadrant &&
                hit.sliceIndex === idx;
              const path = annularWedgePath(
                center,
                center,
                ring2InnerRadius,
                ring2OuterRadius,
                bounds.start,
                bounds.end,
                1.2,
              );
              const midAngle = (bounds.start + bounds.end) / 2;
              const pos = polarPoint(ring2MidRadius, midAngle);
              const Icon = actionIcon(item);

              return (
                <g
                  key={item.id}
                  role="button"
                  tabIndex={item.isEnabled ? 0 : -1}
                  aria-label={`${idx + 1}. ${item.title}${item.disabledReason ? ` (${item.disabledReason})` : ""}`}
                  aria-disabled={!item.isEnabled}
                  data-wheel-action={item.id}
                  data-selected={isSelected && item.isEnabled ? "true" : "false"}
                  className="cloak-wheel-wedge"
                  style={{ cursor: item.isEnabled ? "pointer" : "not-allowed" }}
                >
                  <path
                    d={path}
                    className={
                      isSelected && item.isEnabled
                        ? "cloak-wheel-path-selected"
                        : "cloak-wheel-path"
                    }
                  />
                  <foreignObject
                    x={center + pos.x - 36}
                    y={center + pos.y - 24}
                    width={72}
                    height={48}
                    className="pointer-events-none overflow-visible"
                  >
                    <div
                      className={`flex h-full w-full flex-col items-center justify-center gap-1 text-center ${
                        isSelected && item.isEnabled
                          ? "cloak-wheel-fg-selected"
                          : !item.isEnabled
                            ? "cloak-wheel-fg-disabled"
                            : "cloak-wheel-fg"
                      }`}
                    >
                      <span className="relative inline-flex items-center justify-center">
                        <Icon className="h-[15px] w-[15px]" strokeWidth={1.85} aria-hidden="true" />
                        {item.isActive && (
                          <span
                            className="absolute -top-0.5 -right-2 h-1.5 w-1.5 rounded-full"
                            style={{
                              background:
                                isSelected && item.isEnabled
                                  ? "var(--cta-text)"
                                  : "var(--status-green)",
                            }}
                          />
                        )}
                      </span>
                      <span className="max-w-[68px] text-[10.5px] font-semibold leading-[1.15]">
                        {item.title}
                      </span>
                    </div>
                  </foreignObject>
                </g>
              );
            })}
          </g>
        )}

        {/* Ring 1 four cardinal quadrants */}
        <g className="cloak-wheel-ring1" aria-label="Command Wheel quadrants">
          {COMMAND_WHEEL_QUADRANTS.map((q) => {
            const bounds = ring1RangeDegrees(q);
            const isSelected = activeQuadrant === q;
            const path = annularWedgePath(
              center,
              center,
              ring1InnerRadius,
              ring1OuterRadius,
              bounds.start,
              bounds.end,
              2.2,
            );
            const pos = polarPoint(ring1MidRadius, QUADRANT_META[q].centerDegrees);
            const Icon = QUADRANT_ICONS[q];

            return (
              <g
                key={q}
                role="button"
                tabIndex={0}
                aria-label={QUADRANT_META[q].title}
                aria-expanded={isSelected}
                data-wheel-quadrant={q}
                data-selected={isSelected ? "true" : "false"}
                className="cloak-wheel-wedge cursor-pointer"
              >
                <path
                  d={path}
                  className={isSelected ? "cloak-wheel-path-ring1-active" : "cloak-wheel-path"}
                />
                <foreignObject
                  x={center + pos.x - 38}
                  y={center + pos.y - 22}
                  width={76}
                  height={44}
                  className="pointer-events-none overflow-visible"
                >
                  <div
                    className={`flex h-full w-full flex-col items-center justify-center gap-1 text-center ${
                      isSelected ? "cloak-wheel-fg-strong" : "cloak-wheel-fg"
                    }`}
                  >
                    <Icon className="h-[15px] w-[15px]" strokeWidth={1.85} aria-hidden="true" />
                    <span className="text-[10px] font-semibold tracking-[0.06em]">
                      {QUADRANT_META[q].title}
                    </span>
                  </div>
                </foreignObject>
              </g>
            );
          })}
        </g>

        {/* Center live-posture cancel hub */}
        <g
          role="button"
          tabIndex={0}
          aria-label={`Cancel Command Wheel (${hubTitle}, ${hubSubtitle})`}
          data-wheel-hub="true"
          className="cursor-pointer"
        >
          <circle
            cx={center}
            cy={center}
            r={hubRadius}
            className="cloak-wheel-hub"
          />
          <foreignObject
            x={center - hubRadius + 5}
            y={center - hubRadius + 8}
            width={(hubRadius - 5) * 2}
            height={(hubRadius - 8) * 2}
            className="pointer-events-none overflow-visible"
          >
            <div className="flex h-full w-full flex-col items-center justify-center px-1 text-center">
              <span
                className="max-w-full truncate text-[11.5px] font-semibold leading-tight"
                style={{ color: "var(--text-primary)" }}
              >
                {hubTitle}
              </span>
              <span
                className="mt-0.5 line-clamp-2 max-w-full text-[9.5px] font-medium leading-tight"
                style={{ color: "var(--text-secondary)" }}
              >
                {hubSubtitle}
              </span>
            </div>
          </foreignObject>
        </g>
      </svg>
    </div>
  );
}
