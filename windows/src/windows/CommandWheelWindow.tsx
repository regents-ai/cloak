import { useCallback, useEffect, useRef, useState } from "react";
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
import { useTauriEvent, useWindowReady } from "../lib/hooks";
import { cloakIpc, isTauriRuntime, type TrayScreen } from "../lib/ipc";
import type { AppStateSnapshot } from "../types/cloak";

const QUADRANT_ICONS: Record<CommandWheelQuadrant, LucideIcon> = { north: MessageSquare, east: Shield, south: Lock, west: LayoutGrid };
const DIR_KEYS: Record<string, CommandWheelQuadrant> = { ArrowUp: "north", w: "north", ArrowRight: "east", d: "east", ArrowDown: "south", s: "south", ArrowLeft: "west", a: "west" };
const ACTION_ICONS: Record<Exclude<CommandWheelActionId, "togglePauseApps">, LucideIcon> = {
  quickBar: Zap, newLocalChat: Laptop, newCloudChat: Cloud, voiceNote: AudioLines, profileLocalOnly: Laptop, profileAnonOnly: EyeOff, profileAllModes: Globe,
  scrubClipboard: Eraser, testSecretBlock: FlaskConical, liveActivity: Activity, trustProofs: BadgeCheck, connectedApps: Cable, cloudAndFunds: CreditCard, library: BookOpen, settings: Settings,
};
const SCREEN_ACTIONS: Partial<Record<CommandWheelActionId, TrayScreen>> = { voiceNote: "voice", liveActivity: "activity", trustProofs: "trust-proofs", connectedApps: "apps", cloudAndFunds: "cloud", library: "local", settings: "settings" };
const actionIcon = (item: CommandWheelItem): LucideIcon => (item.id === "togglePauseApps" ? (item.isActive ? PlayCircle : PauseCircle) : ACTION_ICONS[item.id]);
const DEFAULT_SNAPSHOT = buildCommandWheelSnapshot({ profile: "privateCloud", localReady: true, connectedAppsCount: 0, appsPaused: false });

export function CommandWheelWindow({ onCloseBrowserPreview, onBrowserAction }: { onCloseBrowserPreview?: () => void; onBrowserAction?: (actionId: CommandWheelActionId) => void | Promise<void> }) {
  const [state, setState] = useState<AppStateSnapshot | null>(null), [snapshot, setSnapshot] = useState<CommandWheelSnapshot>(DEFAULT_SNAPSHOT);
  const [hit, setHit] = useState<CommandWheelHit>({ kind: "center" }), [lockedQuadrant, setLockedQuadrant] = useState<CommandWheelQuadrant | null>(null);
  const svgRef = useRef<SVGSVGElement | null>(null), refs = useRef({ state, snapshot, hit, lockedQuadrant, holdMode: false, openedAt: performance.now(), isOpen: false });
  const hydratedRef = useRef(false), hydrationRef = useRef<Promise<void> | null>(null), refreshSeqRef = useRef(0);
  refs.current.state = state; refs.current.snapshot = snapshot; refs.current.hit = hit; refs.current.lockedQuadrant = lockedQuadrant;

  const refreshSnapshot = useCallback(async () => {
    const seq = ++refreshSeqRef.current;
    const job = (async () => {
      try {
        const [snap, connected, catalog, managed] = await Promise.all([cloakIpc.getAppState(), cloakIpc.listConnectedApps().catch(() => []), cloakIpc.listGgufCatalog().catch(() => null), cloakIpc.getManagedLlamaStatus().catch(() => null)]);
        if (refreshSeqRef.current !== seq) return;
        const nextSnap = buildCommandWheelSnapshot({ profile: snap.securityProfile, localReady: Boolean(managed?.running || snap.localServerUrl || catalog?.models.some((m) => m.installed)), connectedAppsCount: connected.length, appsPaused: snap.doorPaused, balanceSummary: snap.trayCreditGlance && snap.securityProfile !== "localOnly" ? snap.trayCreditGlance.headline : null });
        refs.current.state = snap; refs.current.snapshot = nextSnap; hydratedRef.current = true;
        setState(snap); setSnapshot(nextSnap);
      } catch { /* retain last known snapshot */ }
    })();
    hydrationRef.current = job;
    await job;
  }, []);
  const resetWheel = useCallback(() => { refs.current.isOpen = false; refs.current.holdMode = false; setHit({ kind: "center" }); setLockedQuadrant(null); }, []);
  const dismiss = useCallback(() => { resetWheel(); if (onCloseBrowserPreview) onCloseBrowserPreview(); else if (isTauriRuntime()) void cloakIpc.hideUtilityWindow("commandwheel"); }, [onCloseBrowserPreview, resetWheel]);

  const executeAction = useCallback(async (actionId: CommandWheelActionId) => {
    if (!hydratedRef.current && !onBrowserAction) {
      await (hydrationRef.current ?? refreshSnapshot());
      if (!hydratedRef.current) return;
    }
    if (!findCommandWheelItem(refs.current.snapshot, actionId)?.isEnabled) return;
    dismiss();
    if (onBrowserAction) { await onBrowserAction(actionId); return; }
    const profile = refs.current.state?.securityProfile ?? "privateCloud", paused = refs.current.state?.doorPaused ?? false, screen = SCREEN_ACTIONS[actionId];
    const run = screen ? () => cloakIpc.openMainWindow(screen) : ({
      quickBar: () => cloakIpc.toggleQuickBar(), newLocalChat: () => cloakIpc.openNewChat("local"),
      newCloudChat: () => (profile === "localOnly" ? cloakIpc.openMainWindow("settings") : cloakIpc.openNewChat(profile === "anonCloud" ? "zkapi" : "near")),
      profileLocalOnly: () => cloakIpc.setSecurityProfile("localOnly"), profileAnonOnly: () => cloakIpc.setSecurityProfile("anonCloud"), profileAllModes: () => cloakIpc.setSecurityProfile("privateCloud"),
      togglePauseApps: () => cloakIpc.updateSettings({ doorPaused: !paused }), scrubClipboard: () => cloakIpc.scrubClipboardSecrets(),
      testSecretBlock: () => cloakIpc.runSecretFirewallDemo().then(() => cloakIpc.openMainWindow("activity")),
    } as Record<string, () => Promise<unknown>>)[actionId];
    try { await run?.(); } catch { /* ignore transient IPC errors during hide */ }
  }, [dismiss, onBrowserAction, refreshSnapshot]);

  const onListenerReady = useWindowReady("commandwheel", 3, cloakIpc.windowReady);
  useEffect(() => { void refreshSnapshot(); }, [refreshSnapshot]);
  useTauriEvent(cloakIpc.onCommandWheelOpened, ({ holdMode }) => {
    if (refs.current.isOpen && refs.current.holdMode === holdMode && performance.now() - refs.current.openedAt < 500) return;
    resetWheel(); refs.current.isOpen = true; refs.current.holdMode = holdMode; refs.current.openedAt = performance.now(); void refreshSnapshot();
  }, onListenerReady);
  useTauriEvent(cloakIpc.onCommandWheelReleased, () => {
    if (!refs.current.holdMode) return;
    const cur = refs.current.hit;
    if (cur.kind === "center" && performance.now() - refs.current.openedAt < 220) { refs.current.holdMode = false; return; }
    refs.current.holdMode = false;
    const item = cur.kind === "ring2" ? getCommandWheelItem(refs.current.snapshot, cur.quadrant, cur.sliceIndex) : null;
    if (item?.isEnabled) void executeAction(item.id); else dismiss();
  }, onListenerReady);
  useTauriEvent(cloakIpc.onCommandWheelHidden, resetWheel, onListenerReady);
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") { e.preventDefault(); dismiss(); return; }
      if (e.altKey || e.ctrlKey || e.metaKey) return;
      const q = DIR_KEYS[e.key] ?? DIR_KEYS[e.key.toLowerCase()];
      if (q) { e.preventDefault(); setLockedQuadrant(q); setHit({ kind: "ring1", quadrant: q }); return; }
      const item = ["1", "2", "3", "4"].includes(e.key) && refs.current.lockedQuadrant ? getCommandWheelItem(refs.current.snapshot, refs.current.lockedQuadrant, Number(e.key) - 1) : e.key === "Enter" && refs.current.hit.kind === "ring2" ? getCommandWheelItem(refs.current.snapshot, refs.current.hit.quadrant, refs.current.hit.sliceIndex) : null;
      if (item && (e.key !== "Enter" || item.isEnabled)) { e.preventDefault(); void executeAction(item.id); }
    };
    window.addEventListener("keydown", onKeyDown); return () => window.removeEventListener("keydown", onKeyDown);
  }, [dismiss, executeAction]);

  const { panelDiameter, hubRadius, ring1InnerRadius, ring1OuterRadius, ring2InnerRadius, ring2OuterRadius } = COMMAND_WHEEL_GEOMETRY;
  const center = panelDiameter / 2, ring1Mid = (ring1InnerRadius + ring1OuterRadius) / 2, ring2Mid = (ring2InnerRadius + ring2OuterRadius) / 2;
  const clientOffset = (x: number, y: number) => { const r = svgRef.current?.getBoundingClientRect(); if (!r) return null; const dx = ((x - r.left) * panelDiameter) / Math.max(r.width, 1) - center, dy = ((y - r.top) * panelDiameter) / Math.max(r.height, 1) - center; return { dx, dy, dist: Math.hypot(dx, dy) }; };
  const handlePointerMove = (e: React.PointerEvent<SVGSVGElement>) => { const pt = clientOffset(e.clientX, e.clientY); if (!pt || pt.dist > ring2OuterRadius + 8) return; const next = hitTestCommandWheel(pt.dx, pt.dy, refs.current.lockedQuadrant); if (!hitsEqual(next, refs.current.hit)) { setHit(next); setLockedQuadrant(activeQuadrantFromHit(next)); } };
  const handlePointerUp = (e: React.PointerEvent<SVGSVGElement>) => {
    if (performance.now() - refs.current.openedAt < 140) return;
    const pt = clientOffset(e.clientX, e.clientY); if (!pt || pt.dist > ring2OuterRadius + 8 || pt.dist < hubRadius) return dismiss();
    const next = hitTestCommandWheel(pt.dx, pt.dy, refs.current.lockedQuadrant);
    if (next.kind === "ring1") { setLockedQuadrant(next.quadrant); setHit(next); }
    else if (next.kind === "ring2") { const item = getCommandWheelItem(refs.current.snapshot, next.quadrant, next.sliceIndex); if (item?.isEnabled) void executeAction(item.id); else dismiss(); }
  };

  const activeQuadrant = lockedQuadrant ?? activeQuadrantFromHit(hit), hovered = hit.kind === "ring2" ? getCommandWheelItem(snapshot, hit.quadrant, hit.sliceIndex) : null;
  const hubTitle = hovered ? hovered.title : activeQuadrant ? QUADRANT_META[activeQuadrant].title : snapshot.hubTitle;
  const hubSubtitle = hovered ? (hovered.disabledReason ?? "") : activeQuadrant ? "" : snapshot.hubSubtitle;

  return (
    <div role="dialog" aria-modal="true" aria-label="Cloak Command Wheel" className="cloak-wheel-root flex h-full w-full select-none items-center justify-center">
      <svg ref={svgRef} viewBox={`0 0 ${panelDiameter} ${panelDiameter}`} width={panelDiameter} height={panelDiameter} className="cloak-wheel-svg block max-h-full max-w-full overflow-visible" onPointerMove={handlePointerMove} onPointerUp={handlePointerUp}>
        {activeQuadrant && (
          <g key={activeQuadrant} role="menu" className="cloak-wheel-ring2" aria-label={`${QUADRANT_META[activeQuadrant].title} actions`}>
            {ring2SliceAngles(activeQuadrant).map((b, idx) => {
              const item = snapshot.items[activeQuadrant][idx]; if (!item) return null;
              const sel = hit.kind === "ring2" && hit.quadrant === activeQuadrant && hit.sliceIndex === idx && item.isEnabled, pos = polarPoint(ring2Mid, (b.start + b.end) / 2), Icon = actionIcon(item);
              return (
                <g key={item.id} role="menuitem" tabIndex={item.isEnabled ? 0 : -1} aria-label={item.disabledReason ? `${item.title} (${item.disabledReason})` : item.title} aria-disabled={!item.isEnabled} data-wheel-action={item.id} data-selected={sel ? "true" : "false"} style={{ cursor: item.isEnabled ? "pointer" : "not-allowed" }} onKeyDown={(e) => { if ((e.key === "Enter" || e.key === " ") && item.isEnabled) { e.preventDefault(); e.stopPropagation(); void executeAction(item.id); } }}>
                  <path d={annularWedgePath(center, center, ring2InnerRadius, ring2OuterRadius, b.start, b.end, 1.2)} className={sel ? "cloak-wheel-path-selected" : "cloak-wheel-path"} />
                  <foreignObject x={center + pos.x - 36} y={center + pos.y - 24} width={72} height={48} className="pointer-events-none overflow-visible">
                    <div className={`flex h-full w-full flex-col items-center justify-center gap-1 text-center ${sel ? "cloak-wheel-fg-selected" : !item.isEnabled ? "cloak-wheel-fg-disabled" : "cloak-wheel-fg"}`}>
                      <span className="relative inline-flex items-center justify-center"><Icon className="h-[15px] w-[15px]" strokeWidth={1.85} aria-hidden="true" />{item.isActive && <span className="absolute -top-0.5 -right-2 h-1.5 w-1.5 rounded-full" style={{ background: sel ? "var(--cta-text)" : "var(--status-green)" }} />}</span>
                      <span className="max-w-[68px] text-[10.5px] font-semibold leading-[1.15]">{item.title}</span>
                    </div>
                  </foreignObject>
                </g>
              );
            })}
          </g>
        )}
        <g role="menu" className="cloak-wheel-ring1" aria-label="Command Wheel quadrants">
          {COMMAND_WHEEL_QUADRANTS.map((q) => {
            const b = ring1RangeDegrees(q), sel = activeQuadrant === q, pos = polarPoint(ring1Mid, QUADRANT_META[q].centerDegrees), Icon = QUADRANT_ICONS[q];
            return (
              <g key={q} role="menuitem" tabIndex={0} aria-label={QUADRANT_META[q].title} aria-expanded={sel} data-wheel-quadrant={q} data-selected={sel ? "true" : "false"} className="cursor-pointer" onKeyDown={(e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); e.stopPropagation(); setLockedQuadrant(q); setHit({ kind: "ring1", quadrant: q }); } }}>
                <path d={annularWedgePath(center, center, ring1InnerRadius, ring1OuterRadius, b.start, b.end, 2.2)} className={sel ? "cloak-wheel-path-ring1-active" : "cloak-wheel-path"} />
                <foreignObject x={center + pos.x - 38} y={center + pos.y - 22} width={76} height={44} className="pointer-events-none overflow-visible"><div className={`flex h-full w-full flex-col items-center justify-center gap-1 text-center ${sel ? "cloak-wheel-fg-strong" : "cloak-wheel-fg"}`}><Icon className="h-[15px] w-[15px]" strokeWidth={1.85} aria-hidden="true" /><span className="text-[10px] font-semibold tracking-[0.06em]">{QUADRANT_META[q].title}</span></div></foreignObject>
              </g>
            );
          })}
        </g>
        <g role="button" tabIndex={0} aria-label={hubSubtitle ? `Cancel Command Wheel (${hubTitle}, ${hubSubtitle})` : `Cancel Command Wheel (${hubTitle})`} data-wheel-hub="true" className="cursor-pointer">
          <circle cx={center} cy={center} r={hubRadius} className="cloak-wheel-hub" />
          <foreignObject x={center - hubRadius + 5} y={center - hubRadius + 8} width={(hubRadius - 5) * 2} height={(hubRadius - 8) * 2} className="pointer-events-none overflow-visible"><div className="flex h-full w-full flex-col items-center justify-center px-1 text-center"><span className="max-w-full line-clamp-2 text-[11.5px] font-semibold leading-tight text-ink" title={hubTitle}>{hubTitle}</span>{hubSubtitle && <span className="mt-0.5 line-clamp-2 max-w-full text-[9.5px] font-medium leading-tight text-sec" title={hubSubtitle}>{hubSubtitle}</span>}</div></foreignObject>
        </g>
      </svg>
    </div>
  );
}
