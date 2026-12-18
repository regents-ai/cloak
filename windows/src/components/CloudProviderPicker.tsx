import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Check, ChevronDown, Laptop, Lock } from "lucide-react";
import { DOOR_ROUTE_META, routeAllowedInProfile, type AppStateSnapshot, type ChainBalanceSummaryDto, type DoorRoute, type OrbioSuiteStatusDto, type Phase3RuntimeStatusDto, type ProviderCredentialsStatusDto, type VeniceCreditBalanceDto } from "../types/cloak";
import { cloakIpc } from "../lib/ipc";
import { useDismissOnOutsideOrEscape, useLocalStorageState, useSeqGuard } from "../lib/hooks";
import type { CloudProviderTab } from "../lib/navigation";
import { CLOUD_PROVIDERS, evaluateCloudProviderState, type OgOpgLite, type OgStatusLite } from "../lib/cloudPickerState";
import { CloudProviderLogo } from "./ProviderLogos";
import { Switch } from "./Controls";

const SHOW_CREDITS_KEY = "sh.regents.cloak.pickerShowCredits";
const ROW_CLS = "flex items-center gap-2 rounded-[8px] px-2 py-1.5 transition-colors";
const GROUP_HDR = "px-2 text-[10.5px] font-semibold uppercase tracking-wide text-muted";
const CFG_BTN = "shrink-0 rounded-[6px] border border-strong bg-card px-2 py-0.5 text-[11px] font-medium text-ink shadow-xs cursor-pointer transition-opacity opacity-0 pointer-events-none group-hover:opacity-100 group-hover:pointer-events-auto focus-visible:opacity-100 focus-visible:pointer-events-auto hover:bg-hover";
const TRIGGER_CLS = "inline-flex h-[32px] max-w-[260px] items-center gap-2 rounded-[7px] border border-strong bg-card px-2.5 text-[12px] font-medium text-ink cursor-pointer transition-colors hover:bg-hover";
const MENU_CLS = "absolute start-0 top-full z-50 mt-1.5 w-[392px] max-w-[calc(100vw-2rem)] max-h-[min(560px,calc(100vh-140px))] overflow-y-auto rounded-[12px] border border-strong bg-card p-2.5 shadow-[var(--shadow-float)] space-y-2.5";
const ROW_BTN_CLS = "flex min-w-0 flex-1 items-center gap-2 text-left cursor-pointer disabled:opacity-45 disabled:cursor-not-allowed";
const ReadyDot = ({ ready, title, label }: { ready: boolean; title?: string; label?: string }) => (
  <span title={title} aria-hidden={label ? undefined : true} aria-label={label} className={`h-[7px] w-[7px] shrink-0 rounded-full ${ready ? "bg-ok" : "bg-warn"}`} />
);

export function CloudProviderPicker({ state, route, chatStarted, switchesHere, tempoAvailable, credentialsStatus, phase3Status, onSelectRoute, onConfigureProvider, onOpenLocalModels }: {
  state: AppStateSnapshot; route: DoorRoute; chatStarted: boolean; switchesHere: (target: DoorRoute) => boolean; tempoAvailable: boolean;
  credentialsStatus: ProviderCredentialsStatusDto | null; phase3Status: Phase3RuntimeStatusDto | null;
  onSelectRoute: (target: DoorRoute) => void; onConfigureProvider: (tab: CloudProviderTab) => void; onOpenLocalModels: () => void;
}) {
  const [open, setOpen] = useState(false);
  const [showCredits, setShowCredits] = useLocalStorageState(SHOW_CREDITS_KEY, false, (raw) => raw === "true", String);
  const [meta, setMeta] = useState<{ balances: ChainBalanceSummaryDto | null; veniceCredit: VeniceCreditBalanceDto | null; orbio: OrbioSuiteStatusDto | null; og: OgStatusLite | null; ogOpg: OgOpgLite | null }>({ balances: null, veniceCredit: null, orbio: null, og: null, ogOpg: null });
  const containerRef = useRef<HTMLDivElement | null>(null), metaSeq = useSeqGuard();
  const allowsCloud = state.securityProfile !== "localOnly", isPrivateCloud = state.securityProfile === "privateCloud";

  const refreshCloudMeta = useCallback(async (includeBalances: boolean) => {
    if (!allowsCloud) return;
    const seq = metaSeq.next();
    if (isPrivateCloud) {
      const [orbio, og] = await Promise.all([cloakIpc.orbioAction<OrbioSuiteStatusDto>("status").catch(() => null), cloakIpc.opengradientAction<OgStatusLite>("status").catch(() => null)]);
      if (!metaSeq.isCurrent(seq)) return;
      setMeta((m) => ({ ...m, orbio: orbio ?? m.orbio, og: og ?? m.og }));
      if (includeBalances && og?.walletAddress) {
        void cloakIpc.opengradientAction<OgOpgLite>("opg_status").then((ogOpg) => { if (metaSeq.isCurrent(seq)) setMeta((m) => ({ ...m, ogOpg })); }, () => {});
      }
    }
    if (!includeBalances) return;
    const canVenice = isPrivateCloud && (state.walletTermsAccepted || Boolean(credentialsStatus?.hasVeniceKey));
    const [balances, veniceCredit] = await Promise.all([
      state.walletTermsAccepted ? cloakIpc.getWalletBalances().catch(() => null) : Promise.resolve(null),
      canVenice ? cloakIpc.getVeniceCreditBalance().catch(() => null) : Promise.resolve(null),
    ]);
    if (metaSeq.isCurrent(seq)) setMeta((m) => ({ ...m, balances: balances ?? m.balances, veniceCredit: veniceCredit ?? m.veniceCredit }));
  }, [allowsCloud, isPrivateCloud, state.walletTermsAccepted, credentialsStatus?.hasVeniceKey, metaSeq]);

  useEffect(() => { if (open) void refreshCloudMeta(showCredits); }, [open, showCredits, state.credentialsLocked, refreshCloudMeta]);
  useDismissOnOutsideOrEscape(open, containerRef, () => setOpen(false));
  const closeThen = (fn: () => void) => () => { setOpen(false); fn(); };

  const providers = useMemo(() => CLOUD_PROVIDERS
    .filter((p) => (p.route !== "tempo" || tempoAvailable) && routeAllowedInProfile(p.route, state.securityProfile))
    .map((provider) => ({ provider, item: evaluateCloudProviderState(provider.route, { state, credentialsStatus, phase3Status, ...meta, showCredits }) })),
    [tempoAvailable, state, credentialsStatus, phase3Status, meta, showCredits]);
  const privateGroup = providers.filter(({ provider }) => provider.group === "private"), otherGroup = providers.filter(({ provider }) => provider.group === "other");
  const activeMeta = CLOUD_PROVIDERS.find((p) => p.route === route), activeState = providers.find(({ provider }) => provider.route === route)?.item;

  const renderProviderRow = ({ provider: p, item }: (typeof providers)[number]) => {
    const selected = route === p.route, disabled = p.route === "zkapi" && (state.platform === "linux" || phase3Status?.zkapiSupported === false);
    const opensChat = chatStarted && !selected && !switchesHere(p.route);
    return (
      <div key={p.route} className={`group ${ROW_CLS} ${selected ? "bg-active" : "hover:bg-hover"}`}>
        <button type="button" disabled={disabled} onClick={closeThen(() => onSelectRoute(p.route))} title={disabled ? item.detail : opensChat ? "Opens a new chat" : item.detail} className={ROW_BTN_CLS}>
          <span className="inline-flex h-[18px] w-[18px] shrink-0 items-center justify-center text-ink"><CloudProviderLogo id={p.tab} className="h-[15px] w-[15px]" /></span>
          <span className="min-w-0 flex-1">
            <span className={`block truncate text-[12.5px] leading-tight text-ink ${selected ? "font-semibold" : "font-medium"}`}>{p.title}</span>
            <span className="block truncate text-[10.5px] leading-tight text-muted">{p.subtitle(state)}</span>
          </span>
        </button>
        {showCredits && <span title={item.detail} className={`shrink-0 text-[11px] font-medium tabular-nums ${item.isReady ? "text-sec" : "text-warn"}`}>{item.creditsText}</span>}
        <button type="button" title={`Configure ${p.title} in Cloud AI`} className={CFG_BTN} onClick={(e) => { e.stopPropagation(); setOpen(false); onConfigureProvider(p.tab); }}>{item.actionLabel}</button>
        <ReadyDot ready={item.isReady} title={item.detail} label={item.isReady ? `${p.title}: ready` : `${p.title}: needs setup`} />
        {selected && <Check aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-cta" />}
      </div>
    );
  };

  return (
    <div ref={containerRef} className="relative flex items-center gap-1.5" role="group" aria-label="Chat execution route">
      <button type="button" aria-haspopup="menu" aria-expanded={open} onClick={() => setOpen((v) => !v)} className={TRIGGER_CLS}>
        {activeMeta ? <CloudProviderLogo id={activeMeta.tab} className="h-3.5 w-3.5 shrink-0" /> : route === "local" && <Laptop aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-ok" />}
        <span className="truncate">{activeMeta?.title ?? DOOR_ROUTE_META[route].label}</span>
        {activeState && <ReadyDot ready={activeState.isReady} />}
        <ChevronDown aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-muted" />
      </button>
      {open && (
        <div role="dialog" aria-label="Choose chat provider" className={MENU_CLS}>
          {allowsCloud && (
            <div className="flex items-center justify-between gap-2 border-b border-hairline pb-2 px-1">
              <span className="text-[11px] font-semibold uppercase tracking-wide text-muted">Models &amp; Providers</span>
              <div className="inline-flex items-center gap-2 text-[11.5px] font-medium text-sec"><span>Show Credits</span><Switch label="Show Credits" checked={showCredits} onChange={setShowCredits} /></div>
            </div>
          )}
          <button type="button" onClick={closeThen(() => onSelectRoute("local"))} className={`w-full text-left cursor-pointer ${ROW_CLS} ${route === "local" ? "bg-active" : "hover:bg-hover"}`}>
            <Laptop aria-hidden="true" className="h-4 w-4 shrink-0 text-ink" />
            <span className="min-w-0 flex-1">
              <span className="block truncate text-[12.5px] font-medium text-ink">Local AI</span>
              <span dir="auto" className="block text-[10.5px] text-muted">{state.localServerUrl ? "This server may forward requests." : "Built-in model on this PC · $0 offline"}</span>
            </span>
            {route === "local" && <Check aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-cta" />}
          </button>
          <div className="border-t border-hairline pt-2 space-y-1">
            <p className={GROUP_HDR}>Private Cloud</p>
            {!allowsCloud ? (
              <div className="flex items-center gap-2 px-2 py-1.5 text-[11.5px] text-sec"><Lock aria-hidden="true" className="h-3.5 w-3.5 shrink-0" /><span>Cloud AI is off in Local PC only mode.</span></div>
            ) : <>
              {privateGroup.map(renderProviderRow)}
              {otherGroup.length > 0 && <div className="pt-1.5 space-y-1"><p className={GROUP_HDR}>Other Cloud Providers</p>{otherGroup.map(renderProviderRow)}</div>}
            </>}
          </div>
          <div className="flex items-center justify-between gap-2 border-t border-hairline pt-2 px-1 text-[11.5px]">
            <button type="button" onClick={closeThen(onOpenLocalModels)} className="text-info hover:underline cursor-pointer">Local Models…</button>
            {allowsCloud && <button type="button" onClick={closeThen(() => onConfigureProvider("wallets"))} className="text-info hover:underline cursor-pointer">Cloud AI…</button>}
          </div>
        </div>
      )}
    </div>
  );
}
