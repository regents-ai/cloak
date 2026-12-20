export interface AntscanSellerDto {
  address: string
  peerId?: string
  name?: string
  region?: string | null
  onChainReputationScore?: number | null
  trust?: {
    score?: number | null
    washFlagged?: boolean | null
    poolStakeAnts?: number | null
  } | null
}

export interface AntscanOfferDto {
  id: string
  sellerAddress?: string
  peerId?: string
  sellerName?: string
  provider?: string
  service: string
  serviceDisplayName?: string | null
  sellerOnChainReputationScore?: number | null
  inputUsdPerMillion?: number
  outputUsdPerMillion?: number
  cachedInputUsdPerMillion?: number | null
  hasPricedUnits?: boolean
  currentLoad?: number
  maxConcurrency?: number
  lastSeenAtMs?: number
  region?: string | null
  categories?: string[]
  protocols?: string[]
}

export interface AntscanMarketplaceDto {
  status?: string
  updatedAt?: number
  totals?: {
    activePeers?: number
    activeOfferings?: number
    uniqueServices?: number
    sellerCount?: number
  }
  sellers?: AntscanSellerDto[]
  offerings?: AntscanOfferDto[]
}

export interface AntseedBuyerProbeDto {
  running: boolean
  loopbackUrl: string
  peerCount?: number | null
  discovering?: boolean
  models: Array<{ id: string; name?: string | null }>
  deposits?: { watcher?: boolean; status?: { usdcBalance?: string | null } } | null
}

export interface AntseedVerifierStatusDto {
  status: "aligned" | "drifted" | "missing" | "unknown" | "unsafe_path"
  package: string
  pinnedVersion?: string | null
  installedVersion?: string | null
  hostPeerVersion?: string | null
  pluginsDir: string
  repairCommand?: string | null
  detail?: string | null
}

export type AntscanSort = "cost" | "reputation" | "recent"
export type WorkloadPresetId = "quick" | "review" | "batch"

export interface AntseedWorkloadPreset {
  label: string
  input: number
  output: number
}

export const ANTSEED_WORKLOADS: Record<WorkloadPresetId, AntseedWorkloadPreset> = {
  quick: { label: "Quick (8k / 1k)", input: 8_000, output: 1_000 },
  review: { label: "Code review (100k / 10k)", input: 100_000, output: 10_000 },
  batch: { label: "Batch (1M / 250k)", input: 1_000_000, output: 250_000 },
}

export const ANTSEED_OS_CAPABILITY_MATRIX = [
  {
    os: "macOS (Apple Silicon)",
    buyer: "Active (127.0.0.1:8377 + Door)",
    colony: "Built-in (P-256 E2EE + Memory Governor + weight reuse)",
  },
  {
    os: "Windows",
    buyer: "Active (127.0.0.1:8377 + Door + Privacy Shield)",
    colony: "Gated pending AppContainer confinement & drain-stop",
  },
  {
    os: "Linux",
    buyer: "Active (127.0.0.1:8377 + Door + Privacy Shield)",
    colony: "Gated pending bubblewrap/Landlock confinement & drain-stop",
  },
] as const

export const validCount = (v: unknown): v is number => typeof v === "number" && Number.isSafeInteger(v) && v >= 0
export const validRate = (v: unknown): v is number => typeof v === "number" && Number.isFinite(v) && v >= 0

export function routeForOffer(o: AntscanOfferDto): string | null {
  const peer = o.peerId?.trim() ?? ""
  const service = o.service.trim()
  return peer && service ? `${peer}@${service}` : null
}

export function validateAntseedRoute(raw: string): string | null {
  const trimmed = raw.trim()
  if (!trimmed) return "Specify a model or peerId@service route."
  if (/[\s\x00-\x1f]/.test(trimmed)) return "Route must not contain whitespace or control characters."
  const at = trimmed.indexOf("@")
  if (at >= 0) {
    const peer = trimmed.slice(0, at)
    const service = trimmed.slice(at + 1)
    if (!peer || !service || service.includes("@")) return "Pinned route must use peerId@service."
  }
  return null
}

export function isFreeOffer(o: AntscanOfferDto): boolean {
  return o.service.trim() !== ""
    && o.inputUsdPerMillion === 0
    && o.outputUsdPerMillion === 0
    && (o.cachedInputUsdPerMillion ?? 0) === 0
    && (o.hasPricedUnits == null || o.hasPricedUnits === false)
}

export function hasSpareCapacity(o: AntscanOfferDto): boolean {
  return validCount(o.currentLoad) && validCount(o.maxConcurrency) && o.maxConcurrency > 0 && o.currentLoad < o.maxConcurrency
}

export function estimateOfferJobUsd(o: AntscanOfferDto, preset: WorkloadPresetId): number | null {
  if (o.hasPricedUnits === true || !validRate(o.inputUsdPerMillion) || !validRate(o.outputUsdPerMillion)) return null
  const w = ANTSEED_WORKLOADS[preset]
  const usd = (w.input * o.inputUsdPerMillion + w.output * o.outputUsdPerMillion) / 1_000_000
  return Number.isFinite(usd) && usd >= 0 ? usd : null
}

export function formatUsd(rate: number): string {
  return rate > 0 && rate < 0.000001
    ? "<$0.000001"
    : "$" + rate.toLocaleString(undefined, { minimumFractionDigits: 2, maximumFractionDigits: 6 })
}

export function formatOfferPrice(o: AntscanOfferDto): string {
  if (!o.service.trim()) return "Price unknown"
  if (o.hasPricedUnits === true) return "Unit pricing"
  if (isFreeOffer(o)) return "Free"
  if (!validRate(o.inputUsdPerMillion) || !validRate(o.outputUsdPerMillion)) return "Price unknown"
  const c = o.cachedInputUsdPerMillion
  const cached = c != null && validRate(c) ? ` · ${formatUsd(c)} cached` : ""
  return `${formatUsd(o.inputUsdPerMillion)} in · ${formatUsd(o.outputUsdPerMillion)} out${cached} / 1M`
}

export const offerKey = (o: AntscanOfferDto): string => `${o.id}|${o.peerId ?? ""}|${o.provider ?? ""}|${o.service}`

export function buildWashFlaggedSet(sellers: unknown): Set<string> {
  const out = new Set<string>()
  if (!Array.isArray(sellers)) return out
  for (const s of sellers) {
    if (!s || typeof s !== "object") continue
    const rec = s as { address?: unknown; trust?: { washFlagged?: unknown } | null }
    if (rec.trust && typeof rec.trust === "object" && rec.trust.washFlagged && typeof rec.address === "string") {
      out.add(rec.address.toLowerCase())
    }
  }
  return out
}

export function isOfferWashFlagged(offer: { sellerAddress?: unknown }, washSet: ReadonlySet<string>): boolean {
  return typeof offer.sellerAddress === "string" && washSet.has(offer.sellerAddress.toLowerCase())
}

export interface AntscanFilterOptions {
  query: string
  freeOnly: boolean
  spareOnly: boolean
  sortBy: AntscanSort
  workload: WorkloadPresetId
}

export function filterAndSortAntscanOffers(
  offers: readonly AntscanOfferDto[],
  opts: AntscanFilterOptions,
): AntscanOfferDto[] {
  const q = opts.query.trim().toLowerCase()
  const rep = (o: AntscanOfferDto) => (
    typeof o.sellerOnChainReputationScore === "number" && Number.isFinite(o.sellerOnChainReputationScore)
      ? o.sellerOnChainReputationScore
      : -1
  )
  return offers
    .filter((o) => {
      if (opts.freeOnly && !isFreeOffer(o)) return false
      if (opts.spareOnly && !hasSpareCapacity(o)) return false
      if (!q) return true
      return [o.service ?? "", o.serviceDisplayName ?? "", o.sellerName ?? "", o.provider ?? "", o.peerId ?? ""]
        .some((s) => s.toLowerCase().includes(q))
    })
    .sort((a, b) => {
      if (opts.sortBy === "cost") {
        const ca = estimateOfferJobUsd(a, opts.workload) ?? Number.POSITIVE_INFINITY
        const cb = estimateOfferJobUsd(b, opts.workload) ?? Number.POSITIVE_INFINITY
        if (ca !== cb) return ca - cb
      } else if (opts.sortBy === "recent" && (a.lastSeenAtMs ?? 0) !== (b.lastSeenAtMs ?? 0)) {
        return (b.lastSeenAtMs ?? 0) - (a.lastSeenAtMs ?? 0)
      }
      const diff = rep(b) - rep(a)
      return diff !== 0 ? diff : a.id.localeCompare(b.id)
    })
}
