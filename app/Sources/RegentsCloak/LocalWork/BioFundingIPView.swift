import CloakControl
import SwiftUI

/// Phase 6: Apple System Settings-style Bio Launchpad Watchlist + Molecule IP & Tokenization Inspector.
/// Strictly separates Onchain State from Legal Rights ("Rights interpretation: Not computed by Cloak").
struct BioFundingIPView: View {
    @Bindable var store: BioStore
    let activeSnap: ScienceWorkspaceSnapshotDTO?
    let onExternalURL: (URL) -> Void
    @State private var showContracts = false
    @State private var fundingQuery = ""

    private var launches: [BioLaunchListingDTO] { activeSnap?.launches ?? [] }
    private var inspections: [MoleculeTokenizationInspectionDTO] { activeSnap?.tokenization ?? [] }
    private var contracts: [ContractManifestEntryDTO] { activeSnap?.contracts ?? [] }

    var body: some View {
        VStack(alignment: .leading, spacing: 18) {
            launchpadSection
            moleculeTokenizationSection
            compiledContractsSection
        }
    }

    // MARK: - Bio Launchpad (Science-First Watchlist)

    private var launchpadSection: some View {
        let watchedCount = launches.filter(\.watched).count
        return VStack(alignment: .leading, spacing: 8) {
            AdaptiveSplitRow(spacing: 8, verticalSpacing: 4) {
                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 8) {
                        BrandLogoView(asset: .bio, size: 18)
                        Text("Bio Launchpad").font(.headline).accessibilityAddTraits(.isHeader)
                    }
                    ScienceUI.wrappedNote(
                        "Track upcoming Bio Protocol projects offline with no account or wallet. "
                            + "Onchain participation opens once contracts are verified."
                    )
                }
            } trailing: {
                HStack(spacing: 10) {
                    AppleBlueLink(title: "Open Wallet") {
                        AppDelegate.current?.showCloudAndFunds(returnTo: ScienceUI.bioReturnLink)
                    }
                    .font(.caption)
                    let watchedLabel = ScienceUI.plural(watchedCount, "watched", "watched")
                    let listingsLabel = ScienceUI.plural(launches.count, "listing", "listings")
                    Text(verbatim: "\(watchedLabel) · \(listingsLabel)")
                        .font(.caption).foregroundStyle(.secondary).monospacedDigit()
                }
            }

            if launches.count > 4 {
                TextField("Filter Bio Launchpad listings…", text: $fundingQuery)
                    .textFieldStyle(.roundedBorder)
                    .font(.caption)
            }
            let filteredLaunches = launches.filter {
                ScienceUI.filterMatches(fundingQuery, in: [$0.name, $0.thesisSummary, $0.fundingStatus])
            }
            if filteredLaunches.isEmpty {
                ScienceUI.wrappedNote(
                    launches.isEmpty
                        ? "No Bio Launchpad listings loaded."
                        : "No Bio Launchpad listings match '\(fundingQuery)'."
                )
            } else {
                AppleSettingsGroup {
                    LazyVStack(alignment: .leading, spacing: 0) {
                        ForEach(Array(filteredLaunches.enumerated()), id: \.element.id) { idx, item in
                            if idx > 0 { Divider().padding(.leading, 14) }
                            BioLaunchRow(
                                listing: item,
                                settings: store.settings,
                                isBusy: store.isBusy,
                                onToggleWatch: { Task { await store.toggleLaunchWatchlist(launchID: item.launchId) } },
                                onExternalURL: onExternalURL
                            )
                        }
                    }
                }
            }
        }
    }

    // MARK: - Molecule Unified IP & Tokenization Inspector (Onchain != Legal)

    private var moleculeTokenizationSection: some View {
        VStack(alignment: .leading, spacing: 8) {
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 8) {
                    BrandLogoView(asset: .molecule, size: 18)
                    Text("Molecule IP & Tokenization").font(.headline).accessibilityAddTraits(.isHeader)
                }
                ScienceUI.wrappedNote("Inspect onchain lab records separately from legal patent rights.")
            }

            if inspections.isEmpty {
                ScienceUI.wrappedNote("No tokenization records loaded.")
            } else {
                LazyVStack(alignment: .leading, spacing: 10) {
                    ForEach(inspections) { item in
                        TokenizationSplitCard(inspection: item, settings: store.settings, onExternalURL: onExternalURL)
                    }
                }
            }
        }
    }

    // MARK: - Compiled Pinned Contract Manifest (Full-Row Clickable Disclosure)

    private var compiledContractsSection: some View {
        let liveCount = contracts.filter { $0.evidenceState == "liveVerified" }.count
        return AppleSettingsGroup {
            Button {
                showContracts.toggle()
            } label: {
                HStack(spacing: 8) {
                    Image(systemName: showContracts ? "chevron.down" : "chevron.right")
                        .font(.caption.weight(.semibold)).foregroundStyle(.secondary).frame(width: 12)
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Contract Registry").font(.callout.weight(.medium))
                        Text("\(liveCount) of \(contracts.count) verified live · rest documented or observed in source")
                            .font(.caption).foregroundStyle(.secondary).monospacedDigit()
                            .multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
                    }
                    Spacer(minLength: 4)
                }
                .padding(.horizontal, 14).padding(.vertical, 11)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityAddTraits(.isHeader)

            if showContracts {
                Divider()
                LazyVStack(alignment: .leading, spacing: 0) {
                    ForEach(Array(contracts.enumerated()), id: \.element.id) { idx, c in
                        if idx > 0 { Divider().padding(.leading, 14) }
                        let ev = ScienceUI.evidenceStatus(c.evidenceState)
                        AppleSettingsRow(
                            ScienceUI.singleLine(c.name, c.address),
                            subtitle: c.address,
                            monospacedSubtitle: true
                        ) {
                            Text(verbatim: "\(ev.title) · Chain \(c.chainId)")
                                .font(.caption).foregroundStyle(.secondary).monospacedDigit().fixedSize()
                        }
                    }
                }
            }
        }
        .cloakAgentDetails(
            CloakAgentDetailSpec(
                elementID: "bio.funding.contracts",
                tier: .group,
                title: "Pinned Contract Registry",
                summary: "Compile-time manifest of Molecule & Bio Protocol contracts. Runtime API responses cannot widen write eligibility.",
                fields: [
                    CloakAgentField("Entries", "\(contracts.count)"),
                    CloakAgentField("Write Policy", "Read-only unless Live-verified in official registry"),
                ],
                mcpTools: ["cloak_mol_get_tokenization", "cloak_bio_list_launches"]
            ),
            settings: store.settings
        )
    }
}

private struct BioLaunchRow: View {
    let listing: BioLaunchListingDTO
    let settings: AppSettings
    let isBusy: Bool
    let onToggleWatch: () -> Void
    let onExternalURL: (URL) -> Void

    var body: some View {
        let title = ScienceUI.singleLine(listing.name, listing.launchId)
        let ev = ScienceUI.evidenceStatus(listing.evidenceState, readOnlySuffix: true)
        let rowSubtitle = ScienceUI.joinedNonEmpty([listing.thesisSummary, listing.fundingStatus])
        AppleSettingsRow(
            title,
            subtitle: rowSubtitle.isEmpty ? nil : rowSubtitle
        ) {
            HStack(spacing: 10) {
                if let url = URL(string: listing.browserUrl), url.scheme == "https" {
                    AppleBlueLink(title: "Bio", external: true) { onExternalURL(url) }
                }
                Button(listing.watched ? "Watching" : "Watch", action: onToggleWatch)
                    .buttonStyle(.cloakPush).controlSize(.small).fixedSize()
                    .disabled(isBusy)
            }
        }
        .cloakAgentDetails(
            CloakAgentDetailSpec(
                elementID: "bio.funding.launchpad.\(listing.launchId)",
                tier: .row,
                title: title,
                summary: "Science-first Bio Launchpad listing (read-only).",
                fields: [
                    CloakAgentField("Launch ID", listing.launchId, monospaced: true),
                    CloakAgentField("Evidence Grade", ev.title),
                    CloakAgentField("Chain ID", "\(listing.chainId)", monospaced: true),
                    CloakAgentField("Contract", listing.contractAddress, monospaced: true),
                    CloakAgentField("Writes Supported", listing.writeSupported ? "Yes" : "No (read-only until verified)"),
                ],
                mcpTools: ["cloak_bio_list_launches", "cloak_bio_propose_launch_action"]
            ),
            settings: settings
        )
    }
}

private struct TokenizationSplitCard: View {
    let inspection: MoleculeTokenizationInspectionDTO
    let settings: AppSettings
    let onExternalURL: (URL) -> Void

    var body: some View {
        let chain = inspection.onchainState
        let legal = inspection.legalRights
        let ev = ScienceUI.evidenceStatus(chain.evidenceState, readOnlySuffix: true)
        let title = ScienceUI.singleLine(inspection.title, inspection.targetId)
        AppleSettingsGroup {
            VStack(alignment: .leading, spacing: 0) {
                AppleSettingsRow(title, subtitle: chain.observedSummary) {
                    Text(verbatim: ScienceUI.joinedNonEmpty([chain.contractName, chain.chainName]))
                        .font(.callout).foregroundStyle(.secondary).fixedSize()
                }
                Divider().padding(.leading, 14)
                VStack(alignment: .leading, spacing: 6) {
                    Text(verbatim: legal.rightsInterpretation)
                        .font(.callout.weight(.semibold))
                        .foregroundStyle(.orange)
                        .fixedSize(horizontal: false, vertical: true)
                        .accessibilityIdentifier("cloak.bio.funding.rightsNotComputed")
                    ScienceUI.wrappedNote(legal.ownershipWarning)
                    ScienceUI.wrappedNote("Agents cannot accept legal terms, transfer lab ownership, or compute patent ownership percentages.")
                    if let url = URL(string: legal.browserHandoffUrl), url.scheme == "https" {
                        AppleBlueLink(title: "Review legal terms on Molecule", external: true) {
                            onExternalURL(url)
                        }
                        .padding(.top, 2)
                    }
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 11)
            }
        }
        .cloakAgentDetails(
            CloakAgentDetailSpec(
                elementID: "bio.funding.ip.\(inspection.targetId)",
                tier: .group,
                title: title,
                summary: "Molecule onchain vs. legal rights inspection record.",
                fields: [
                    CloakAgentField("Protocol", chain.`protocol`),
                    CloakAgentField("Evidence Grade", ev.title),
                    CloakAgentField("Chain", "\(chain.chainName) (\(chain.chainId))", monospaced: true),
                    CloakAgentField("Contract", chain.contractAddress, monospaced: true),
                    CloakAgentField("EIP-55 Verified", chain.eip55Verified ? "Yes" : "No (lowercase pending corroboration)"),
                    CloakAgentField("Writes Supported", chain.writeSupported ? "Yes" : "No (read-only)"),
                    CloakAgentField("Legal Terms", "Human only (legal_non_delegable)"),
                ],
                mcpTools: ["cloak_mol_get_tokenization", "cloak_mol_propose_tokenization"]
            ),
            settings: settings
        )
    }
}
