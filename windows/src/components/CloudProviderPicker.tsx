import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Check, ChevronDown, Laptop, Lock } from "lucide-react";
import {
  routeAllowedInProfile, type AppStateSnapshot, type ChainBalanceSummaryDto, type DoorRoute,
  type OrbioSuiteStatusDto, type Phase3RuntimeStatusDto, type ProviderCredentialsStatusDto, type VeniceCreditBalanceDto,
} from "../types/cloak";
import { cloakIpc } from "../lib/ipc";
import type { CloudProviderTab } from "../lib/navigation";
import {
  CLOUD_PROVIDERS, evaluateCloudProviderState, type CloudProviderItemState, type CloudProviderMeta,
  type CloudRouteId, type OgOpgLite, type OgStatusLite,
} from "../lib/cloudPickerState";
import { CloudProviderLogo } from "./ProviderLogos";

const SHOW_CREDITS_KEY = "sh.regents.cloak.pickerShowCredits";
const readShowCredits = () => {
  try { return window.localStorage.getItem(SHOW_CREDITS_KEY) === "true"; } catch { return false; }
};

export function CloudProviderPicker({
  state, route, chatStarted, switchesHere, tempoAvailable, credentialsStatus, phase3Status,
  onSelectRoute, onConfigureProvider, onOpenLocalModels,
}: {
  state: AppStateSnapshot;
  route: DoorRoute;
  chatStarted: boolean;
  switchesHere: (target: DoorRoute) => boolean;
  tempoAvailable: boolean;
  credentialsStatus: ProviderCredentialsStatusDto | null;
  phase3Status: Phase3RuntimeStatusDto | null;
  onSelectRoute: (target: DoorRoute) => void;
  onConfigureProvider: (tab: CloudProviderTab) => void;
  onOpenLocalModels: () => void;
}) {
  const [open, setOpen] = useState(false);
  const [showCredits, setShowCredits] = useState(readShowCredits);
  const [balances, setBalances] = useState<ChainBalanceSummaryDto | null>(null);
  const [veniceCredit, setVeniceCredit] = useState<VeniceCreditBalanceDto | null>(null);
  const [orbio, setOrbio] = useState<OrbioSuiteStatusDto | null>(null);
  const [og, setOg] = useState<OgStatusLite | null>(null);
  const [ogOpg, setOgOpg] = useState<OgOpgLite | null>(null);
  const containerRef = useRef<HTMLDivElement | null>(null);
  const allowsCloud = state.securityProfile !== "localOnly";

  const refreshCloudMeta = useCallback(async (includeBalances: boolean) => {
    if (!allowsCloud) return;
    const [o, ogSt] = await Promise.all([
      cloakIpc.orbioAction<OrbioSuiteStatusDto>("status").catch(() => null),
      cloakIpc.opengradientAction<OgStatusLite>("status").catch(() => null),
    ]);
    if (o) setOrbio(o);
    if (ogSt) {
      setOg(ogSt);
      if (includeBalances && ogSt.walletAddress) {
        void cloakIpc.opengradientAction<OgOpgLite>("opg_status").then(setOgOpg, () => {});
      }
    }
    if (!includeBalances) return;
    const [bal, vc] = await Promise.all([
      state.walletTermsAccepted ? cloakIpc.getWalletBalances().catch(() => null) : Promise.resolve(null),
      state.securityProfile === "privateCloud" && (state.walletTermsAccepted || Boolean(credentialsStatus?.hasVeniceKey))
        ? cloakIpc.getVeniceCreditBalance().catch(() => null)
        : Promise.resolve(null),
    ]);
    if (bal) setBalances(bal);
    if (vc) setVeniceCredit(vc);
  }, [allowsCloud, state.walletTermsAccepted, state.securityProfile, credentialsStatus?.hasVeniceKey]);

  useEffect(() => {
    if (!open) return;
    void refreshCloudMeta(showCredits);
  }, [open, showCredits, refreshCloudMeta]);

  useEffect(() => {
    if (!open) return;
    const onPointerDown = (e: MouseEvent) => {
      if (containerRef.current && !containerRef.current.contains(e.target as Node)) setOpen(false);
    };
    const onKeyDown = (e: KeyboardEvent) => { if (e.key === "Escape") setOpen(false); };
    document.addEventListener("mousedown", onPointerDown);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("mousedown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown);
    };
  }, [open]);

  const toggleShowCredits = () => {
    setShowCredits((prev) => {
      const next = !prev;
      try { window.localStorage.setItem(SHOW_CREDITS_KEY, String(next)); } catch { /* ignore */ }
      return next;
    });
  };

  const visibleProviders = useMemo(
    () => CLOUD_PROVIDERS.filter((p) => (p.route !== "tempo" || tempoAvailable) && routeAllowedInProfile(p.route, state.securityProfile)),
    [tempoAvailable, state.securityProfile],
  );
  const privateGroup = useMemo(() => visibleProviders.filter((p) => p.group === "private"), [visibleProviders]);
  const otherGroup = useMemo(() => visibleProviders.filter((p) => p.group === "other"), [visibleProviders]);

  const stateByRoute = useMemo(() => {
    const map = new Map<CloudRouteId, CloudProviderItemState>();
    for (const p of visibleProviders) {
      map.set(p.route, evaluateCloudProviderState(p.route, { state, credentialsStatus, phase3Status, balances, veniceCredit, orbio, og, ogOpg }));
    }
    return map;
  }, [visibleProviders, state, credentialsStatus, phase3Status, balances, veniceCredit, orbio, og, ogOpg]);

  const activeMeta = route === "local" ? null : CLOUD_PROVIDERS.find((p) => p.route === route) ?? null;
  const activeState = activeMeta ? stateByRoute.get(activeMeta.route) ?? null : null;

  const renderProviderRow = (p: CloudProviderMeta) => {
    const selected = route === p.route;
    const item = stateByRoute.get(p.route) ?? { isReady: false, actionLabel: "Configure", creditsText: "—", detail: "" };
    const zkapiDisabled = p.route === "zkapi" && (state.platform === "linux" || phase3Status?.zkapiSupported === false);
    const opensChat = chatStarted && !selected && !switchesHere(p.route);
    return (
      <div
        key={p.route}
        className={`group flex items-center gap-2 rounded-[8px] px-2 py-1.5 transition-colors ${selected ? "bg-active" : "hover:bg-hover"}`}
      >
        <button
          type="button"
          disabled={zkapiDisabled}
          onClick={() => { onSelectRoute(p.route); setOpen(false); }}
          title={zkapiDisabled ? item.detail : opensChat ? "Opens a new chat" : item.detail}
          className="flex min-w-0 flex-1 items-center gap-2 text-left cursor-pointer disabled:opacity-45 disabled:cursor-not-allowed"
        >
          <span className="inline-flex h-[18px] w-[18px] shrink-0 items-center justify-center text-ink">
            <CloudProviderLogo id={p.tab} className="h-[15px] w-[15px]" />
          </span>
          <span className="min-w-0 flex-1">
            <span className={`block truncate text-[12.5px] leading-tight ${selected ? "font-semibold text-ink" : "font-medium text-ink"}`}>{p.title}</span>
            <span className="block truncate text-[10.5px] leading-tight text-muted">{p.subtitle(state)}</span>
          </span>
        </button>

        {showCredits && (
          <span
            title={item.detail}
            className={`shrink-0 text-[11px] font-medium tabular-nums ${item.isReady ? "text-sec" : "text-warn"}`}
          >
            {item.creditsText}
          </span>
        )}

        <button
          type="button"
          onClick={(e) => { e.stopPropagation(); setOpen(false); onConfigureProvider(p.tab); }}
          title={`Configure ${p.title} in Cloud AI`}
          className="shrink-0 rounded-[6px] border border-strong bg-card px-2 py-0.5 text-[11px] font-medium text-ink shadow-xs cursor-pointer transition-opacity opacity-0 pointer-events-none group-hover:opacity-100 group-hover:pointer-events-auto focus-visible:opacity-100 focus-visible:pointer-events-auto hover:bg-hover"
        >
          {item.actionLabel}
        </button>

        <span
          title={item.detail}
          aria-label={item.isReady ? `${p.title}: ready` : `${p.title}: needs setup`}
          className={`h-[7px] w-[7px] shrink-0 rounded-full ${item.isReady ? "bg-ok" : "bg-warn"}`}
        />

        {selected && <Check aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-cta" />}
      </div>
    );
  };

  return (
    <div ref={containerRef} className="relative flex items-center gap-1.5" role="group" aria-label="Chat execution route">
      <button
        type="button"
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={() => setOpen((v) => !v)}
        className="inline-flex h-[32px] max-w-[260px] items-center gap-2 rounded-[7px] border border-strong bg-card px-2.5 text-[12px] font-medium text-ink cursor-pointer transition-colors hover:bg-hover"
      >
        {activeMeta ? (
          <CloudProviderLogo id={activeMeta.tab} className="h-3.5 w-3.5 shrink-0" />
        ) : (
          <Laptop aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-ok" />
        )}
        <span className="truncate">{activeMeta ? activeMeta.title : "Local AI"}</span>
        {activeState && (
          <span
            aria-hidden="true"
            className={`h-[7px] w-[7px] shrink-0 rounded-full ${activeState.isReady ? "bg-ok" : "bg-warn"}`}
          />
        )}
        <ChevronDown aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-muted" />
      </button>

      {open && (
        <div
          role="dialog"
          aria-label="Choose chat provider"
          className="absolute start-0 top-full z-50 mt-1.5 w-[392px] max-w-[calc(100vw-2rem)] max-h-[min(560px,calc(100vh-140px))] overflow-y-auto rounded-[12px] border border-strong bg-card p-2.5 shadow-[var(--shadow-float)] space-y-2.5"
        >
          {allowsCloud && (
            <div className="flex items-center justify-between gap-2 border-b border-hairline pb-2 px-1">
              <span className="text-[11px] font-semibold uppercase tracking-wide text-muted">Models &amp; Providers</span>
              <label className="inline-flex items-center gap-2 text-[11.5px] font-medium text-sec cursor-pointer select-none">
                <span>Show Credits</span>
                <button
                  type="button"
                  role="switch"
                  aria-checked={showCredits}
                  onClick={toggleShowCredits}
                  className={`relative inline-flex h-[18px] w-[32px] shrink-0 items-center rounded-full transition-colors cursor-pointer ${showCredits ? "bg-cta" : "bg-hover border border-strong"}`}
                >
                  <span className={`inline-block h-[14px] w-[14px] rounded-full bg-card shadow-xs transition-transform ${showCredits ? "translate-x-[15px]" : "translate-x-[1px]"}`} />
                </button>
              </label>
            </div>
          )}

          <div className="space-y-1">
            <p className="px-2 text-[10.5px] font-semibold uppercase tracking-wide text-muted">This PC</p>
            <button
              type="button"
              onClick={() => { onSelectRoute("local"); setOpen(false); }}
              className={`flex w-full items-center gap-2 rounded-[8px] px-2 py-1.5 text-left cursor-pointer transition-colors ${route === "local" ? "bg-active" : "hover:bg-hover"}`}
            >
              <Laptop aria-hidden="true" className="h-4 w-4 shrink-0 text-ok" />
              <span className="min-w-0 flex-1">
                <span className="block truncate text-[12.5px] font-medium text-ink">Local AI</span>
                <span className="block truncate text-[10.5px] text-muted">Answered on this PC · $0 offline</span>
              </span>
              {route === "local" && <Check aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-cta" />}
            </button>
          </div>

          <div className="border-t border-hairline pt-2 space-y-1">
            <p className="px-2 text-[10.5px] font-semibold uppercase tracking-wide text-muted">Private Cloud &amp; zkAPI</p>
            {!allowsCloud ? (
              <div className="flex items-center gap-2 px-2 py-1.5 text-[11.5px] text-sec">
                <Lock aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />
                <span>Cloud routes are off with the Local only profile.</span>
              </div>
            ) : (
              <>
                {privateGroup.map(renderProviderRow)}
                {otherGroup.length > 0 && (
                  <div className="pt-1.5 space-y-1">
                    <p className="px-2 text-[10.5px] font-semibold uppercase tracking-wide text-muted">Other Cloud Providers</p>
                    {otherGroup.map(renderProviderRow)}
                  </div>
                )}
              </>
            )}
          </div>

          <div className="flex items-center justify-between gap-2 border-t border-hairline pt-2 px-1 text-[11.5px]">
            <button type="button" onClick={() => { setOpen(false); onOpenLocalModels(); }} className="text-info hover:underline cursor-pointer">Local Models…</button>
            {allowsCloud && (
              <button type="button" onClick={() => { setOpen(false); onConfigureProvider("wallets"); }} className="text-info hover:underline cursor-pointer">Cloud AI…</button>
            )}
          </div>
        </div>
      )}
    </div>
  );
}
