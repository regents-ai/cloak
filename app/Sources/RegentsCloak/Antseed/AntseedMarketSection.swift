import CloakAntseed
import SwiftUI

/// Every seller's offers on the Antseed network, read from Antseed's public market list.
struct AntseedMarketSection: View {
    let mode: AntseedMode
    @State private var query = ""; @State private var freeOnly = false

    var body: some View {
        Section {
            if let failure = mode.marketFailure { AntseedFailureRow(failure: failure) { Task { await mode.refreshMarket() } } }
            if let market = mode.market {
                LabeledContent("Sellers") { Text(market.totals.sellerCount, format: .number).monospacedDigit() }
                LabeledContent("Offers") { Text(market.totals.activeOfferings, format: .number).monospacedDigit() }
                LabeledContent("Models") { Text(market.totals.uniqueServices, format: .number).monospacedDigit() }
                HStack(spacing: 12) {
                    TextField("Search", text: $query, prompt: Text("Model or seller")).textFieldStyle(.roundedBorder).labelsHidden()
                    Toggle("Free only", isOn: $freeOnly).toggleStyle(.checkbox).fixedSize()
                }
                let offers = market.offerings(matching: query, freeOnly: freeOnly, limit: 100)
                if offers.isEmpty { Text("No offers match. Clear the search or turn off Free only.").font(.callout).foregroundStyle(.secondary) }
                ForEach(offers) { AntseedOfferRow(offer: $0) }
            } else if mode.marketFailure == nil {
                ProgressView().controlSize(.small).frame(maxWidth: .infinity).accessibilityLabel("Loading market")
            }
        } header: {
            HStack {
                Text("Market"); Spacer()
                if mode.loadingMarket { ProgressView().controlSize(.mini).accessibilityLabel("Loading market") }
                Button("Refresh") { Task { await mode.refreshMarket() } }.controlSize(.small)
            }
        } footer: {
            DownloadSourceLink(url: Antseed.marketEndpoint)
        }
    }
}

private struct AntseedOfferRow: View {
    let offer: AntseedMarket.Offering
    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack(spacing: 6) {
                Text(offer.serviceDisplayName ?? offer.service).fontWeight(.medium).lineLimit(1)
                if offer.isFree { StatusPill("Free", .ready) }
                if offer.hasPricedUnits { StatusPill("Per item", .off) }
                Spacer(minLength: 8)
                if let score = offer.sellerOnChainReputationScore { Text("Reputation \(score.formatted(.number.precision(.fractionLength(0...1))))").font(.caption).foregroundStyle(.secondary).monospacedDigit() }
            }
            HStack(spacing: 6) {
                Text(offer.sellerName).lineLimit(1)
                Spacer(minLength: 8)
                if !offer.isFree { Text(AntseedFormat.price(offer.inputUsdPerMillion, offer.outputUsdPerMillion)).monospacedDigit() }
            }.font(.caption).foregroundStyle(.secondary)
        }
    }
}
