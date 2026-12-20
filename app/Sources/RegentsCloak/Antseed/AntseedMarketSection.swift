import CloakAntseed
import SwiftUI

private typealias Offer = AntseedMarket.Offering

/// Price the same job on every peer. Keep other billing units out of token comparisons.
fileprivate struct Workload: Equatable {
    var input = 100_000
    var output = 10_000
    var cachedPercent = 0

    var valid: Bool { input >= 0 && output >= 0 && (input > 0 || output > 0) }

    func cost(_ offer: Offer) -> Double? {
        guard valid, !offer.hasPricedUnits, offer.inputUsdPerMillion.isFinite, offer.outputUsdPerMillion.isFinite,
              offer.inputUsdPerMillion >= 0, offer.outputUsdPerMillion >= 0 else { return nil }
        let cached = Double(input) * Double(cachedPercent) / 100
        let rate = offer.cachedInputUsdPerMillion ?? offer.inputUsdPerMillion
        guard rate.isFinite, rate >= 0 else { return nil }
        let price = ((Double(input) - cached) * offer.inputUsdPerMillion + cached * rate
            + Double(output) * offer.outputUsdPerMillion) / 1_000_000
        return price.isFinite && price >= 0 ? price : nil
    }
}

extension AntseedMarket.Offering {
    var peerRoute: String? {
        peerId.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? nil : route
    }
    var sellerRoute: String {
        let tail = peerId.trimmingCharacters(in: .whitespacesAndNewlines)
        return tail.isEmpty ? marketSeller : "\(marketSeller) · \(tail.suffix(8))"
    }
    var chat: Bool { !service.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && protocols.contains("openai-chat-completions") }
    var marketTitle: String {
        let name = serviceDisplayName?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if !name.isEmpty { return name }
        let svc = service.trimmingCharacters(in: .whitespacesAndNewlines)
        return svc.isEmpty ? "Unknown model" : svc
    }
    var marketSeller: String {
        let name = sellerName.trimmingCharacters(in: .whitespacesAndNewlines)
        if !name.isEmpty { return name }
        let addr = sellerAddress.trimmingCharacters(in: .whitespacesAndNewlines)
        return addr.isEmpty ? "Unknown seller" : addr
    }
}

private extension Offer {
    var spare: Bool { maxConcurrency > 0 && currentLoad >= 0 && currentLoad < maxConcurrency }
    var capacity: String {
        guard maxConcurrency > 0, currentLoad >= 0 else { return "Capacity unknown" }
        return "\(currentLoad.formatted()) of \(maxConcurrency.formatted()) \(maxConcurrency == 1 ? "slot" : "slots") used"
    }
    var free: Bool { isFree }
    var cleanRegion: String? {
        let r = region?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return r.isEmpty || r.lowercased() == "unknown" ? nil : r
    }
}

fileprivate enum NetworkPage: String, CaseIterable { case offers = "Offers", models = "Models", providers = "Providers" }
fileprivate enum NetworkSort: String, CaseIterable { case cost = "Job cost", reputation = "Reputation", recent = "Last seen" }

fileprivate struct Filter: Equatable {
    var query = "", category = "", provider = "", service = ""
    var free = false, spare = false

    func matches(_ offer: Offer) -> Bool {
        if free && !offer.free || spare && !offer.spare { return false }
        if !provider.isEmpty && provider != offer.sellerAddress { return false }
        if !service.isEmpty && service != offer.service { return false }
        if !category.isEmpty && !offer.categories.contains(where: { $0.trimmingCharacters(in: .whitespacesAndNewlines) == category }) { return false }
        let terms = query.split(whereSeparator: \.isWhitespace)
        if terms.isEmpty { return true }
        let fields = [offer.service, offer.marketTitle, offer.marketSeller, offer.provider, offer.sellerAddress, offer.peerId]
            + offer.categories + offer.protocols
        return terms.allSatisfy { term in fields.contains { $0.localizedCaseInsensitiveContains(String(term)) } }
    }
}

struct AntseedMarketSection: View {
    let mode: AntseedMode
    let settings: AppSettings
    var choose: (AntseedMarket.Offering.Key) -> Void

    struct Browser {
        fileprivate var page = NetworkPage.offers
        fileprivate var sort = NetworkSort.cost
        fileprivate var filter = Filter()
        fileprivate var load = Workload()
        fileprivate var comparison: [Offer.Key] = []
        fileprivate var expanded: Offer.Key?
        fileprivate var editingLoad = false

        mutating func showFreeOffers() {
            page = .offers
            filter = Filter()
            filter.free = true
        }
    }
    @Binding var browser: Browser
    let refresh: () -> Void

    @FocusState private var searchFocused: Bool
    @State private var expandedTagOffers: Set<Offer.Key> = []
    @ScaledMetric(relativeTo: .body) private var iconSide: CGFloat = 24

    var body: some View {
        Section {
            if mode.marketNeedsTor && !mode.loadingMarket {
                if settings.antseedTorUnavailable {
                    let torMsg = settings.effectiveSecurityProfile == .privateCloud
                        ? "Start Tor in Cloak to check Antscan offers, or turn off Tor routing in Settings → Connected Apps → Firewall."
                        : "Start Tor in Cloak to check Antscan offers."
                    InlineStartTorBanner(message: torMsg, settings: settings)
                } else {
                    Text("Refresh to check Antscan offers again.").foregroundStyle(.secondary)
                }
            } else if let failure = mode.marketFailure, !mode.loadingMarket {
                AntseedFailureRow(failure: failure, retry: refresh)
            }
            if let market = mode.market {
                summary(market)
            } else if mode.loadingMarket {
                HStack(spacing: 8) {
                    ProgressView("Loading offers…").controlSize(.small)
                    Spacer()
                    Button("Stop waiting") { mode.cancelMarketRefresh() }.controlSize(.small).fixedSize()
                }
            }
        } header: {
            AntseedAdaptiveRow {
                Text("Network")
            } trailing: {
                TMFlowLayout(spacing: 8) {
                    if mode.loadingMarket {
                        ProgressView().controlSize(.mini).accessibilityLabel("Refreshing")
                        Button("Stop waiting") { mode.cancelMarketRefresh() }.controlSize(.small).fixedSize()
                    }
                    Button("Refresh", systemImage: "arrow.clockwise", action: refresh)
                        .controlSize(.small).fixedSize().disabled(mode.loadingMarket)
                }
            }
        }
        if let market = mode.market {
            let offers = market.offerings
            let sellersByAddress = Dictionary(market.sellers.map { ($0.address.lowercased(), $0) }, uniquingKeysWith: { first, _ in first })
            let pins = browser.comparison.compactMap { key in offers.first { $0.key == key } }
            Section {
                calculator
                if !browser.comparison.isEmpty { comparisonRows(pins) }
            }
            Section {
                controls(market)
                results(offers.filter(browser.filter.matches), sellers: sellersByAddress)
            } footer: {
                VStack(alignment: .leading, spacing: 4) {
                    Text("Prices and load are advertised by peers. A free slot doesn’t guarantee a reply.")
                        .fixedSize(horizontal: false, vertical: true)
                    DownloadSourceLink(url: Antseed.marketEndpoint).environment(\.layoutDirection, .leftToRight)
                }
            }
        }
    }

    private func summary(_ market: AntseedMarket) -> some View {
        let offers = market.offerings
        let freshness = AntseedSnapshotTime(market: market, failed: mode.marketFailure != nil)
        let free = offers.filter(\.free).count
        let spare = offers.filter(\.spare).count
        return VStack(alignment: .leading, spacing: 10) {
            let offerCount = metric("Offers", offers.count, "square.stack.3d.up", .accentColor)
            let modelCount = metric("Models", Set(offers.map(\.service)).count, "cpu", .secondary)
            let providers = metric("Providers", Set(offers.map(\.sellerAddress)).count, "server.rack", .secondary)
            let freeCount = metric("Free", free, "leaf", .green)
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 12) { offerCount; modelCount; providers; freeCount }
                Grid(alignment: .leading) {
                    GridRow { offerCount; modelCount }
                    GridRow { providers; freeCount }
                }
            }
            if !offers.isEmpty {
                bar(Double(spare) / Double(offers.count), tint: .teal)
            }
            AntseedAdaptiveRow {
                Text(verbatim: "\(spare.formatted()) with spare capacity").monospacedDigit()
                    .fixedSize(horizontal: false, vertical: true)
            } trailing: { freshness }.font(.caption).foregroundStyle(.secondary)
            if offers.count < market.totals.activeOfferings {
                let total = market.totals.activeOfferings
                Text(verbatim: "Showing \(offers.count.formatted()) of \(total.formatted()) reported \(total == 1 ? "offer" : "offers"). Counts reflect this snapshot.")
                    .font(.caption).monospacedDigit().foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
        }.padding(.vertical, 4)
    }

    private func bar(_ share: Double, tint: Color) -> some View {
        let clamped = share.isFinite ? min(max(share, 0), 1) : 0
        return GeometryReader { area in
            Capsule().fill(.quaternary).overlay(alignment: .leading) {
                Capsule().fill(tint).frame(width: area.size.width * clamped)
            }
        }.frame(height: 5).accessibilityHidden(true)
    }

    private func metric(_ label: String, _ value: Int, _ icon: String, _ tint: Color) -> some View {
        let shown = value >= 100_000 ? value.formatted(.number.notation(.compactName)) : value.formatted()
        return VStack(alignment: .leading, spacing: 3) {
            Label(label, systemImage: icon).font(.caption).foregroundStyle(.secondary)
            Text(verbatim: shown).font(.system(.title2, design: .rounded, weight: .semibold))
                .monospacedDigit().lineLimit(1).minimumScaleFactor(0.75).foregroundStyle(tint).help(value.formatted())
        }.frame(maxWidth: .infinity, alignment: .leading).accessibilityElement(children: .combine)
    }

    private var calculator: some View {
        DisclosureGroup(isExpanded: $browser.editingLoad) {
            VStack(alignment: .leading, spacing: 8) {
                TMFlowLayout(spacing: 6) {
                    Button("Quick task") { browser.load = Workload(input: 8_000, output: 1_000) }
                    Button("Code review") { browser.load = Workload() }
                    Button("Batch") { browser.load = Workload(input: 1_000_000, output: 250_000) }
                }.controlSize(.small)
                Grid(alignment: .leading, verticalSpacing: 8) {
                    GridRow {
                        Text("Input tokens")
                        TextField("Input tokens", value: $browser.load.input, format: .number).labelsHidden().monospacedDigit().environment(\.layoutDirection, .leftToRight)
                    }
                    GridRow {
                        Text("Output tokens")
                        TextField("Output tokens", value: $browser.load.output, format: .number).labelsHidden().monospacedDigit().environment(\.layoutDirection, .leftToRight)
                    }
                    GridRow {
                        Text("Cached input")
                        Picker("Cached share", selection: $browser.load.cachedPercent) {
                            ForEach([0, 25, 50, 75, 100], id: \.self) { Text("\($0)%").tag($0) }
                        }.labelsHidden().pickerStyle(.menu)
                    }
                }.textFieldStyle(.roundedBorder)
                if !browser.load.valid {
                    Text("Enter nonnegative token counts with at least one token.")
                        .foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                }
                Text("Estimates use the advertised rates before fees. Missing cache rates use the regular input rate. Services billed in other units are priced separately.")
                    .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
        } label: {
            AntseedAdaptiveRow {
                Label("Job cost", systemImage: "function").fontWeight(.medium)
            } trailing: {
                let load = browser.load
                let summary = "\(load.input.formatted()) in · \(load.output.formatted()) out · \(load.cachedPercent)% cached"
                Text(verbatim: summary)
                    .font(.callout).monospacedDigit().foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    private func comparisonRows(_ pins: [Offer]) -> some View {
        let ordered = pins.sorted { (browser.load.cost($0) ?? .infinity) < (browser.load.cost($1) ?? .infinity) }
        let prices = ordered.compactMap(browser.load.cost)
        let maxPrice = prices.max() ?? 0
        return VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text("Compare").fontWeight(.semibold)
                Text(verbatim: "\(browser.comparison.count)/3").monospacedDigit().foregroundStyle(.secondary)
                Spacer()
                Button("Clear") { browser.comparison.removeAll(); searchFocused = true }.controlSize(.small).fixedSize()
            }
            if browser.comparison.count == 3 {
                Text("Unpin an offer to add another.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            if pins.count != browser.comparison.count {
                if mode.marketFailure != nil || mode.loadingMarket {
                    Text("Missing pins stay here until Network can check them again.").font(.caption).fixedSize(horizontal: false, vertical: true)
                } else {
                    Button("Remove unavailable offers") {
                        browser.comparison = pins.map(\.key)
                        searchFocused = true
                    }.controlSize(.small).fixedSize()
                }
            }
            ForEach(ordered, id: \.key) { offer in
                VStack(alignment: .leading, spacing: 4) {
                    let label = Button {
                        browser.filter = Filter(provider: offer.sellerAddress, service: offer.service)
                        browser.expanded = offer.key
                        browser.page = .offers
                    } label: {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(verbatim: offer.marketTitle).lineLimit(2).truncationMode(.middle).help(offer.marketTitle)
                            Text(verbatim: offer.sellerRoute).font(.callout).lineLimit(2).truncationMode(.middle).help(offer.sellerRoute)
                        }.fixedSize(horizontal: false, vertical: true)
                    }.buttonStyle(.link).multilineTextAlignment(.leading)
                    let remove = Button { browser.comparison.removeAll { $0 == offer.key } } label: {
                        Image(systemName: "xmark.circle.fill").foregroundStyle(.secondary).frame(width: iconSide, height: iconSide).contentShape(Rectangle())
                    }.buttonStyle(.plain).accessibilityLabel("Remove \(offer.marketTitle) from \(offer.sellerRoute)")
                    ViewThatFits(in: .horizontal) {
                        HStack(alignment: .top) { label; Spacer(); price(offer); remove }
                        VStack(alignment: .leading, spacing: 4) {
                            label
                            HStack { price(offer); Spacer(); remove }
                        }
                    }
                    if let cost = browser.load.cost(offer), maxPrice > 0 {
                        bar(cost / maxPrice, tint: cost == prices.first ? .teal : .secondary)
                    }
                }
            }
            if let minPrice = prices.first, maxPrice > minPrice {
                Text(verbatim: "\(AntseedFormat.usd(maxPrice - minPrice)) between the lowest and highest job estimates.")
                    .monospacedDigit().foregroundStyle(.secondary).font(.caption).fixedSize(horizontal: false, vertical: true)
            } else if pins.count == 1 {
                Text("Pin another offer to compare costs for this job.").foregroundStyle(.secondary).font(.caption).fixedSize(horizontal: false, vertical: true)
            }
        }.padding(.vertical, 4)
    }

    private func controls(_ market: AntseedMarket) -> some View {
        let categories = Set(market.offerings.flatMap(\.categories).map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }).sorted()
        let browsePicker = Picker("Browse", selection: $browser.page) {
            ForEach(NetworkPage.allCases, id: \.self) { Text($0.rawValue).tag($0) }
        }
        return VStack(alignment: .leading, spacing: 9) {
            ViewThatFits(in: .horizontal) {
                browsePicker.labelsHidden().pickerStyle(.segmented)
                browsePicker.pickerStyle(.menu)
            }
            HStack {
                Image(systemName: "magnifyingglass").foregroundStyle(.secondary)
                TextField("Search", text: $browser.filter.query, prompt: Text("Search offers"))
                    .labelsHidden().textFieldStyle(.plain).focused($searchFocused).accessibilityIdentifier("network.search")
                    .help("Search by model, provider, address or capability")
                if !browser.filter.query.isEmpty {
                    Button { browser.filter.query = ""; searchFocused = true } label: { Image(systemName: "xmark.circle.fill") }
                        .buttonStyle(.plain).foregroundStyle(.secondary).accessibilityLabel("Clear search")
                }
            }.padding(8).background(.quaternary.opacity(0.6), in: RoundedRectangle(cornerRadius: 8))
            AntseedAdaptiveRow { toggles } trailing: { menus(categories) }
            if !browser.filter.provider.isEmpty || !browser.filter.service.isEmpty {
                let seller = market.offerings.first { $0.sellerAddress == browser.filter.provider }
                let chip = [browser.filter.service, seller?.marketSeller ?? browser.filter.provider].filter { !$0.isEmpty }.joined(separator: " · ")
                AntseedAdaptiveRow {
                    Text(verbatim: chip).fontWeight(.medium).lineLimit(2).truncationMode(.middle).help(chip).textSelection(.enabled)
                } trailing: {
                    Button("Show all") {
                        browser.filter.provider = ""; browser.filter.service = ""
                        searchFocused = true
                    }.fixedSize()
                }
            }
        }.controlSize(.small).padding(.vertical, 4)
            .onChange(of: categories, initial: true) {
                if !categories.contains(browser.filter.category) { browser.filter.category = "" }
            }
    }

    private var toggles: some View {
        TMFlowLayout(spacing: 12) {
            Toggle("Free", isOn: $browser.filter.free)
            Toggle("Spare capacity", isOn: $browser.filter.spare)
        }.toggleStyle(.checkbox)
    }

    private func menus(_ categories: [String]) -> some View {
        let cap = Picker("Capability", selection: $browser.filter.category) {
            Text("All capabilities").tag("")
            ForEach(categories, id: \.self) { Text(verbatim: $0).lineLimit(1).truncationMode(.tail).tag($0) }
        }.labelsHidden()
        let sort = Picker("Sort", selection: $browser.sort) {
            ForEach(NetworkSort.allCases, id: \.self) { Text($0.rawValue).tag($0) }
        }.labelsHidden()
        return ViewThatFits(in: .horizontal) {
            HStack { cap.frame(minWidth: 0, maxWidth: 180); sort.fixedSize() }.frame(maxWidth: 320)
            VStack(alignment: .leading, spacing: 6) { cap.frame(minWidth: 0, maxWidth: .infinity, alignment: .leading); sort }
        }
    }

    private func finiteRep(_ score: Double?) -> Double {
        guard let score, score.isFinite else { return -1 }
        return score
    }

    private func ranked(_ a: Offer, _ b: Offer) -> Bool {
        switch browser.sort {
        case .cost:
            let lhs = browser.load.cost(a) ?? .infinity, rhs = browser.load.cost(b) ?? .infinity
            if lhs != rhs { return lhs < rhs }
        case .recent:
            if a.lastSeenAtMs != b.lastSeenAtMs { return a.lastSeenAtMs > b.lastSeenAtMs }
        case .reputation: break
        }
        let lhs = finiteRep(a.sellerOnChainReputationScore), rhs = finiteRep(b.sellerOnChainReputationScore)
        return lhs == rhs ? a.id < b.id : lhs > rhs
    }

    @ViewBuilder private func results(_ matches: [Offer], sellers: [String: AntseedMarket.Seller]) -> some View {
        let sorted = matches.sorted(by: ranked)
        if sorted.isEmpty {
            ContentUnavailableView {
                Label(mode.market?.offerings.isEmpty == true ? "No offers in this snapshot" : "No matches", systemImage: "magnifyingglass")
            } description: {
                Text(mode.market?.offerings.isEmpty == true ? "Refresh to check for new offers." : "Try a shorter name or clear the filters.")
            } actions: {
                if mode.market?.offerings.isEmpty == false {
                    Button("Clear filters") { browser.filter = Filter(); searchFocused = true }
                }
            }
        } else if browser.page == .offers {
            Text(verbatim: "\(matches.count.formatted()) \(matches.count == 1 ? "offer" : "offers") · estimated per job")
                .font(.caption).monospacedDigit().foregroundStyle(.secondary)
            AntseedBoundedList(count: sorted.count, threshold: 10, height: 420, spacing: 6) {
                ForEach(sorted, id: \.key) { offer in
                    offerRow(offer, seller: sellers[offer.sellerAddress.lowercased()])
                    Divider()
                }
            }
        } else {
            let groups = Dictionary(grouping: sorted) { browser.page == .models ? $0.service : $0.sellerAddress }
            let heads = groups.values.compactMap(\.first).sorted(by: ranked)
            let kind = browser.page == .models ? "model" : "provider"
            Text(verbatim: "\(groups.count.formatted()) \(kind)\(groups.count == 1 ? "" : "s") · ranked by \(browser.sort.rawValue.lowercased())")
                .font(.caption).monospacedDigit().foregroundStyle(.secondary)
            AntseedBoundedList(count: heads.count, threshold: 10, height: 420, spacing: 6) {
                ForEach(heads, id: \.key) { offer in
                    let group = groups[browser.page == .models ? offer.service : offer.sellerAddress] ?? []
                    let title = browser.page == .models ? offer.marketTitle : offer.marketSeller
                    let capCount = group.filter(\.spare).count.formatted()
                    let sub = "\(group.count.formatted()) \(group.count == 1 ? "offer" : "offers") · \(capCount) with capacity"
                    Button {
                        browser.filter.service = browser.page == .models ? offer.service : ""
                        browser.filter.provider = browser.page == .providers ? offer.sellerAddress : ""
                        browser.page = .offers
                    } label: {
                        HStack(alignment: .top, spacing: 8) {
                            AntseedAdaptiveRow(alignment: .top) {
                                VStack(alignment: .leading, spacing: 3) {
                                    Text(verbatim: title).fontWeight(.medium).lineLimit(2).truncationMode(.middle).help(title)
                                    Text(verbatim: sub).monospacedDigit().foregroundStyle(.secondary).font(.caption)
                                }.fixedSize(horizontal: false, vertical: true)
                            } trailing: { price(offer) }
                            Image(systemName: "chevron.right")
                                .font(.caption).foregroundStyle(.tertiary).flipsForRightToLeftLayoutDirection(true)
                        }.contentShape(Rectangle())
                    }.buttonStyle(.plain)
                    Divider()
                }
            }
        }
    }

    @ViewBuilder private func price(_ offer: Offer) -> some View {
        if offer.free { CalmStatusLabel("Free", .ready) }
        else if offer.hasPricedUnits { Text("Unit pricing").font(.caption).foregroundStyle(.secondary) }
        else if let cost = browser.load.cost(offer) { Text(verbatim: AntseedFormat.usd(cost)).monospacedDigit().fontWeight(.semibold).lineLimit(1).minimumScaleFactor(0.75).fixedSize() }
        else { Text("—").accessibilityLabel("No estimate") }
    }

    private func offerRow(_ offer: Offer, seller: AntseedMarket.Seller?) -> some View {
        let pinned = browser.comparison.contains(offer.key)
        let selected = browser.expanded == offer.key
        return VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .top, spacing: 10) {
                Button {
                    browser.expanded = selected ? nil : offer.key
                } label: {
                    HStack(alignment: .top, spacing: 10) {
                        Image(systemName: selected ? "chevron.down" : "chevron.right")
                            .font(.caption).foregroundStyle(.secondary)
                            .flipsForRightToLeftLayoutDirection(!selected).padding(.top, 3)
                        AntseedAdaptiveRow(alignment: .top) {
                            VStack(alignment: .leading, spacing: 4) {
                                Text(verbatim: offer.marketTitle)
                                    .fontWeight(.semibold).lineLimit(selected ? nil : 2)
                                    .truncationMode(.middle).help(offer.marketTitle)
                                Text(verbatim: offer.sellerRoute)
                                    .font(.callout).foregroundStyle(.secondary).lineLimit(selected ? nil : 2)
                                    .truncationMode(.middle).help(offer.sellerRoute)
                            }.fixedSize(horizontal: false, vertical: true)
                        } trailing: {
                            VStack(alignment: .leading, spacing: 4) {
                                price(offer)
                                Label { Text(verbatim: offer.capacity).monospacedDigit() } icon: {
                                    Image(systemName: offer.spare ? "circle.fill" : "circle")
                                }.font(.caption).foregroundStyle(.secondary).lineLimit(2)
                            }
                        }
                    }.contentShape(Rectangle())
                }.buttonStyle(.plain).accessibilityHint("Show rates, reputation and route")
                Button {
                    if pinned { browser.comparison.removeAll { $0 == offer.key } } else { browser.comparison.append(offer.key) }
                } label: {
                    Image(systemName: pinned ? "pin.fill" : "pin").frame(width: iconSide, height: iconSide)
                }.buttonStyle(.borderless).disabled(!pinned && browser.comparison.count >= 3)
                    .accessibilityLabel("\(pinned ? "Unpin" : "Compare") \(offer.marketTitle) from \(offer.sellerRoute)")
                    .help(pinned ? "Remove from comparison" : browser.comparison.count >= 3 ? "Unpin an offer first" : "Compare up to three offers")
            }
            if selected { details(offer, seller: seller) }
        }.padding(.vertical, 3)
    }

    private func details(_ offer: Offer, seller: AntseedMarket.Seller?) -> some View {
        let trust = seller?.trust
        let channels = offer.sellerOnChainChannelCount ?? seller?.onChainChannelCount
        let region = offer.cleanRegion ?? {
            let r = seller?.region?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            return r.isEmpty || r.lowercased() == "unknown" ? nil : r
        }()
        let units = (offer.unitPrices ?? [:]).sorted { $0.key < $1.key }
        let tags = offer.categories.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        let showAllTags = expandedTagOffers.contains(offer.key)
        let visibleTags = showAllTags ? tags : Array(tags.prefix(6))

        return VStack(alignment: .leading, spacing: 8) {
            if !offer.hasPricedUnits {
                LabeledContent("Input") { Text(verbatim: AntseedFormat.usd(offer.inputUsdPerMillion)).monospacedDigit() }
                LabeledContent("Cached") { Text(verbatim: offer.cachedInputUsdPerMillion.map(AntseedFormat.usd) ?? "—").monospacedDigit() }
                LabeledContent("Output") { Text(verbatim: AntseedFormat.usd(offer.outputUsdPerMillion)).monospacedDigit() }
                Text("Per million tokens, before fees.").foregroundStyle(.secondary)
            } else if !units.isEmpty {
                ForEach(units, id: \.key) { unitName, range in
                    let formatted: String = switch (range.minUsd, range.maxUsd) {
                    case (let lo?, let hi?) where lo == hi: AntseedFormat.usd(lo)
                    case (let lo?, let hi?): "\(AntseedFormat.usd(lo)) – \(AntseedFormat.usd(hi))"
                    case (let lo?, nil): AntseedFormat.usd(lo)
                    case (nil, let hi?): AntseedFormat.usd(hi)
                    default: "—"
                    }
                    AntseedKeyValueRow(
                        title: unitName.replacingOccurrences(of: "_", with: " ").capitalized,
                        value: formatted,
                        allowTruncation: false
                    ).monospacedDigit()
                }
            }
            if trust?.washFlagged == true {
                CalmStatusLabel("Wash-activity flagged", .attention)
            }
            LabeledContent("Reputation") {
                let score = (trust?.score ?? offer.sellerOnChainReputationScore).flatMap { $0.isFinite ? $0 : nil }
                Text(verbatim: score?.formatted(.number.precision(.fractionLength(0...2))) ?? "Unrated").monospacedDigit()
            }
            if let ver = trust?.verification {
                let same = max(0, ver.sameCount ?? 0), diff = max(0, ver.diffCount ?? 0)
                if same > 0 || diff > 0 { AntseedKeyValueRow(title: "Verification", value: "\(same.formatted()) matched · \(diff.formatted()) differed").monospacedDigit() }
            }
            if let stake = trust?.poolStakeAnts, stake.isFinite, stake > 0 {
                LabeledContent("Pool stake") {
                    Text(verbatim: "\(stake.formatted(.number.precision(.fractionLength(0...2)))) ANTS").monospacedDigit()
                }
            }
            if let micros = trust?.usageLastEpochUsdcMicros, micros.isFinite, micros > 0 {
                LabeledContent("Last epoch volume") {
                    Text(verbatim: AntseedFormat.usd(micros / 1_000_000)).monospacedDigit()
                }
            }
            if let channels, channels > 0 {
                LabeledContent("On-chain channels") { Text(verbatim: channels.formatted()).monospacedDigit() }
            }
            if let region {
                AntseedKeyValueRow(title: "Region", value: region)
            }
            LabeledContent("Last seen") {
                if let seen = Antseed.saneEpochDate(ms: offer.lastSeenAtMs) {
                    Text(seen, format: .dateTime.month().day().hour().minute()).monospacedDigit()
                } else { Text("Unknown") }
            }
            if mode.market?.offerings.contains(where: { $0.service == offer.service && $0.sellerAddress != offer.sellerAddress }) == true {
                Button("See other sellers for this model") {
                    browser.filter = Filter(service: offer.service)
                    browser.expanded = nil
                }.buttonStyle(.link)
            }
            if !tags.isEmpty {
                TMFlowLayout(spacing: 6) {
                    Text(verbatim: visibleTags.joined(separator: " · "))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    if tags.count > 6 {
                        Button(showAllTags ? "Show fewer" : "+\((tags.count - 6).formatted()) more") {
                            if showAllTags { expandedTagOffers.remove(offer.key) } else { expandedTagOffers.insert(offer.key) }
                        }.buttonStyle(.link).font(.caption).monospacedDigit().fixedSize()
                    }
                }
            }
            let route = offer.peerRoute
            if route == nil {
                Text("Model only. The seller and price can change.").foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Text(verbatim: route ?? offer.service).font(.caption.monospaced()).textSelection(.enabled)
                .environment(\.layoutDirection, .leftToRight)
                .fixedSize(horizontal: false, vertical: true)
            TMFlowLayout(spacing: 8) {
                Button(route == nil ? "Copy model" : "Copy route") { _ = Clipboard.copy(route ?? offer.service) }
                    .fixedSize().disabled(offer.service.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                if offer.chat {
                    Button(mode.marketFailure == nil ? "Review in Use" : "Refresh offers") {
                        if mode.marketFailure == nil { choose(offer.key) } else { refresh() }
                    }.buttonStyle(.cloakProminent).fixedSize().disabled(mode.loadingMarket)
                }
            }.controlSize(.small)
        }.font(.callout).padding(.leading, 18).padding(.bottom, 4)
    }
}

struct AntseedSnapshotTime: View {
    let market: AntseedMarket
    let failed: Bool

    var body: some View {
        let date = Antseed.saneEpochDate(ms: market.updatedAt)
        TimelineView(.periodic(from: .now, by: 60)) { tick in
            let stale = failed || (date.map { tick.date.timeIntervalSince($0) >= 600 } ?? true)
            TMFlowLayout(spacing: 4) {
                HStack(spacing: 4) {
                    Image(systemName: "clock")
                    if let date {
                        Text(stale ? "Last known" : "Snapshot").fixedSize(horizontal: false, vertical: true)
                        Text(date, format: .dateTime.month().day().hour().minute()).monospacedDigit().fixedSize(horizontal: false, vertical: true)
                    } else { Text("Time unknown").fixedSize(horizontal: false, vertical: true) }
                }
                if stale {
                    AntseedDot()
                    CalmStatusLabel("Stale", .attention)
                }
            }
        }
    }
}
