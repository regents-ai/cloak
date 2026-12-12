import CloakAntseed
import SwiftUI

private typealias Offer = AntseedMarket.Offering

/// Price the same job on every peer. Keep per-item offers out of token comparisons.
fileprivate struct Workload {
    var input = 100_000
    var output = 10_000
    var cachedPercent = 0

    var valid: Bool { input >= 0 && output >= 0 && (input > 0 || output > 0) }

    func cost(_ offer: Offer) -> Double? {
        guard valid, !offer.hasPricedUnits, offer.inputUsdPerMillion >= 0, offer.outputUsdPerMillion >= 0 else { return nil }
        let cached = Double(input) * Double(cachedPercent) / 100
        let rate = offer.cachedInputUsdPerMillion ?? offer.inputUsdPerMillion
        guard rate >= 0 else { return nil }
        let price = ((Double(input) - cached) * offer.inputUsdPerMillion + cached * rate
            + Double(output) * offer.outputUsdPerMillion) / 1_000_000
        return price.isFinite && price >= 0 ? price : nil
    }
}

extension AntseedMarket.Offering {
    struct Key: Equatable {
        let id, seller, peer, service: String
    }
    var key: Key { Key(id: id, seller: sellerAddress, peer: peerId, service: service) }
    var sellerRoute: String { "\(marketSeller) · \(peerId.suffix(8))" }
    var chat: Bool { protocols.contains("openai-chat-completions") }
    var marketTitle: String {
        let name = serviceDisplayName?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return name.isEmpty ? service : name
    }
    var marketSeller: String {
        let name = sellerName.trimmingCharacters(in: .whitespacesAndNewlines)
        return name.isEmpty ? sellerAddress : name
    }
}

private extension Offer {
    var spare: Bool { maxConcurrency > 0 && currentLoad >= 0 && currentLoad < maxConcurrency }
    var capacity: String {
        guard maxConcurrency > 0, currentLoad >= 0 else { return "Capacity unknown" }
        return "\(currentLoad.formatted()) of \(maxConcurrency.formatted()) \(maxConcurrency == 1 ? "slot" : "slots") used"
    }
    var free: Bool { isFree && (cachedInputUsdPerMillion ?? 0) == 0 }
}

private func usd(_ value: Double) -> String {
    if value > 0, value < 0.000001 { return "<$0.000001" }
    return value.formatted(.currency(code: "USD").precision(.fractionLength(2...6)))
}

fileprivate enum NetworkPage: String, CaseIterable { case offers = "Offers", models = "Models", providers = "Providers" }
fileprivate enum NetworkSort: String, CaseIterable { case cost = "Job cost", reputation = "Reputation", recent = "Last seen" }

fileprivate struct Filter {
    var query = "", category = "", provider = "", service = ""
    var free = false, spare = false

    func matches(_ offer: Offer) -> Bool {
        if free && !offer.free || spare && !offer.spare { return false }
        if !provider.isEmpty && provider != offer.sellerAddress { return false }
        if !service.isEmpty && service != offer.service { return false }
        if !category.isEmpty && !offer.categories.contains(category) { return false }
        let terms = query.split(whereSeparator: \.isWhitespace)
        if terms.isEmpty { return true }
        let fields = [offer.service, offer.marketTitle, offer.marketSeller, offer.provider, offer.sellerAddress, offer.peerId]
            + offer.categories + offer.protocols
        return terms.allSatisfy { term in fields.contains { $0.localizedCaseInsensitiveContains(String(term)) } }
    }
}

struct AntseedMarketSection: View {
    let mode: AntseedMode
    var choose: (AntseedMarket.Offering.Key) -> Void

    struct Browser {
        fileprivate var page = NetworkPage.offers
        fileprivate var sort = NetworkSort.cost
        fileprivate var filter = Filter()
        fileprivate var load = Workload()
        fileprivate var comparison: [Offer.Key] = []
        fileprivate var expanded: Offer.Key?
        fileprivate var limit = 20
        fileprivate var editingLoad = false
    }
    @Binding var browser: Browser
    let refresh: () -> Void

    var body: some View {
        Section {
            if let failure = mode.marketFailure, !mode.loadingMarket {
                AntseedFailureRow(failure: failure, retry: refresh)
            }
            if let market = mode.market {
                summary(market)
            } else if mode.loadingMarket {
                ProgressView("Loading offers…").controlSize(.small)
            }
        } header: {
            HStack {
                Text("Network")
                Spacer()
                if mode.loadingMarket { ProgressView().controlSize(.mini).accessibilityLabel("Refreshing") }
                Button("Refresh", systemImage: "arrow.clockwise", action: refresh)
                    .controlSize(.small).disabled(mode.loadingMarket)
            }
        }
        if let market = mode.market {
            let offers = market.offerings
            let pins = browser.comparison.compactMap { key in offers.first { $0.key == key } }
            Section {
                calculator
                if !browser.comparison.isEmpty { comparisonRows(pins) }
            }
            Section {
                controls(market)
                results(offers.filter(browser.filter.matches))
            } footer: {
                VStack(alignment: .leading, spacing: 4) {
                    Text("Prices and load are advertised by peers. A free slot doesn’t guarantee a reply.")
                    DownloadSourceLink(url: Antseed.marketEndpoint)
                }
            }
        }
    }

    private func summary(_ market: AntseedMarket) -> some View {
        let offers = market.offerings
        let date = Date(timeIntervalSince1970: Double(market.updatedAt) / 1_000)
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
            ViewThatFits(in: .horizontal) {
                HStack { Text("\(spare) with spare capacity"); Spacer(); freshness(date) }
                VStack(alignment: .leading) { Text("\(spare) with spare capacity"); freshness(date) }
            }.font(.caption).foregroundStyle(.secondary)
            if offers.count < market.totals.activeOfferings {
                Text("Showing \(offers.count) of \(market.totals.activeOfferings) reported offers. Counts reflect this snapshot.")
                    .font(.caption).foregroundStyle(.secondary)
            }
        }.padding(.vertical, 4)
    }

    private func bar(_ share: Double, tint: Color) -> some View {
        GeometryReader { area in
            Capsule().fill(.quaternary).overlay(alignment: .leading) {
                Capsule().fill(tint).frame(width: area.size.width * share)
            }
        }.frame(height: 5).accessibilityHidden(true)
    }

    private func freshness(_ date: Date) -> some View {
        HStack(spacing: 4) {
            Image(systemName: "clock")
            if date.timeIntervalSince1970 > 0 {
                Text(mode.marketFailure == nil ? "Snapshot" : "Last available")
                Text(date, format: .dateTime.month().day().hour().minute())
            } else { Text("Time unknown") }
        }.fixedSize()
    }

    private func metric(_ label: String, _ value: Int, _ icon: String, _ tint: Color) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            Label(label, systemImage: icon).font(.caption).foregroundStyle(.secondary)
            Text(value, format: .number).font(.system(.title2, design: .rounded, weight: .semibold))
                .monospacedDigit().foregroundStyle(tint)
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
                        TextField("Input tokens", value: $browser.load.input, format: .number).labelsHidden()
                    }
                    GridRow {
                        Text("Output tokens")
                        TextField("Output tokens", value: $browser.load.output, format: .number).labelsHidden()
                    }
                    GridRow {
                        Text("Cached input")
                        Picker("Cached share", selection: $browser.load.cachedPercent) {
                            ForEach([0, 25, 50, 75, 100], id: \.self) { Text("\($0)%").tag($0) }
                        }.labelsHidden().pickerStyle(.menu)
                    }
                }.textFieldStyle(.roundedBorder)
                if !browser.load.valid { Text("Enter nonnegative token counts with at least one token.").foregroundStyle(.orange) }
                Text("Estimates use the advertised rates before fees. Missing cache rates use the regular input rate. Per-item services are priced separately.")
                    .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
        } label: {
            let title = Label("Job cost", systemImage: "function").fontWeight(.medium)
            let terms = Text("\(browser.load.input) in · \(browser.load.output) out · \(browser.load.cachedPercent)% cached")
                .font(.callout).monospacedDigit().foregroundStyle(.secondary)
            ViewThatFits(in: .horizontal) {
                HStack { title; Spacer(); terms }
                VStack(alignment: .leading) { title; terms }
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
                Text("\(browser.comparison.count)/3").foregroundStyle(.secondary)
                Spacer()
                Button("Clear") { browser.comparison.removeAll() }.controlSize(.small)
            }
            if browser.comparison.count == 3 {
                Text("Unpin an offer to add another.").font(.caption).foregroundStyle(.secondary)
            }
            if pins.count != browser.comparison.count {
                if mode.marketFailure != nil || mode.loadingMarket {
                    Text("Missing pins stay here until Network can check them again.").font(.caption)
                } else {
                    Button("Remove unavailable offers") { browser.comparison = pins.map(\.key) }.controlSize(.small)
                }
            }
            ForEach(ordered) { offer in
                VStack(alignment: .leading, spacing: 4) {
                    let label = Button {
                        browser.filter = Filter(provider: offer.sellerAddress, service: offer.service)
                        browser.expanded = offer.key
                        browser.page = .offers
                    } label: {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(offer.marketTitle).lineLimit(2).truncationMode(.middle)
                            Text(offer.sellerRoute).font(.callout).lineLimit(2).truncationMode(.middle)
                        }.fixedSize(horizontal: false, vertical: true)
                    }.buttonStyle(.link).multilineTextAlignment(.leading)
                    let remove = Button { browser.comparison.removeAll { $0 == offer.key } } label: {
                        Image(systemName: "xmark.circle.fill").foregroundStyle(.secondary)
                    }.buttonStyle(.plain).accessibilityLabel("Remove \(offer.marketTitle) from \(offer.sellerRoute)")
                    ViewThatFits(in: .horizontal) {
                        HStack { label; Spacer(); price(offer); remove }
                        VStack(alignment: .leading) {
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
                Text("\(usd(maxPrice - minPrice)) between the lowest and highest job estimates.")
                    .foregroundStyle(.secondary).font(.caption)
            } else if pins.count == 1 {
                Text("Pin another offer to compare costs for this job.").foregroundStyle(.secondary).font(.caption)
            }
        }.padding(.vertical, 4)
    }

    private func controls(_ market: AntseedMarket) -> some View {
        let categories = Set(market.offerings.flatMap(\.categories)).sorted()
        return VStack(alignment: .leading, spacing: 9) {
            Picker("Browse", selection: $browser.page) {
                ForEach(NetworkPage.allCases, id: \.self) { Text($0.rawValue).tag($0) }
            }.labelsHidden().pickerStyle(.segmented)
            HStack {
                Image(systemName: "magnifyingglass").foregroundStyle(.secondary)
                TextField("Search", text: $browser.filter.query, prompt: Text("Search offers"))
                    .labelsHidden().textFieldStyle(.plain).accessibilityIdentifier("network.search")
                    .help("Search by model, provider, address or capability")
                if !browser.filter.query.isEmpty {
                    Button { browser.filter.query = "" } label: { Image(systemName: "xmark.circle.fill") }
                        .buttonStyle(.plain).foregroundStyle(.secondary).accessibilityLabel("Clear search")
                }
            }.padding(8).background(.quaternary.opacity(0.6), in: RoundedRectangle(cornerRadius: 8))
            ViewThatFits(in: .horizontal) {
                HStack { toggles; Spacer(); menus(categories) }
                VStack(alignment: .leading, spacing: 8) { toggles; menus(categories) }
            }
            if !browser.filter.provider.isEmpty || !browser.filter.service.isEmpty {
                HStack {
                    let seller = market.offerings.first { $0.sellerAddress == browser.filter.provider }
                    Text([browser.filter.service, seller?.marketSeller ?? browser.filter.provider].filter { !$0.isEmpty }.joined(separator: " · "))
                        .fontWeight(.medium).textSelection(.enabled)
                    Spacer()
                    Button("Show all") { browser.filter.provider = ""; browser.filter.service = "" }
                }
            }
        }.controlSize(.small).padding(.vertical, 4)
            .onChange(of: browser.filter.query) { browser.limit = 20 }
            .onChange(of: browser.page) { browser.limit = 20 }
            .onChange(of: categories, initial: true) {
                if !categories.contains(browser.filter.category) { browser.filter.category = "" }
            }
    }

    private var toggles: some View {
        HStack(spacing: 12) {
            Toggle("Free", isOn: $browser.filter.free)
            Toggle("Spare capacity", isOn: $browser.filter.spare)
        }.toggleStyle(.checkbox).fixedSize()
    }

    private func menus(_ categories: [String]) -> some View {
        HStack {
            Picker("Capability", selection: $browser.filter.category) {
                Text("All capabilities").tag("")
                ForEach(categories, id: \.self) { Text($0).tag($0) }
            }.labelsHidden()
            Picker("Sort", selection: $browser.sort) {
                ForEach(NetworkSort.allCases, id: \.self) { Text($0.rawValue).tag($0) }
            }.labelsHidden()
        }.frame(maxWidth: 300)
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
        let lhs = a.sellerOnChainReputationScore ?? -1, rhs = b.sellerOnChainReputationScore ?? -1
        return lhs == rhs ? a.id < b.id : lhs > rhs
    }

    @ViewBuilder private func results(_ matches: [Offer]) -> some View {
        let sorted = matches.sorted(by: ranked)
        if sorted.isEmpty {
            ContentUnavailableView {
                Label(mode.market?.offerings.isEmpty == true ? "No offers in this snapshot" : "No matches", systemImage: "magnifyingglass")
            } description: {
                Text(mode.market?.offerings.isEmpty == true ? "Refresh to check for new offers." : "Try a shorter name or clear the filters.")
            } actions: {
                if mode.market?.offerings.isEmpty == false { Button("Clear filters") { browser.filter = Filter() } }
            }
        } else if browser.page == .offers {
            Text("\(matches.count) \(matches.count == 1 ? "offer" : "offers") · estimated per job").font(.caption).foregroundStyle(.secondary)
            ForEach(sorted.prefix(browser.limit)) { offer in offerRow(offer) }
            more(matches.count)
        } else {
            let groups = Dictionary(grouping: sorted) { browser.page == .models ? $0.service : $0.sellerAddress }
            let heads = groups.values.compactMap(\.first).sorted(by: ranked)
            let kind = browser.page == .models ? "model" : "provider"
            Text("\(groups.count) \(kind)\(groups.count == 1 ? "" : "s") · ranked by \(browser.sort.rawValue.lowercased())")
                .font(.caption).foregroundStyle(.secondary)
            ForEach(heads.prefix(browser.limit)) { offer in
                let group = groups[browser.page == .models ? offer.service : offer.sellerAddress] ?? []
                Button {
                    browser.filter.service = browser.page == .models ? offer.service : ""
                    browser.filter.provider = browser.page == .providers ? offer.sellerAddress : ""
                    browser.page = .offers
                } label: {
                    HStack {
                        VStack(alignment: .leading, spacing: 3) {
                            Text(browser.page == .models ? offer.marketTitle : offer.marketSeller).fontWeight(.medium)
                            Text("\(group.count) \(group.count == 1 ? "offer" : "offers") · \(group.filter(\.spare).count) with capacity")
                                .foregroundStyle(.secondary).font(.caption)
                        }
                        Spacer()
                        price(offer)
                        Image(systemName: "chevron.right").font(.caption).foregroundStyle(.tertiary)
                    }.contentShape(Rectangle())
                }.buttonStyle(.plain)
            }
            more(groups.count)
        }
    }

    @ViewBuilder private func more(_ count: Int) -> some View {
        if count > browser.limit {
            Button("Show \(min(count - browser.limit, 20)) more") { browser.limit += 20 }
        }
    }

    @ViewBuilder private func price(_ offer: Offer) -> some View {
        if offer.free { StatusPill("Free", .ready) }
        else if offer.hasPricedUnits { StatusPill("Per item", .off) }
        else if let cost = browser.load.cost(offer) { Text(usd(cost)).monospacedDigit().fontWeight(.semibold).lineLimit(1).minimumScaleFactor(0.75) }
        else { Text("—").accessibilityLabel("No estimate") }
    }

    private func offerRow(_ offer: Offer) -> some View {
        let pinned = browser.comparison.contains(offer.key)
        let selected = browser.expanded == offer.key
        return VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 10) {
                Button {
                    browser.expanded = selected ? nil : offer.key
                } label: {
                    let indicator = Image(systemName: selected ? "chevron.down" : "chevron.right").font(.caption).foregroundStyle(.secondary)
                    let names = VStack(alignment: .leading, spacing: 4) {
                        Text(offer.marketTitle).fontWeight(.semibold).lineLimit(selected ? nil : 2).truncationMode(.middle)
                        Text(offer.sellerRoute).font(.callout).foregroundStyle(.secondary).lineLimit(selected ? nil : 2).truncationMode(.middle)
                    }.fixedSize(horizontal: false, vertical: true)
                    let capacity = Label(offer.capacity, systemImage: offer.spare ? "circle.fill" : "circle")
                        .font(.caption).foregroundStyle(.secondary)
                    ViewThatFits(in: .horizontal) {
                        HStack(spacing: 10) {
                            indicator
                            names
                            Spacer(minLength: 8)
                            VStack(alignment: .trailing, spacing: 4) { price(offer); capacity }
                        }
                        HStack(alignment: .top, spacing: 8) {
                            indicator
                            VStack(alignment: .leading, spacing: 4) {
                                names
                                price(offer)
                                capacity
                            }
                            Spacer(minLength: 0)
                        }
                    }.contentShape(Rectangle())
                }.buttonStyle(.plain).accessibilityHint("Show rates, reputation and route")
                Button {
                    if pinned { browser.comparison.removeAll { $0 == offer.key } } else { browser.comparison.append(offer.key) }
                } label: {
                    Image(systemName: pinned ? "pin.fill" : "pin").frame(width: 24, height: 24)
                }.buttonStyle(.borderless).disabled(!pinned && browser.comparison.count >= 3)
                    .accessibilityLabel("\(pinned ? "Unpin" : "Compare") \(offer.marketTitle) from \(offer.sellerRoute)")
                    .help(pinned ? "Remove from comparison" : browser.comparison.count >= 3 ? "Unpin an offer first" : "Compare up to three offers")
            }
            if selected { details(offer) }
        }.padding(.vertical, 3)
    }

    private func details(_ offer: Offer) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            if !offer.hasPricedUnits {
                LabeledContent("Input", value: usd(offer.inputUsdPerMillion)).monospacedDigit()
                LabeledContent("Cached", value: offer.cachedInputUsdPerMillion.map(usd) ?? "—").monospacedDigit()
                LabeledContent("Output", value: usd(offer.outputUsdPerMillion)).monospacedDigit()
                Text("Per million tokens, before fees.").foregroundStyle(.secondary)
            }
            LabeledContent("Reputation", value: offer.sellerOnChainReputationScore?.formatted(.number.precision(.fractionLength(0...2))) ?? "Unrated")
            LabeledContent("Last seen") {
                if offer.lastSeenAtMs > 0 {
                    Text(Date(timeIntervalSince1970: Double(offer.lastSeenAtMs) / 1_000), format: .dateTime.month().day().hour().minute())
                } else { Text("Unknown") }
            }
            if mode.market?.offerings.contains(where: { $0.service == offer.service && $0.sellerAddress != offer.sellerAddress }) == true {
                Button("See other sellers for this model") {
                    browser.filter = Filter(service: offer.service)
                    browser.expanded = nil
                }.buttonStyle(.link)
            }
            if !offer.categories.isEmpty { Text(offer.categories.joined(separator: " · ")).foregroundStyle(.secondary) }
            Text(offer.route).font(.caption.monospaced()).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            TMFlowLayout(spacing: 8) {
                Button("Copy route") { NSPasteboard.general.clearContents(); NSPasteboard.general.setString(offer.route, forType: .string) }
                if offer.chat {
                    Button(mode.marketFailure == nil ? "Review in Use" : "Refresh offers") {
                        if mode.marketFailure == nil { choose(offer.key) } else { refresh() }
                    }.buttonStyle(.cloakProminent).disabled(mode.loadingMarket)
                }
            }.controlSize(.small)
        }.font(.callout).padding(.leading, 18).padding(.bottom, 4)
    }
}
