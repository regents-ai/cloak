import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  Activity, AudioLines, BadgeCheck, BookOpen, Cable, Cloud, CreditCard, Eraser, EyeOff,
  FlaskConical, Globe, Laptop, LayoutGrid, Lock, MessageSquare, PauseCircle, PlayCircle,
  Settings, Shield, Zap, type LucideIcon,
} from "lucide-react";
import {
  COMMAND_WHEEL_GEOMETRY, COMMAND_WHEEL_QUADRANTS, QUADRANT_META,
  activeQuadrantFromHit, annularWedgePath, buildCommandWheelSnapshot, findCommandWheelItem,
  getCommandWheelItem, hitTestCommandWheel, hitsEqual, polarPoint, ring1RangeDegrees,
  ring2SliceAngles, type CommandWheelActionId, type CommandWheelHit, type CommandWheelItem,
  type CommandWheelQuadrant, type CommandWheelSnapshot,
} from "../lib/commandWheel";
import { cloakIpc, isTauriRuntime } from "../lib/ipc";
import { parityIpc } from "../lib/parityIpc";
import type { AppStateSnapshot } from "../types/cloak";

const QUADRANT_ICONS: Record<CommandWheelQuadrant, LucideIcon> = {
  north: MessageSquare, east: Shield, south: Lock, west: LayoutGrid,
};

function actionIcon(item: CommandWheelItem): LucideIcon {
  const map: Record<CommandWheelActionId, LucideIcon> = {
    quickBar: Zap, newLocalChat: Laptop, newCloudChat: Cloud, voiceNote: AudioLines,
    profileLocalOnly: Laptop, profileAnonOnly: EyeOff, profileAllModes: Globe,
    togglePauseApps: item.isActive ? PlayCircle : PauseCircle,
    scrubClipboard: Eraser, testSecretBlock: FlaskConical, liveActivity: Activity, trustProofs: BadgeCheck,
    connectedApps: Cable, cloudAndFunds: CreditCard, library: BookOpen, settings: Settings,
  };
  return map[item.id];
}

const DEFAULT_SNAPSHOT = buildCommandWheelSnapshot({
  profile: "privateCloud", localReady: true, connectedAppsCount: 0, appsPaused: false,
});

export function CommandWheelWindow({
  onCloseBrowserPreview,
  onBrowserAction,
}: {
  onCloseBrowserPreview?: () => void;
  onBrowserAction?: (actionId: CommandWheelActionId) => void | Promise<void>;
}) {
  const [state, setState] = useState<AppStateSnapshot | null>(null);
  const [snapshot, setSnapshot] = useState<CommandWheelSnapshot>(DEFAULT_SNAPSHOT);
  const [hit, setHit] = useState<CommandWheelHit>({ kind: "center" });
  const [lockedQuadrant, setLockedQuadrant] = useState<CommandWheelQuadrant | null>(null);

  const svgRef = useRef<SVGSVGElement | null>(null);
  const stateRef = useRef(state); stateRef.current = state;
  const snapshotRef = useRef(snapshot); snapshotRef.current = snapshot;
  const hitRef = useRef(hit); hitRef.current = hit;
  const lockedRef = useRef(lockedQuadrant); lockedRef.current = lockedQuadrant;
  const holdModeRef = useRef(false);
  const openedAtRef = useRef(performance.now());

  const refreshSnapshot = useCallback(async () => {
    try {
      const [snap, connected, catalog, managed] = await Promise.all([
        cloakIpc.getAppState(),
        cloakIpc.listConnectedApps().catch(() => []),
        cloakIpc.listGgufCatalog().catch(() => null),
        cloakIpc.getManagedLlamaStatus().catch(() => null),
      ]);
      const localReady = Boolean(managed?.running) || Boolean(snap.localServerUrl) || Boolean(catalog?.models.some((m) => m.installed));
      const balanceSummary = snap.trayCreditGlance && snap.securityProfile !== "localOnly" ? snap.trayCreditGlance.headline : null;
      setState(snap);
      setSnapshot(buildCommandWheelSnapshot({
        profile: snap.securityProfile, localReady, connectedAppsCount: connected.length, appsPaused: snap.doorPaused, balanceSummary,
      }));
    } catch { /* retain last known snapshot */ }
  }, []);

  const dismiss = useCallback(() => {
    holdModeRef.current = false;
    setHit({ kind: "center" });
    setLockedQuadrant(null);
    if (onCloseBrowserPreview) { onCloseBrowserPreview(); return; }
    if (isTauriRuntime()) void getCurrentWindow().hide();
  }, [onCloseBrowserPreview]);

  const executeAction = useCallback(async (actionId: CommandWheelActionId) => {
    const item = findCommandWheelItem(snapshotRef.current, actionId);
    if (!item?.isEnabled) return;
    dismiss();
    if (onBrowserAction) { await onBrowserAction(actionId); return; }
    const profile = stateRef.current?.securityProfile ?? "privateCloud";
    const paused = stateRef.current?.doorPaused ?? false;
    try {
      switch (actionId) {
        case "quickBar": await cloakIpc.toggleQuickBar(); break;
        case "newLocalChat": await cloakIpc.openNewChat("local"); break;
        case "newCloudChat":
          if (profile === "localOnly") await cloakIpc.openMainWindow("general");
          else await cloakIpc.openNewChat(profile === "anonCloud" ? "zkapi" : "near");
          break;
        case "voiceNote": await cloakIpc.openMainWindow("voice"); break;
        case "profileLocalOnly": await cloakIpc.setSecurityProfile("localOnly"); break;
        case "profileAnonOnly": await cloakIpc.setSecurityProfile("anonCloud"); break;
        case "profileAllModes": await cloakIpc.setSecurityProfile("privateCloud"); break;
        case "togglePauseApps": await cloakIpc.setDoorPaused(!paused); break;
        case "scrubClipboard": await cloakIpc.scrubClipboardSecrets(); break;
        case "testSecretBlock": await parityIpc.runSecretFirewallDemo(); await cloakIpc.openMainWindow("activity"); break;
        case "liveActivity": await cloakIpc.openMainWindow("activity"); break;
        case "trustProofs": await cloakIpc.openMainWindow("trust-proofs"); break;
        case "connectedApps": await cloakIpc.openMainWindow("apps"); break;
        case "cloudAndFunds": await cloakIpc.openMainWindow("cloud"); break;
        case "library": await cloakIpc.openMainWindow("library"); break;
        case "settings": await cloakIpc.openMainWindow("general"); break;
      }
    } catch { /* ignore transient IPC errors during hide */ }
  }, [dismiss, onBrowserAction]);

  useEffect(() => {
    void refreshSnapshot();
    if (!isTauriRuntime()) return;
    let active = true;
    const stops: Array<() => void> = [];
    const track = (fn: () => void) => { if (active) stops.push(fn); else fn(); };
    void cloakIpc.onCommandWheelOpened(({ holdMode }) => {
      if (!active) return;
      holdModeRef.current = holdMode;
      openedAtRef.current = performance.now();
      setHit({ kind: "center" });
      setLockedQuadrant(null);
      void refreshSnapshot();
    }).then(track);
    void cloakIpc.onCommandWheelReleased(() => {
      if (!active || !holdModeRef.current) return;
      const cur = hitRef.current;
      if (cur.kind === "center" && performance.now() - openedAtRef.current < 220) { holdModeRef.current = false; return; }
      holdModeRef.current = false;
      if (cur.kind === "ring2") {
        const item = getCommandWheelItem(snapshotRef.current, cur.quadrant, cur.sliceIndex);
        if (item?.isEnabled) { void executeAction(item.id); return; }
      }
      dismiss();
    }).then(track);
    void cloakIpc.onCommandWheelHidden(() => {
      if (!active) return;
      holdModeRef.current = false; setHit({ kind: "center" }); setLockedQuadrant(null);
    }).then(track);
    return () => { active = false; stops.forEach((s) => s()); };
  }, [dismiss, executeAction, refreshSnapshot]);

  useEffect(() => {
    const dirMap: Record<string, CommandWheelQuadrant> = {
      ArrowUp: "north", w: "north", ArrowRight: "east", d: "east", ArrowDown: "south", s: "south", ArrowLeft: "west", a: "west",
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") { e.preventDefault(); dismiss(); return; }
      if (e.altKey || e.ctrlKey || e.metaKey) return;
      const q = dirMap[e.key] ?? dirMap[e.key.toLowerCase()];
      if (q) { e.preventDefault(); setLockedQuadrant(q); setHit({ kind: "ring1", quadrant: q }); return; }
      if (["1", "2", "3", "4"].includes(e.key) && lockedRef.current) {
        const item = getCommandWheelItem(snapshotRef.current, lockedRef.current, Number(e.key) - 1);
        if (item) { e.preventDefault(); void executeAction(item.id); }
        return;
      }
      if (e.key === "Enter" && hitRef.current.kind === "ring2") {
        const item = getCommandWheelItem(snapshotRef.current, hitRef.current.quadrant, hitRef.current.sliceIndex);
        if (item?.isEnabled) { e.preventDefault(); void executeAction(item.id); }
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [dismiss, executeAction]);

  const { panelDiameter, hubRadius, ring1InnerRadius, ring1OuterRadius, ring2InnerRadius, ring2OuterRadius } = COMMAND_WHEEL_GEOMETRY;
  const center = panelDiameter / 2;

  const clientOffset = useCallback((clientX: number, clientY: number) => {
    const rect = svgRef.current?.getBoundingClientRect();
    if (!rect) return null;
    const dx = ((clientX - rect.left) * panelDiameter) / Math.max(rect.width, 1) - center;
    const dy = ((clientY - rect.top) * panelDiameter) / Math.max(rect.height, 1) - center;
    return { dx, dy, dist: Math.hypot(dx, dy) };
  }, [center, panelDiameter]);

  const handlePointerMove = useCallback((e: React.PointerEvent<SVGSVGElement>) => {
    const pt = clientOffset(e.clientX, e.clientY);
    if (!pt || pt.dist > ring2OuterRadius + 8) return;
    const next = hitTestCommandWheel(pt.dx, pt.dy, lockedRef.current);
    if (!hitsEqual(next, hitRef.current)) {
      setHit(next);
      setLockedQuadrant(activeQuadrantFromHit(next));
    }
  }, [clientOffset, ring2OuterRadius]);

  const handlePointerUp = useCallback((e: React.PointerEvent<SVGSVGElement>) => {
    if (performance.now() - openedAtRef.current < 140) return;
    const pt = clientOffset(e.clientX, e.clientY);
    if (!pt || pt.dist > ring2OuterRadius + 8 || pt.dist < hubRadius) { dismiss(); return; }
    const next = hitTestCommandWheel(pt.dx, pt.dy, lockedRef.current);
    if (next.kind === "ring1") { setLockedQuadrant(next.quadrant); setHit(next); return; }
    if (next.kind === "ring2") {
      const item = getCommandWheelItem(snapshotRef.current, next.quadrant, next.sliceIndex);
      if (item?.isEnabled) void executeAction(item.id); else dismiss();
    }
  }, [clientOffset, dismiss, executeAction, hubRadius, ring2OuterRadius]);

  const activeQuadrant = lockedQuadrant ?? activeQuadrantFromHit(hit);
  const hoveredRing2Item = useMemo(() => (hit.kind === "ring2" ? getCommandWheelItem(snapshot, hit.quadrant, hit.sliceIndex) : null), [hit, snapshot]);
  const ring1Mid = (ring1InnerRadius + ring1OuterRadius) / 2;
  const ring2Mid = (ring2InnerRadius + ring2OuterRadius) / 2;
  const hubTitle = hoveredRing2Item ? hoveredRing2Item.title : activeQuadrant ? QUADRANT_META[activeQuadrant].title : snapshot.hubTitle;
  const hubSubtitle = hoveredRing2Item ? (hoveredRing2Item.disabledReason ?? "") : activeQuadrant ? "" : snapshot.hubSubtitle;

  return (
    <div role="dialog" aria-modal="true" aria-label="Cloak Command Wheel" className="cloak-wheel-root flex h-full w-full select-none items-center justify-center">
      <svg ref={svgRef} viewBox={`0 0 ${panelDiameter} ${panelDiameter}`} width={panelDiameter} height={panelDiameter}
        className="cloak-wheel-svg block max-h-full max-w-full overflow-visible" onPointerMove={handlePointerMove} onPointerUp={handlePointerUp}>
        {activeQuadrant && (
          <g key={activeQuadrant} className="cloak-wheel-ring2" aria-label={`${QUADRANT_META[activeQuadrant].title} actions`}>
            {ring2SliceAngles(activeQuadrant).map((bounds, idx) => {
              const item = snapshot.items[activeQuadrant][idx];
              if (!item) return null;
              const isSelected = hit.kind === "ring2" && hit.quadrant === activeQuadrant && hit.sliceIndex === idx;
              const pos = polarPoint(ring2Mid, (bounds.start + bounds.end) / 2);
              const Icon = actionIcon(item);
              return (
                <g key={item.id} role="button" tabIndex={item.isEnabled ? 0 : -1}
                  aria-label={`${idx + 1}. ${item.title}${item.disabledReason ? ` (${item.disabledReason})` : ""}`}
                  aria-disabled={!item.isEnabled} data-wheel-action={item.id}
                  data-selected={isSelected && item.isEnabled ? "true" : "false"}
                  style={{ cursor: item.isEnabled ? "pointer" : "not-allowed" }}>
                  <path d={annularWedgePath(center, center, ring2InnerRadius, ring2OuterRadius, bounds.start, bounds.end, 1.2)}
                    className={isSelected && item.isEnabled ? "cloak-wheel-path-selected" : "cloak-wheel-path"} />
                  <foreignObject x={center + pos.x - 36} y={center + pos.y - 24} width={72} height={48} className="pointer-events-none overflow-visible">
                    <div className={`flex h-full w-full flex-col items-center justify-center gap-1 text-center ${
                      isSelected && item.isEnabled ? "cloak-wheel-fg-selected" : !item.isEnabled ? "cloak-wheel-fg-disabled" : "cloak-wheel-fg"
                    }`}>
                      <span className="relative inline-flex items-center justify-center">
                        <Icon className="h-[15px] w-[15px]" strokeWidth={1.85} aria-hidden="true" />
                        {item.isActive && (
                          <span className="absolute -top-0.5 -right-2 h-1.5 w-1.5 rounded-full"
                            style={{ background: isSelected && item.isEnabled ? "var(--cta-text)" : "var(--status-green)" }} />
                        )}
                      </span>
                      <span className="max-w-[68px] text-[10.5px] font-semibold leading-[1.15]">{item.title}</span>
                    </div>
                  </foreignObject>
                </g>
              );
            })}
          </g>
        )}

        <g className="cloak-wheel-ring1" aria-label="Command Wheel quadrants">
          {COMMAND_WHEEL_QUADRANTS.map((q) => {
            const bounds = ring1RangeDegrees(q);
            const isSelected = activeQuadrant === q;
            const pos = polarPoint(ring1Mid, QUADRANT_META[q].centerDegrees);
            const Icon = QUADRANT_ICONS[q];
            return (
              <g key={q} role="button" tabIndex={0} aria-label={QUADRANT_META[q].title} aria-expanded={isSelected}
                data-wheel-quadrant={q} data-selected={isSelected ? "true" : "false"} className="cursor-pointer">
                <path d={annularWedgePath(center, center, ring1InnerRadius, ring1OuterRadius, bounds.start, bounds.end, 2.2)}
                  className={isSelected ? "cloak-wheel-path-ring1-active" : "cloak-wheel-path"} />
                <foreignObject x={center + pos.x - 38} y={center + pos.y - 22} width={76} height={44} className="pointer-events-none overflow-visible">
                  <div className={`flex h-full w-full flex-col items-center justify-center gap-1 text-center ${isSelected ? "cloak-wheel-fg-strong" : "cloak-wheel-fg"}`}>
                    <Icon className="h-[15px] w-[15px]" strokeWidth={1.85} aria-hidden="true" />
                    <span className="text-[10px] font-semibold tracking-[0.06em]">{QUADRANT_META[q].title}</span>
                  </div>
                </foreignObject>
              </g>
            );
          })}
        </g>

        <g role="button" tabIndex={0} aria-label={hubSubtitle ? `Cancel Command Wheel (${hubTitle}, ${hubSubtitle})` : `Cancel Command Wheel (${hubTitle})`} data-wheel-hub="true" className="cursor-pointer">
          <circle cx={center} cy={center} r={hubRadius} className="cloak-wheel-hub" />
          <foreignObject x={center - hubRadius + 5} y={center - hubRadius + 8} width={(hubRadius - 5) * 2} height={(hubRadius - 8) * 2} className="pointer-events-none overflow-visible">
            <div className="flex h-full w-full flex-col items-center justify-center px-1 text-center">
              <span className="max-w-full line-clamp-2 text-[11.5px] font-semibold leading-tight text-ink">{hubTitle}</span>
              {hubSubtitle && <span className="mt-0.5 line-clamp-2 max-w-full text-[9.5px] font-medium leading-tight text-sec">{hubSubtitle}</span>}
            </div>
          </foreignObject>
        </g>
      </svg>
    </div>
  );
}
