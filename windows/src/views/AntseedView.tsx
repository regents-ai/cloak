import { useCallback, useEffect, useLayoutEffect, useMemo, useState, type ReactNode } from "react"
import { MessageSquare, Pin, RefreshCw, ShieldCheck, Wallet } from "lucide-react"
import { cloakIpc, plural } from "../lib/ipc"
import { errText, formatDateTime } from "../lib/format"
import { usePolling, useSeqGuard } from "../lib/hooks"
import { platformLabel } from "../lib/platform"
import {
  ANTSEED_OS_CAPABILITY_MATRIX, ANTSEED_WORKLOADS, buildWashFlaggedSet, estimateOfferJobUsd,
  filterAndSortAntscanOffers, formatOfferPrice, formatUsd, hasSpareCapacity, isFreeOffer,
  isOfferWashFlagged, offerKey, routeForOffer, validCount,
  type AntscanMarketplaceDto, type AntscanSort, type AntseedBuyerProbeDto,
  type AntseedVerifierStatusDto, type WorkloadPresetId,
} from "../lib/antseed"
import { formatCount, type AppStateSnapshot } from "../types/cloak"
import { CopySnippet, StatusPill } from "../components/Controls"
import { OutsideLink } from "../components/Feedback"
import { IntegrationLogo } from "../components/ProviderLogos"
import { AlertBanner, SectionCard, SubtlePanel } from "../components/primitives"

const ActionBtn = ({ primary, disabled, onClick, children }: {
  primary?: boolean
  disabled?: boolean
  onClick: () => void
  children: ReactNode
}) => (
  <button
    type="button"
    disabled={disabled}
    onClick={onClick}
    className={`${primary ? "cloak-btn-primary" : "cloak-btn-secondary"} py-1 text-[11.5px]`}
  >{children}</button>
)

export function AntseedView({ state, onOpenGeneral, onStartTor, onOpenFunds, onAnnounce }: {
  state: AppStateSnapshot
  onOpenGeneral: () => void
  onStartTor: () => void
  onOpenFunds: () => void
  onAnnounce: (msg: string) => void
}) {
  const [antscan, setAntscan] = useState<AntscanMarketplaceDto | null>(null)
  const [antscanBusy, setAntscanBusy] = useState(false)
  const [antscanErr, setAntscanErr] = useState<string | null>(null)
  const [query, setQuery] = useState("")
  const [freeOnly, setFreeOnly] = useState(false)
  const [spareOnly, setSpareOnly] = useState(false)
  const [sortBy, setSortBy] = useState<AntscanSort>("cost")
  const [workload, setWorkload] = useState<WorkloadPresetId>("review")
  const [pinnedKeys, setPinnedKeys] = useState<string[]>([])
  const [tick, setTick] = useState(() => Date.now())
  const [buyer, setBuyer] = useState<AntseedBuyerProbeDto | null>(null)
  const [buyerBusy, setBuyerBusy] = useState(false)
  const [buyerErr, setBuyerErr] = useState<string | null>(null)
  const [verifier, setVerifier] = useState<AntseedVerifierStatusDto | null>(null)
  const [repairBusy, setRepairBusy] = useState(false)
  const [confirmRepairPin, setConfirmRepairPin] = useState<string | null>(null)
  const [repairMsg, setRepairMsg] = useState<{ ok: boolean; text: string } | null>(null)

  const marketSeq = useSeqGuard()
  const buyerSeq = useSeqGuard()
  const verifierSeq = useSeqGuard()
  const marketAllowed = !state.offlineSessionEnforced && state.securityProfile !== "localOnly"
  const buyerAllowed = !state.offlineSessionEnforced && state.securityProfile === "privateCloud"
  const viaTor = state.securityProfile === "anonCloud" || state.firewallSnapshot.tokenTor

  useLayoutEffect(() => {
    setAntscanBusy(false)
    setBuyerBusy(false)
    setRepairBusy(false)
    setConfirmRepairPin(null)
    if (!buyerAllowed) {
      setBuyer(null)
      setBuyerErr(null)
      setRepairMsg(null)
    }
    if (!marketAllowed) setAntscanErr(null)
    setTick(Date.now())
    return () => {
      marketSeq.invalidate()
      buyerSeq.invalidate()
      verifierSeq.invalidate()
    }
  }, [marketSeq, buyerSeq, verifierSeq, marketAllowed, buyerAllowed, state.activeProjectId, state.firewallSnapshot.tokenTor])

  const loadAntscan = useCallback(async () => {
    if (!marketAllowed) return
    const req = marketSeq.next()
    setAntscanBusy(true)
    try {
      const next = await cloakIpc.fetchAntscanMarketplace()
      if (!marketSeq.isCurrent(req)) return
      const updatedAt = next?.updatedAt
      if (!Array.isArray(next?.offerings) || typeof updatedAt !== "number"
        || !Number.isFinite(updatedAt) || updatedAt <= 0 || updatedAt > Date.now() + 300_000) {
        setAntscanErr("Antscan could not confirm current offers.")
      } else if (next.offerings.some((o) => !o || typeof o.id !== "string" || !o.id.trim()
        || typeof o.service !== "string"
        || [o.peerId, o.serviceDisplayName, o.sellerName, o.provider].some((v) => v != null && typeof v !== "string"))) {
        setAntscanErr("Antscan returned an unreadable offer. Try refreshing again.")
      } else if (antscan?.updatedAt != null && updatedAt < antscan.updatedAt) {
        setAntscanErr("Antscan returned an older snapshot.")
      } else if (next.status !== "live") {
        setAntscan((prev) => prev ?? next)
        setAntscanErr("Antscan could not confirm current offers.")
      } else {
        setAntscan(next)
        setAntscanErr(null)
        setTick(Date.now())
      }
    } catch (e) {
      if (marketSeq.isCurrent(req)) setAntscanErr(errText(e) || "Antscan is unavailable.")
    } finally {
      if (marketSeq.isCurrent(req)) setAntscanBusy(false)
    }
  }, [marketAllowed, marketSeq, antscan?.updatedAt])

  const probeBuyer = useCallback(async () => {
    if (!buyerAllowed) {
      setBuyer(null)
      setBuyerErr(null)
      return
    }
    const req = buyerSeq.next()
    setBuyerBusy(true)
    try {
      const res = await cloakIpc.probeAntseedBuyer()
      if (!buyerSeq.isCurrent(req)) return
      setBuyer(res)
      setBuyerErr(null)
    } catch (e) {
      if (buyerSeq.isCurrent(req)) setBuyerErr(errText(e) || "Could not probe Antseed buyer.")
    } finally {
      if (buyerSeq.isCurrent(req)) setBuyerBusy(false)
    }
  }, [buyerAllowed, buyerSeq])

  const checkVerifier = useCallback(async () => {
    const req = verifierSeq.next()
    try {
      const st = await cloakIpc.inspectAntseedVerifier()
      if (verifierSeq.isCurrent(req)) setVerifier(st)
    } catch {
      if (verifierSeq.isCurrent(req)) setVerifier(null)
    }
  }, [verifierSeq])

  const runVerifierRepair = useCallback(async (pin: string) => {
    if (!buyerAllowed) return
    const req = verifierSeq.next()
    setRepairBusy(true)
    setConfirmRepairPin(null)
    setRepairMsg(null)
    try {
      const updated = await cloakIpc.repairAntseedVerifier(pin)
      if (!verifierSeq.isCurrent(req)) return
      setVerifier(updated)
      setRepairMsg({ ok: true, text: `Verified ${updated.package}@${pin}. Restart the buyer with --require-verifier.` })
    } catch (e) {
      if (verifierSeq.isCurrent(req)) setRepairMsg({ ok: false, text: errText(e) || "Verifier repair failed." })
    } finally {
      if (verifierSeq.isCurrent(req)) setRepairBusy(false)
    }
  }, [buyerAllowed, verifierSeq])

  useEffect(() => { if (marketAllowed && !antscan && !antscanBusy && !antscanErr) void loadAntscan() },
    [marketAllowed, antscan, antscanBusy, antscanErr, loadAntscan])
  useEffect(() => { if (buyerAllowed && !buyer && !buyerBusy && !buyerErr) void probeBuyer() },
    [buyerAllowed, buyer, buyerBusy, buyerErr, probeBuyer])
  useEffect(() => { void checkVerifier() }, [checkVerifier])
  usePolling(true, 60_000, () => setTick(Date.now()))

  const offers = antscan?.offerings ?? []
  const washSet = useMemo(() => buildWashFlaggedSet(antscan?.sellers), [antscan?.sellers])
  const routeCounts = useMemo(() => {
    const counts = new Map<string, number>()
    for (const o of offers) {
      const r = routeForOffer(o)
      if (r) counts.set(r, (counts.get(r) ?? 0) + 1)
    }
    return counts
  }, [offers])
  const filtered = useMemo(
    () => filterAndSortAntscanOffers(offers, { query, freeOnly, spareOnly, sortBy, workload }),
    [offers, query, freeOnly, spareOnly, sortBy, workload],
  )
  const pinnedOffers = useMemo(
    () => pinnedKeys.map((k) => offers.find((o) => offerKey(o) === k)).filter((o): o is NonNullable<typeof o> => Boolean(o)),
    [pinnedKeys, offers],
  )
  const ageMins = Math.max(0, Math.floor((tick - (antscan?.updatedAt ?? tick)) / 60_000))
  const stale = Boolean(antscan && (!marketAllowed || antscanErr || ageMins >= 10))
  const togglePin = (key: string) => setPinnedKeys((prev) => (
    prev.includes(key) ? prev.filter((k) => k !== key) : prev.length < 3 ? [...prev, key] : prev
  ))
  const refreshIcon = (spin: boolean) => (
    <RefreshCw aria-hidden="true" className={`mr-1 inline h-3.5 w-3.5 ${spin ? "animate-spin" : ""}`} />
  )
  const offerCountLabel = `${formatCount(filtered.length)} matching ${filtered.length === 1 ? "offer" : "offers"}`

  return (
    <div className="space-y-4">
      <SectionCard
        title="Antseed P2P Buyer"
        icon={<IntegrationLogo id="antseed" className="h-4 w-4 shrink-0" />}
        subtitle={`Loopback proxy (127.0.0.1:8377) via Privacy Shield & spend caps on ${platformLabel(state.platform)}.`}
        badge={<StatusPill tone={buyer?.running ? "green" : "neutral"}>{buyer?.running ? "Buyer live" : "Offline"}</StatusPill>}
        actions={(
          <div className="flex flex-wrap items-center gap-1.5">
            <ActionBtn disabled={buyerBusy || !buyerAllowed} onClick={() => { void probeBuyer(); void checkVerifier() }}>
              {refreshIcon(buyerBusy)}Check Buyer
            </ActionBtn>
            <ActionBtn primary disabled={!buyerAllowed} onClick={() => void cloakIpc.openNewChat("antseed")}>
              <MessageSquare aria-hidden="true" className="mr-1 inline h-3.5 w-3.5" />Open in Chat
            </ActionBtn>
            <ActionBtn onClick={onOpenFunds}>
              <Wallet aria-hidden="true" className="mr-1 inline h-3.5 w-3.5" />Private Funds…
            </ActionBtn>
          </div>
        )}
      >
        {!buyerAllowed && (
          <AlertBanner
            tone="warn"
            title="Cloud allowed required for P2P buying"
            actions={<ActionBtn primary onClick={onOpenGeneral}>Open Settings…</ActionBtn>}
          >
            <p dir="auto">
              Antseed P2P buyer connects directly over P2P outside Tor and requires <strong>Cloud allowed</strong> with Offline Session off.
            </p>
          </AlertBanner>
        )}
        {buyerErr && <AlertBanner tone="err" title="Buyer check failed"><p dir="auto">{buyerErr}</p></AlertBanner>}
        {repairMsg && (
          <AlertBanner tone={repairMsg.ok ? "ok" : "err"} title={repairMsg.ok ? "Pinned verifier repaired" : "Verifier repair failed"}>
            <p dir="auto">{repairMsg.text}</p>
          </AlertBanner>
        )}
        {verifier && (verifier.status === "drifted" || verifier.status === "missing" || verifier.status === "unsafe_path") && (
          <AlertBanner
            tone="warn"
            title={verifier.status === "drifted"
              ? `Peer verifier drifted (${verifier.installedVersion ?? "?"} → ${verifier.pinnedVersion ?? "?"})`
              : verifier.status === "missing"
                ? `Pinned verifier not installed (${verifier.pinnedVersion ?? "?"})`
                : "Unsafe ~/.antseed/plugins folder"}
            actions={verifier.pinnedVersion && verifier.status !== "unsafe_path" ? (
              <div className="flex flex-wrap gap-1.5">
                {confirmRepairPin === verifier.pinnedVersion ? (
                  <>
                    <ActionBtn
                      primary
                      disabled={repairBusy || !buyerAllowed}
                      onClick={() => void runVerifierRepair(verifier.pinnedVersion!)}
                    >
                      {repairBusy ? "Repairing…" : "Confirm & Repair"}
                    </ActionBtn>
                    <ActionBtn disabled={repairBusy} onClick={() => setConfirmRepairPin(null)}>Cancel</ActionBtn>
                  </>
                ) : (
                  <ActionBtn primary disabled={repairBusy || !buyerAllowed} onClick={() => setConfirmRepairPin(verifier.pinnedVersion!)}>
                    {repairBusy ? "Repairing…" : `Repair Verifier (${verifier.pinnedVersion})…`}
                  </ActionBtn>
                )}
              </div>
            ) : undefined}
          >
            <p dir="auto">{verifier.detail}</p>
            {verifier.repairCommand && (
              <CopySnippet label="pinned repair command" value={verifier.repairCommand} onCopied={onAnnounce} />
            )}
          </AlertBanner>
        )}
        {buyer?.running ? (
          <SubtlePanel className="space-y-2 text-[12px]">
            <div className="flex flex-wrap items-center gap-x-4 gap-y-1 tabular-nums">
              <span><strong>Peers:</strong> {buyer.peerCount ?? "—"}</span>
              <span><strong>Discovered models:</strong> {formatCount(buyer.models.length)}</span>
              {buyer.deposits?.status?.usdcBalance && <span><strong>Base USDC:</strong> {buyer.deposits.status.usdcBalance}</span>}
            </div>
            {buyer.models.length > 0 && (
              <div className="flex flex-wrap gap-1.5">
                {buyer.models.slice(0, 12).map((m) => (
                  <span key={m.id} className="rounded border border-hairline bg-surface px-2 py-0.5 font-mono-cloak text-[11px]">
                    {m.id}
                  </span>
                ))}
              </div>
            )}
            <p className="text-[11px] text-sec">
              Serving peers decrypt prompts on their device. Privacy Shield scrubs secrets and PII before sending.
            </p>
          </SubtlePanel>
        ) : buyerAllowed && (
          <SubtlePanel className="space-y-2 text-[12px]">
            <p dir="auto" className="text-sec">
              No local buyer on <code>http://127.0.0.1:8377/v1</code>. Install and start the CLI, then click <strong>Check Buyer</strong>:
            </p>
            <CopySnippet label="install & start command" value="npm install -g @antseed/cli && antseed buyer start" onCopied={onAnnounce} />
          </SubtlePanel>
        )}
      </SectionCard>

      <SectionCard
        className="max-sm:px-[8px]"
        title="Antscan Network Explorer"
        subtitle={`Peer offer index · ${viaTor ? "Tor SOCKS5" : "Direct HTTPS"} · ${offerCountLabel}`}
        badge={stale
          ? <StatusPill tone="amber">Last known</StatusPill>
          : <StatusPill tone={viaTor ? "green" : "neutral"}>{viaTor ? "Via Tor" : "Direct HTTPS"}</StatusPill>}
        actions={(
          <ActionBtn disabled={antscanBusy || !marketAllowed} onClick={() => void loadAntscan()}>
            {refreshIcon(antscanBusy)}Refresh
          </ActionBtn>
        )}
      >
        {!marketAllowed && (
          <AlertBanner
            tone="warn"
            title={state.offlineSessionEnforced ? "Offline Session is on" : "Local only profile active"}
            actions={<ActionBtn primary onClick={onOpenGeneral}>Open Settings…</ActionBtn>}
          >
            <p dir="auto">
              Choose <strong>Anon Cloud (Tor)</strong> or <strong>Cloud allowed</strong> with Offline Session off to browse Antscan offers.
            </p>
          </AlertBanner>
        )}
        {antscanErr && (
          <AlertBanner
            tone="err"
            title="Couldn't refresh Antscan"
            actions={(
              <div className="flex flex-wrap gap-1.5">
                {viaTor && marketAllowed && <ActionBtn onClick={onStartTor}>Start Tor</ActionBtn>}
                <ActionBtn disabled={antscanBusy || !marketAllowed} onClick={() => void loadAntscan()}>Retry</ActionBtn>
              </div>
            )}
          >
            <p dir="auto">{antscanErr}</p>
          </AlertBanner>
        )}
        <div className="flex flex-wrap items-center gap-2">
          <input
            type="search" value={query} onChange={(e) => setQuery(e.target.value)}
            placeholder="Search model, seller, provider, or peer ID" aria-label="Filter Antscan offers"
            className="cloak-input min-w-0 basis-48 grow"
          />
          <select aria-label="Sort Antscan offers" value={sortBy} className="cloak-input text-[12px]"
            onChange={(e) => setSortBy(e.target.value as AntscanSort)}>
            <option value="cost">Sort: Job cost</option>
            <option value="reputation">Sort: Reputation</option>
            <option value="recent">Sort: Last seen</option>
          </select>
          <select aria-label="Job cost preset" value={workload} className="cloak-input text-[12px]"
            onChange={(e) => setWorkload(e.target.value as WorkloadPresetId)}>
            {(Object.keys(ANTSEED_WORKLOADS) as WorkloadPresetId[]).map((id) => (
              <option key={id} value={id}>{ANTSEED_WORKLOADS[id].label}</option>
            ))}
          </select>
          <label className="inline-flex items-center gap-1.5 text-[12px] cursor-pointer">
            <input type="checkbox" checked={freeOnly} onChange={(e) => setFreeOnly(e.target.checked)} />Free
          </label>
          <label className="inline-flex items-center gap-1.5 text-[12px] cursor-pointer">
            <input type="checkbox" checked={spareOnly} onChange={(e) => setSpareOnly(e.target.checked)} />Spare capacity
          </label>
          <OutsideLink href="https://antscan.co/" label="Antscan" />
        </div>
        {antscan && (
          <p dir="auto" className="text-[11.5px] text-sec tabular-nums">
            {validCount(antscan.totals?.activeOfferings)
              ? plural(antscan.totals.activeOfferings, "offer", "offers")
              : `${plural(offers.length, "offer", "offers")} listed`}
            {validCount(antscan.totals?.uniqueServices) && ` · ${plural(antscan.totals.uniqueServices, "model", "models")}`}
            {validCount(antscan.totals?.sellerCount) && ` · ${plural(antscan.totals.sellerCount, "seller", "sellers")}`}
            {` · ${stale ? "Last known" : "Updated"} ${formatDateTime(antscan.updatedAt, { dateStyle: "medium", timeStyle: "short" })}`}
          </p>
        )}
        {pinnedOffers.length > 0 && (
          <SubtlePanel className="space-y-2 text-[12px]">
            <div className="flex items-center justify-between gap-2">
              <span className="font-semibold">Compare ({pinnedOffers.length}/3) · {ANTSEED_WORKLOADS[workload].label}</span>
              <ActionBtn onClick={() => setPinnedKeys([])}>Clear</ActionBtn>
            </div>
            <div className="grid gap-2 sm:grid-cols-3">
              {pinnedOffers.map((o) => {
                const est = estimateOfferJobUsd(o, workload)
                const jobCost = isFreeOffer(o) ? "Free ($0.00)" : est != null ? `${formatUsd(est)} / job` : formatOfferPrice(o)
                return (
                  <div key={offerKey(o)} className="rounded border border-hairline bg-surface p-2 space-y-1">
                    <p className="font-semibold truncate">{o.serviceDisplayName?.trim() || o.service}</p>
                    <p className="text-[11px] text-sec truncate">{o.sellerName?.trim() || "Seller"}</p>
                    <p className="font-mono-cloak text-[11.5px] font-semibold tabular-nums">{jobCost}</p>
                  </div>
                )
              })}
            </div>
          </SubtlePanel>
        )}
        {antscanBusy && !antscan ? <p role="status" className="text-[12px] text-sec">Loading Antscan offers…</p>
          : !antscan ? null : filtered.length === 0 ? (
            <p className="text-[12px] text-sec">{offers.length ? "No offers match your filter." : "No offers listed."}</p>
          ) : (
            <div className="divide-y divide-hairline max-h-[28rem] overflow-y-auto pr-1">
              {filtered.map((o) => {
                const key = offerKey(o)
                const isFree = isFreeOffer(o)
                const route = routeForOffer(o)
                const shared = route ? routeCounts.get(route) ?? 0 : 0
                const est = estimateOfferJobUsd(o, workload)
                const pinned = pinnedKeys.includes(key)
                const wash = isOfferWashFlagged(o, washSet)
                const cap = validCount(o.currentLoad) && validCount(o.maxConcurrency) && o.maxConcurrency > 0
                  ? `${formatCount(o.currentLoad)}/${formatCount(o.maxConcurrency)} slots` : null
                const jobText = isFree ? "Free" : est != null ? `${formatUsd(est)} / job` : formatOfferPrice(o)
                return (
                  <div key={key} className="space-y-1.5 py-2.5 text-[12px]">
                    <div className="flex flex-wrap items-start justify-between gap-2">
                      <div className="min-w-0 basis-44 grow [overflow-wrap:anywhere]">
                        <div className="flex flex-wrap items-center gap-1.5">
                          <span className="font-semibold">{o.serviceDisplayName?.trim() || o.service.trim() || "Unknown service"}</span>
                          {wash && <StatusPill tone="amber">Wash flagged</StatusPill>}
                          {hasSpareCapacity(o) && <StatusPill tone="green">Spare capacity</StatusPill>}
                        </div>
                        <p className="text-[11px] text-sec tabular-nums">
                          {o.sellerName?.trim() || "Seller"}
                          {o.provider ? ` · ${o.provider}` : ""}
                          {cap ? ` · ${cap}` : ""}
                          {typeof o.sellerOnChainReputationScore === "number" ? ` · Rep ${o.sellerOnChainReputationScore.toFixed(1)}` : ""}
                        </p>
                      </div>
                      <div className="flex items-center gap-2 shrink-0">
                        <div className="text-right tabular-nums" dir="ltr">
                          <p className={`text-[11.5px] font-semibold ${isFree ? "text-ok" : ""}`}>{jobText}</p>
                          {!isFree && <p className="text-[10.5px] text-sec">{formatOfferPrice(o)}</p>}
                        </div>
                        <button
                          type="button" aria-label={pinned ? "Unpin offer" : "Pin offer to compare"}
                          disabled={!pinned && pinnedKeys.length >= 3} onClick={() => togglePin(key)}
                          className={`cloak-btn-secondary p-1 ${pinned ? "text-cta" : ""}`}
                          title={pinned ? "Remove from comparison" : "Compare up to 3 offers"}
                        ><Pin aria-hidden="true" className="h-3.5 w-3.5" /></button>
                      </div>
                    </div>
                    {route ? (
                      <div dir="ltr" className="[&>div]:flex-wrap [&_code]:basis-32">
                        {shared > 1 && (
                          <p className="text-[11px] text-warn">{formatCount(shared)} offers share this peerId@service route.</p>
                        )}
                        <CopySnippet
                          key={`${route}:${antscan.updatedAt}:${stale}`} multiline
                          label={stale ? "last known route" : "route"} value={route} onCopied={onAnnounce}
                        />
                      </div>
                    ) : <p className="text-[11px] text-sec">Route unavailable (missing peer ID or service).</p>}
                  </div>
                )
              })}
            </div>
          )}
      </SectionCard>

      <SectionCard
        title="Colony & Local Serving — 3-OS Capability Matrix"
        icon={<ShieldCheck aria-hidden="true" className="h-4 w-4 text-sec" />}
        subtitle="Honest platform status for Serve-to-Earn hosting and memory coordination."
      >
        <div className="divide-y divide-hairline text-[12px]">
          {ANTSEED_OS_CAPABILITY_MATRIX.map((row) => (
            <div key={row.os} className="grid gap-1 py-2 sm:grid-cols-3">
              <span className="font-semibold">{row.os}</span>
              <span className="text-sec">{row.buyer}</span>
              <span className="text-sec">{row.colony}</span>
            </div>
          ))}
        </div>
      </SectionCard>
    </div>
  )
}
