import { useCallback, useEffect, useLayoutEffect, useState, type ReactNode } from "react";
import { Briefcase, RefreshCw } from "lucide-react";
import { cloakIpc, plural } from "../lib/ipc";
import { errText, formatDateTime } from "../lib/format";
import { usePolling, useSeqGuard } from "../lib/hooks";
import { platformLabel } from "../lib/platform";
import { ArkhaiView } from "./ArkhaiView";
import { PearlView } from "./PearlView";
import { YukonView } from "./YukonView";
import { moveTabFocus, type LocalWorkTab } from "../lib/navigation";
import { formatCount, type AppStateSnapshot, type Phase3RuntimeStatusDto } from "../types/cloak";
import { CopySnippet } from "../components/Controls";
import { OutsideLink } from "../components/Feedback";
import { SendToPrivateModal } from "../components/SendToPrivateModal";
import { IntegrationLogo } from "../components/ProviderLogos";
import { TaskmarketWorkbench } from "../components/TaskmarketWorkbench";
import { AlertBanner, SectionCard } from "../components/primitives";

const Row = ({ cls = "", children }: { cls?: string; children: ReactNode }) => <div className={`flex flex-wrap items-center justify-between gap-2 ${cls}`}>{children}</div>;
const Btn = ({ id, primary, sm, disabled, title, ariaLabel, cls = "", onClick, children }: { id?: string; primary?: boolean; sm?: boolean; disabled?: boolean; title?: string; ariaLabel?: string; cls?: string; onClick: () => void; children: ReactNode }) => (
  <button type="button" dir="auto" data-testid={id} disabled={disabled} title={title} aria-label={ariaLabel} onClick={onClick} className={`${primary ? "cloak-btn-primary" : "cloak-btn-secondary"} ${sm ? "py-1 text-[11.5px]" : ""} ${cls}`}>{children}</button>
);

export function LocalWorkView({
  state,
  phase3Status,
  requestedTab,
  setTab,
  chatAvailable,
  onOpenGeneral,
  onOpenFunds,
  onOpenApps,
  onOpenModels,
  onOpenCloud,
  onOpenLocalModels,
  onDisableOfflineSession,
  onSwitchToCloudAllowed,
  onOpenInChat,
  onStartTor,
  onAnnounce,
}: {
  state: AppStateSnapshot;
  phase3Status: Phase3RuntimeStatusDto | null;
  requestedTab?: { tab: LocalWorkTab; seq: number } | null;
  setTab: (tab: LocalWorkTab) => void;
  chatAvailable: boolean;
  onOpenGeneral: () => void;
  onOpenFunds: () => void;
  onOpenApps?: () => void;
  onOpenModels?: () => void;
  onOpenCloud?: () => void;
  onOpenLocalModels?: () => void;
  onDisableOfflineSession?: () => void;
  onSwitchToCloudAllowed?: () => void;
  onOpenInChat: (promptSeed: string, source?: "taskmarket") => void;
  onStartTor: () => void;
  onAnnounce: (msg: string) => void;
}) {
  const tab = requestedTab?.tab ?? "taskmarket";
  type Antscan = Awaited<ReturnType<typeof cloakIpc.fetchAntscanMarketplace>>;
  const [antscan, setAntscan] = useState<Antscan | null>(null);
  const [antscanBusy, setAntscanBusy] = useState(false), [antscanErr, setAntscanErr] = useState<string | null>(null);
  const [antscanQuery, setAntscanQuery] = useState(""),
    [antscanFreeOnly, setAntscanFreeOnly] = useState(false),
    [antscanTick, setAntscanTick] = useState(() => Date.now());
  const [darkbloomSendOpen, setDarkbloomSendOpen] = useState(false);
  const antscanAllowed = !state.offlineSessionEnforced && state.securityProfile === "privateCloud";
  const antscanSeq = useSeqGuard();

  useLayoutEffect(() => {
    setAntscanBusy(false);
    if (tab === "antseed") setAntscanTick(Date.now());
    return antscanSeq.invalidate;
  }, [antscanSeq, tab, antscanAllowed, state.activeProjectId, state.firewallSnapshot.tokenTor]);

  const loadAntscan = useCallback(async () => {
    const request = antscanSeq.next();
    setAntscanBusy(true);
    try {
      const next = await cloakIpc.fetchAntscanMarketplace();
      if (!antscanSeq.isCurrent(request)) return;
      if (!Array.isArray(next?.offerings) || typeof next.updatedAt !== "number" ||
          !Number.isFinite(next.updatedAt) || next.updatedAt <= 0 || next.updatedAt > Date.now() + 300_000) {
        setAntscanErr("Antscan could not confirm current offers.");
      } else if (next.offerings.some((o) => !o || typeof o.id !== "string" || !o.id.trim() ||
          typeof o.service !== "string" || [o.peerId, o.serviceDisplayName, o.sellerName, o.provider]
            .some((value) => value != null && typeof value !== "string"))) {
        setAntscanErr("Antscan returned an unreadable offer. Try refreshing again.");
      } else if (antscan?.updatedAt != null && next.updatedAt < antscan.updatedAt) {
        setAntscanErr("Antscan returned an older snapshot.");
      } else if (next.status !== "live") {
        setAntscan((previous) => previous ?? next);
        setAntscanErr("Antscan could not confirm current offers.");
      } else {
        setAntscan(next);
        setAntscanErr(null);
        setAntscanTick(Date.now());
      }
    } catch (e) {
      if (antscanSeq.isCurrent(request)) setAntscanErr(errText(e) || "Antscan is unavailable.");
    } finally {
      if (antscanSeq.isCurrent(request)) setAntscanBusy(false);
    }
  }, [antscanSeq, antscan?.updatedAt]);

  useEffect(() => {
    if (tab === "antseed" && antscanAllowed && !antscan && !antscanBusy && !antscanErr) void loadAntscan();
  }, [tab, antscanAllowed, antscan, antscanBusy, antscanErr, loadAntscan]);
  usePolling(tab === "antseed", 60_000, () => setAntscanTick(Date.now()));

  const tabBtn = (id: LocalWorkTab, label: string) => (
    <button
      type="button"
      role="tab"
      data-testid={`cloak-tm-tab-${id}`}
      aria-selected={tab === id}
      tabIndex={tab === id ? 0 : -1}
      onClick={() => setTab(id)}
      className={
        "inline-flex items-center gap-1.5 rounded-[6px] px-3 py-1.5 text-[12.5px] font-medium cursor-pointer "
        + (tab === id
          ? "bg-cta text-cta-text shadow-[0_1px_2px_rgba(0,0,0,0.14)]"
          : "text-sec hover:bg-hover hover:text-ink")
      }
    >
      <IntegrationLogo id={id} className="h-3.5 w-3.5 shrink-0" />
      <span>{label}</span>
    </button>
  );

  return (
    <div className={`mx-auto ${tab === "taskmarket" ? "max-w-6xl" : "max-w-4xl"} space-y-4 pb-10 select-text`}>
      <Row cls="gap-3">
        <div className="min-w-0">
          <h1 className="flex items-center gap-2 text-[19px] font-semibold tracking-tight">
            <Briefcase aria-hidden="true" className="h-5 w-5 shrink-0" />
            Local Work
          </h1>
          <p dir="auto" className="text-[12.5px] text-sec">Unified local earning, supervised tasks, and local agent harness workflows.</p>
        </div>
        <div role="tablist" onKeyDown={moveTabFocus} aria-label="Local Work modules" className="flex min-w-0 max-w-full flex-wrap items-center gap-1 rounded-[8px] border border-hairline bg-subtle p-1">
          {tabBtn("darkbloom", "Darkbloom")}{tabBtn("antseed", "Antseed")}{tabBtn("taskmarket", "Taskmarket")}
          {tabBtn("arkhai", "Arkhai SCM")}{tabBtn("yukon", "Yukon")}{tabBtn("pearl", "Pearl")}
        </div>
      </Row>

      {tab === "antseed" && (() => {
        const q = antscanQuery.trim().toLowerCase();
        type Offer = NonNullable<Antscan["offerings"]>[number];
        const validCount = (value: unknown): value is number => typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
        const routeFor = (o: Offer) => {
          const peer = o.peerId?.trim(), service = o.service.trim();
          return peer && service ? `${peer}@${service}` : null;
        };
        const offers = antscan?.offerings ?? [];
        const routeCounts = new Map<string, number>();
        for (const offer of offers) {
          const route = routeFor(offer);
          if (route) routeCounts.set(route, (routeCounts.get(route) ?? 0) + 1);
        }
        const isFreeOffer = (o: Offer) => o.service.trim() !== "" && o.inputUsdPerMillion === 0 && o.outputUsdPerMillion === 0 &&
          (o.cachedInputUsdPerMillion ?? 0) === 0 && (o.hasPricedUnits == null || o.hasPricedUnits === false);
        const validRate = (rate: unknown): rate is number => typeof rate === "number" && Number.isFinite(rate) && rate >= 0;
        const usd = (rate: number) =>
          rate > 0 && rate < 0.000001
            ? "<$0.000001"
            : "$" + rate.toLocaleString(undefined, { maximumFractionDigits: 12 });
        const price = (o: Offer) => {
          if (!o.service.trim()) return "Price unknown";
          if (o.hasPricedUnits === true) return "Unit pricing";
          if (isFreeOffer(o)) return "Free";
          const { inputUsdPerMillion: input, outputUsdPerMillion: output, cachedInputUsdPerMillion: cached } = o;
          if (
            !validRate(input) ||
            !validRate(output) ||
            (cached != null && !validRate(cached)) ||
            (o.hasPricedUnits != null && o.hasPricedUnits !== false)
          )
            return "Price unknown";
          return `${usd(input)} in · ${usd(output)} out${cached == null ? "" : ` · ${usd(cached)} cached`} per 1M`;
        };
        const allFiltered = offers.filter((o) => {
          if (antscanFreeOnly && !isFreeOffer(o)) return false;
          if (!q) return true;
          return [
            o.service ?? "",
            o.serviceDisplayName ?? "",
            o.sellerName ?? "",
            o.provider ?? "",
            o.peerId ?? "",
          ].some((s) => s.toLowerCase().includes(q));
        });
        const filtered = allFiltered.slice(0, 60);
        const ageMins = Math.max(0, Math.floor((antscanTick - (antscan?.updatedAt ?? antscanTick)) / 60_000));
        const stale = Boolean(antscan && (!antscanAllowed || antscanErr || ageMins >= 10));
        return (
          <div className="space-y-4">
            <SectionCard
              className="max-sm:px-[8px]"
              title="Antscan Network"
              icon={<IntegrationLogo id="antseed" className="h-4 w-4 shrink-0" />}
              subtitle={`Antseed provider & model index · Read-only on ${platformLabel(state.platform)}.`}
              badge={stale ? <span className="text-[12px] font-semibold text-warn [overflow-wrap:anywhere]">Last known</span> : undefined}
              actions={
                <Btn sm disabled={antscanBusy || !antscanAllowed} onClick={() => void loadAntscan()}>
                  <RefreshCw aria-hidden="true" className={`mr-1 inline h-3.5 w-3.5 ${antscanBusy ? "animate-spin" : ""}`} />
                  Refresh
                </Btn>
              }
              >
              {!antscanAllowed && (
                <AlertBanner
                  tone="warn"
                  title={
                    state.offlineSessionEnforced
                      ? "Offline Session is on"
                      : "Cloud connections disabled"
                  }
                  actions={
                    <Btn primary sm onClick={onOpenGeneral}>
                      Open Settings…
                    </Btn>
                  }
                >
                  <p dir="auto">
                    {state.offlineSessionEnforced ? (
                      "Turn off Offline Session to browse live Antscan offers."
                    ) : (
                      <>
                        Switch Allowed connections to <strong>Cloud allowed</strong> to browse
                        live Antscan offers.
                      </>
                    )}
                  </p>
                </AlertBanner>
              )}
              {antscanErr && (
                <AlertBanner
                  tone="err"
                  title="Couldn't refresh Antscan"
                  actions={
                    <Btn
                      sm
                      disabled={antscanBusy || !antscanAllowed}
                      onClick={() => void loadAntscan()}
                    >
                      Retry
                    </Btn>
                  }
                >
                  <p dir="auto">{antscanErr}</p>
                </AlertBanner>
              )}
              <div className="flex flex-wrap items-center gap-2">
                <input
                  type="search"
                  value={antscanQuery}
                  onChange={(e) => setAntscanQuery(e.target.value)}
                  placeholder="Filter offers"
                  title="Model, provider, seller, or peer ID"
                  aria-label="Filter Antscan offers"
                  className="cloak-input min-w-0 basis-44 grow"
                />
                <label className="inline-flex items-center gap-1.5 text-[12px] cursor-pointer">
                  <input
                    type="checkbox"
                    checked={antscanFreeOnly}
                    onChange={(e) => setAntscanFreeOnly(e.target.checked)}
                  />
                  Free offers only
                </label>
                <OutsideLink href="https://antscan.co/" label="Open Antscan" />
              </div>
              {antscan && <p dir="auto" className="text-[11.5px] text-sec tabular-nums [overflow-wrap:anywhere]">
                {validCount(antscan.totals?.activeOfferings) ? plural(antscan.totals.activeOfferings, "offer", "offers")
                  : `${plural(offers.length, "offer", "offers")} listed`}
                {validCount(antscan.totals?.uniqueServices) && ` · ${plural(antscan.totals.uniqueServices, "model", "models")}`}
                {validCount(antscan.totals?.sellerCount) && ` · ${plural(antscan.totals.sellerCount, "seller", "sellers")}`}
                {allFiltered.length > filtered.length && ` · Showing ${filtered.length} of ${formatCount(allFiltered.length)} matches`}
                {` · ${stale ? "Last known" : "Updated"} ${formatDateTime(antscan.updatedAt, { dateStyle: "medium", timeStyle: "short" })}`}
              </p>}
              {filtered.some(routeFor) && (
                <p dir="auto" className="text-[12px] text-sec">
                  A copied route identifies the peer and model. It doesn&rsquo;t lock in a provider or price.
                </p>
              )}
              {antscanBusy && !antscan ? <p dir="auto" role="status" className="text-[12px] text-sec">Loading Antscan offers…</p>
                : !antscan ? null
                : filtered.length === 0 ? (
                  <p dir="auto" className="text-[12px] text-sec">
                    {offers.length ? "No offers match your filter." : "No offers listed."}
                  </p>
                )
                : <div className="divide-y divide-hairline max-h-[26rem] overflow-y-auto pr-1">{filtered.map((o) => {
                    const isFree = isFreeOffer(o);
                    const route = routeFor(o);
                    const shared = route ? routeCounts.get(route) ?? 0 : 0;
                    const load = validCount(o.currentLoad) && validCount(o.maxConcurrency) && o.maxConcurrency > 0
                      ? ` · Load ${formatCount(o.currentLoad)}/${formatCount(o.maxConcurrency)}` : "";
                    return (
                      <div key={JSON.stringify([o.id, o.peerId, o.provider, o.service])} className="space-y-1.5 py-2 text-[12px]">
                        <div className="flex flex-wrap items-center justify-between gap-2">
                          <div className="min-w-0 basis-40 grow [overflow-wrap:anywhere]">
                            <p dir="auto" className="font-semibold">
                              {o.serviceDisplayName?.trim() ||
                                o.service.trim() ||
                                "Unknown service"}
                            </p>
                            <p dir="auto" className="text-[11px] text-sec">
                              {o.sellerName?.trim() || "Seller"}
                              {o.provider ? ` · ${o.provider}` : ""}
                              {load}
                            </p>
                          </div>
                          <span
                            dir="ltr"
                            className={`text-[11.5px] font-medium tabular-nums [overflow-wrap:anywhere] ${isFree ? "text-ok" : "text-sec"}`}
                          >
                            {price(o)}
                          </span>
                        </div>
                        {route ? (
                          <div dir="ltr" className="[&>div]:flex-wrap [&_code]:basis-32 max-sm:[&>div]:px-[6px] max-sm:[&_button]:px-[6px] max-sm:[&_svg]:size-[14px]">
                            {stale && <p className="text-[11px] text-sec">Last known route</p>}
                            {shared > 1 && <p className="text-[12px] text-warn">{formatCount(shared)} offers share this route.</p>}
                            <CopySnippet
                              key={`${route}:${antscan.updatedAt}:${stale}`}
                              multiline
                              label={stale ? "last known route" : "route"}
                              value={route}
                              onCopied={onAnnounce}
                            />
                          </div>
                        ) : <p dir="auto" className="text-[11px] text-sec">Route unavailable. The peer ID or service is missing.</p>}
                      </div>
                    );
                  })}</div>}
            </SectionCard>
          </div>
        );
      })()}

      {tab === "arkhai" && (
        <ArkhaiView state={state} chatAvailable={chatAvailable} openChat={onOpenInChat} onAnnounce={onAnnounce} />
      )}

      {tab === "yukon" && (
        <YukonView
          state={state} phase3Status={phase3Status} chatAvailable={chatAvailable}
          onOpenGeneral={onOpenGeneral} onStartTor={onStartTor} onOpenFunds={onOpenFunds}
          onOpenApps={onOpenApps} onOpenModels={onOpenModels} onOpenCloud={onOpenCloud}
          onOpenInChat={(draft) => onOpenInChat(draft)} onAnnounce={onAnnounce}
        />
      )}

      {tab === "pearl" && (
        <PearlView state={state} phase3Status={phase3Status} onOpenGeneral={onOpenGeneral} onStartTor={onStartTor} onAnnounce={onAnnounce} />
      )}

      {tab === "darkbloom" && (
        <SectionCard title="Darkbloom Idle Earn" subtitle="Apple Silicon Mac only">
          <AlertBanner tone="info" title={`Running on ${platformLabel(state.platform)}`}><p dir="auto">Darkbloom Idle Earn runs on Apple Silicon Macs inside Regents Cloak for macOS. Switch to <strong>Taskmarket</strong> for supervised local tasks on this computer.</p></AlertBanner>
          <div className="flex flex-wrap items-center gap-3 text-[12.5px]">
            <OutsideLink href="https://darkbloom.dev" label="Learn about Darkbloom" />
            <Btn onClick={() => setDarkbloomSendOpen(true)}>Deposit into Private Funds…</Btn>
            <Btn primary onClick={() => setTab("taskmarket")}>Open Taskmarket</Btn>
          </div>
        </SectionCard>
      )}

      {tab === "taskmarket" && (
        <TaskmarketWorkbench
          state={state}
          phase3Status={phase3Status}
          chatAvailable={chatAvailable}
          onOpenGeneral={onOpenGeneral}
          onOpenFunds={onOpenFunds}
          onOpenLocalModels={onOpenLocalModels}
          onDisableOfflineSession={onDisableOfflineSession}
          onSwitchToCloudAllowed={onSwitchToCloudAllowed}
          onOpenInChat={onOpenInChat}
          onStartTor={onStartTor}
          onAnnounce={onAnnounce}
        />
      )}

      <SendToPrivateModal
        open={darkbloomSendOpen}
        initialSourceKind="darkbloom"
        torRunning={phase3Status?.torState === "running"}
        securityProfile={state.offlineSessionEnforced ? "localOnly" : state.securityProfile}
        platform={state.platform}
        onClose={() => setDarkbloomSendOpen(false)}
        onStartTor={onStartTor}
        onOpenGeneral={onOpenGeneral}
        onCompleted={() => onOpenFunds()}
        onAnnounce={onAnnounce}
      />
    </div>
  );
}
