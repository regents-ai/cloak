import CloakChat
import SwiftUI

struct PoidhWorkspaceView: View {
    let settings: AppSettings
    let isVisible, chatAvailable: Bool
    let openChat: (PoidhID, String?) -> Void
    @State private var store = PoidhStore()

    private var networkNotice: String? {
        if settings.offlineSessionEnforced { return "Strict Offline Session is on. Turn it off in Local Models to read POIDH." }
        let profile = settings.securityProfile
        return profile.allowsCloudIntegrations ? nil : profile.refusalMessage(for: "POIDH")
    }

    var body: some View {
        let activeRead = isVisible && networkNotice == nil ? store.request : nil
        PoidhBrowser(store: store, networkNotice: networkNotice, chatAvailable: chatAvailable, openChat: openChat)
            .task(id: activeRead) {
                if let activeRead { await store.load(activeRead) }
            }
            .onChange(of: isVisible && networkNotice == nil) { _, allowed in
                if !allowed { store.request = nil }
            }
            .onDisappear { store.request = nil }
    }
}

struct PoidhBrowser: View {
    @Bindable var store: PoidhStore
    let networkNotice: String?
    let chatAvailable: Bool
    let openChat: (PoidhID, String?) -> Void
    private var busy: Bool { store.request != nil }

    var body: some View {
        let review = store.review
        GeometryReader { area in
            let compact = area.size.width < 700
            VStack(spacing: 0) {
                header(review.count, compact: compact)
                Divider()
                if review.isEmpty {
                    discovery(compact: compact)
                } else if compact && review.count == 2 {
                    ScrollView(.horizontal) {
                        HStack(spacing: 0) {
                            ForEach(review) { bounty in
                                inspector(bounty).containerRelativeFrame(.horizontal)
                            }
                        }
                    }.scrollTargetBehavior(.paging)
                } else {
                    HStack(alignment: .top, spacing: 0) {
                        ForEach(review) { bounty in
                            if bounty.id != review.first?.id { Divider() }
                            inspector(bounty)
                        }
                    }
                }
            }
        }
        .buttonStyle(.cloakPush)
    }

    private func header(_ count: Int, compact: Bool) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 10) {
                if count > 0 {
                    Button { store.focus = nil; store.failure = nil } label: { Label("Back", systemImage: "chevron.left") }
                        .disabled(busy)
                }
                Text(count == 2 ? "Compare requirements" : count == 0 ? "Proof bounties" : "Proof requirements")
                    .font(.headline).accessibilityAddTraits(.isHeader)
                if !compact { provenance }
                Spacer()
                if busy {
                    ProgressView().controlSize(.small)
                    Button("Cancel") { store.request = nil }
                } else if count == 0 && networkNotice == nil && !store.isLink {
                    Button(store.page == nil ? "Load bounties" : "Refresh list") { store.request = .recent }
                        .accessibilityIdentifier("cloak.poidh.load")
                }
            }
            if compact { provenance }
            if let networkNotice {
                Label(networkNotice, systemImage: "network.slash").foregroundStyle(.secondary)
            } else if let read = store.request {
                Text("Reading \(read.url.absoluteString)…").textSelection(.enabled)
            } else if let failure = store.failure {
                rowLayout(compact) {
                    Label("\(failure.read.label) · \(failure.reason.rawValue)", systemImage: "exclamationmark.triangle")
                    HStack {
                        if failure.reason != .oversized {
                            Button("Retry") { store.request = failure.read }
                        }
                        Button("Dismiss") { store.failure = nil }
                    }.controlSize(.small)
                }
            } else {
                Text(count == 0
                     ? "Load up to 100 listings from poidh.xyz. Search and comparison stay on this Mac."
                     : "Loading details shares the ID with poidh.xyz. Briefs go into your local Chat draft. Nothing is sent to an agent.")
                    .foregroundStyle(.secondary)
            }
            if compact && count == 2 { Text("Scroll sideways to compare.").font(.caption) }
        }
        .font(.callout).padding(.horizontal, 16).padding(.vertical, 12)
        .frame(maxWidth: .infinity, alignment: .leading).background(.bar)
    }

    private var provenance: some View {
        HStack {
            StatusPill("Indexed", .working, symbol: "list.bullet")
            Text("No chain confirmation").font(.caption).foregroundStyle(.secondary)
        }
    }

    private func rowLayout<Content: View>(_ compact: Bool, @ViewBuilder content: () -> Content) -> some View {
        let layout = compact ? AnyLayout(VStackLayout(alignment: .leading)) : AnyLayout(HStackLayout())
        return layout { content() }
    }

    private func discovery(compact: Bool) -> some View {
        VStack(spacing: 0) {
            rowLayout(compact) {
                TextField(compact ? "Search or paste a POIDH link" : "Search loaded titles and requirements or paste a POIDH link", text: $store.query)
                    .textFieldStyle(.roundedBorder).accessibilityIdentifier("cloak.poidh.search")
                if !store.search.isEmpty {
                    Button("Clear") { store.query = ""; store.failure = nil }
                }
                if store.isLink {
                    if case .success(let id) = store.lookup, networkNotice == nil {
                        Button("Look up \(id.label)") { store.request = .detail(id) }.buttonStyle(.cloakProminent)
                    }
                } else {
                    Picker("Network", selection: $store.network) {
                        Text("All networks").tag(PoidhID.Network?.none)
                        ForEach(PoidhID.Network.allCases) { network in Text(network.name).tag(Optional(network)) }
                    }.labelsHidden().fixedSize()
                }
            }
            .padding(.horizontal, 16).padding(.vertical, 10)
            .disabled(busy || (networkNotice != nil && store.page == nil))
            if let id = store.pin {
                HStack {
                    Label(id.label, systemImage: "pin.fill").fontWeight(.medium).fixedSize()
                    if let pin = store.pinned {
                        Text(verbatim: pin.title).lineLimit(1).help(pin.title)
                    } else {
                        Text("Reload the list to compare.").foregroundStyle(.secondary)
                    }
                    Spacer()
                    Button("Unpin") { store.pin = nil }.disabled(busy)
                }
                .padding(.horizontal, 16).padding(.bottom, 8)
            } else if let id = store.removedPin {
                Text("\(id.label) was unpinned because it left this list.").font(.callout).padding(.bottom, 8)
            }
            Divider()
            if store.isLink {
                linkNotice.frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if let page = store.page {
                let results = store.results
                Form {
                    if !page.exclusions.isEmpty {
                        Label("Skipped \(page.exclusions)", systemImage: "info.circle").foregroundStyle(.secondary)
                    }
                    if results.isEmpty {
                        if page.rows.isEmpty {
                            Text("No v3 bounties to show. Refresh later or paste a POIDH link.")
                        } else {
                            Text("No matches in these listings. Try another term or network.")
                            Button("Clear filters") { store.query = ""; store.network = nil }.disabled(busy)
                        }
                    } else {
                        Section(page.rows.count == 1 ? "1 listing" : "\(results.count) of \(page.rows.count) listings") {
                            ForEach(results) { bounty in listing(bounty, compact: compact) }
                        }
                    }
                }
                .formStyle(.grouped).scrollContentBackground(.hidden)
            } else {
                ContentUnavailableView("POIDH", systemImage: "photo.on.rectangle.angled",
                    description: Text("Browse proof bounties on Ethereum, Base and Arbitrum. Pin one to compare two side by side."))
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
    }

    private var linkNotice: some View {
        let message = switch store.lookup {
        case .success(let id): networkNotice == nil
            ? "Look up \(id.label) directly at poidh.xyz, including voting and past bounties."
            : "Reading \(id.label) requires a connection to poidh.xyz."
        case .failure(let reason): reason.rawValue
        }
        return ContentUnavailableView("Bounty link", systemImage: "link", description: Text(message))
    }

    private func listing(_ bounty: PoidhBounty, compact: Bool) -> some View {
        let pinned = store.pin == bounty.id
        return rowLayout(compact) {
            VStack(alignment: .leading, spacing: 5) {
                rowLayout(compact) {
                    HStack {
                        stage(bounty)
                        Text(bounty.id.label)
                    }
                    Text(bounty.reward).monospacedDigit().fontWeight(.semibold)
                    HStack {
                        Text(bounty.kind)
                        Text(bounty.submissions)
                    }
                }.font(.caption)
                Text(verbatim: bounty.title).font(.headline).lineLimit(2)
                Text(verbatim: bounty.requirements.isEmpty ? "No proof description listed." : bounty.requirements)
                    .lineLimit(2).foregroundStyle(.secondary)
                if bounty.detailUnavailable {
                    Text("Details unavailable. Reload before drafting.").font(.caption)
                } else if bounty.claimCount != nil {
                    Text("Details from \(bounty.received.formatted()) · Refresh separately")
                        .font(.caption).foregroundStyle(.secondary)
                }
            }.frame(maxWidth: .infinity, alignment: .leading)
            HStack(spacing: 12) {
                Button(pinned ? "Unpin" : "Pin") { store.pin = pinned ? nil : bounty.id }
                    .help("Pin a bounty to compare requirements side by side.")
                    .accessibilityIdentifier("cloak.poidh.pin.\(bounty.id.network.slug).\(bounty.id.number)")
                    .accessibilityLabel("\(pinned ? "Unpin" : "Pin") \(bounty.id.label)")
                Button(store.pin == nil || pinned ? "Inspect" : "Compare") {
                    store.failure = nil
                    store.focus = bounty.id
                }
                    .accessibilityLabel("\(store.pin == nil || pinned ? "Inspect" : "Compare") \(bounty.id.label)")
                    .accessibilityIdentifier("cloak.poidh.inspect.\(bounty.id.network.slug).\(bounty.id.number)")
            }.fixedSize()
        }
        .padding(.vertical, 4).disabled(busy)
    }

    @ViewBuilder private func stage(_ bounty: PoidhBounty) -> some View {
        if bounty.detailUnavailable {
            StatusPill("Check details", .attention).fixedSize()
        } else if bounty.stage == .voting, let deadline = bounty.voteDeadline {
            VoteStatus(deadline: deadline)
        } else {
            let tone: Tone = bounty.stage == .open ? .working : bounty.stage == .voting ? .attention : .off
            StatusPill(bounty.stage.rawValue, tone).fixedSize()
        }
    }

    private func inspector(_ bounty: PoidhBounty) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            ViewThatFits(in: .horizontal) {
                inspectorHeading(bounty, stacked: false)
                inspectorHeading(bounty, stacked: true)
            }
            ViewThatFits(in: .horizontal) {
                HStack {
                    reward(bounty)
                    Spacer()
                    Text(bounty.kind)
                }
                VStack(alignment: .leading) {
                    reward(bounty)
                    Text(bounty.kind)
                }
            }
            Text("\(bounty.submissions) · Chain \(String(bounty.id.network.rawValue)) · v3 #\(String(bounty.id.contractID))")
                .font(.caption).foregroundStyle(.secondary)
            Text(bounty.claimCount == nil
                 ? "Feed only · \(bounty.received.formatted()). Check for issuer updates."
                 : "Details · \(bounty.received.formatted()). The website may list corrections.")
                .font(.caption).foregroundStyle(.secondary)
            Divider()
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    Text(verbatim: bounty.title).font(.title3.weight(.semibold))
                    if !bounty.detailUnavailable {
                        Text(bounty.decision).font(.callout).foregroundStyle(.secondary)
                    }
                    if !bounty.requirements.isEmpty {
                        Text(verbatim: bounty.requirements).fixedSize(horizontal: false, vertical: true)
                    }
                    if !bounty.issuerNotes.isEmpty {
                        Text("Issuer comments").font(.headline)
                        ForEach(bounty.issuerNotes.indices, id: \.self) { i in Text(verbatim: bounty.issuerNotes[i]) }
                    }
                    Divider()
                    Text(PoidhBounty.mediaNote).font(.callout)
                    if networkNotice == nil {
                        Link(bounty.id.url.absoluteString, destination: bounty.id.url).buttonStyle(.link)
                    } else { Text(verbatim: bounty.id.url.absoluteString) }
                }.frame(maxWidth: .infinity, alignment: .leading).textSelection(.enabled)
            }
            Divider()
            if bounty.detailUnavailable {
                Text("Details unavailable. Refresh details before drafting.").foregroundStyle(.secondary)
            } else if let brief = bounty.brief {
                Button("Open unsent brief in Chat") { openChat(bounty.id, brief) }
                    .help("Add these requirements to the local Chat draft. Review the draft before sending.")
                    .buttonStyle(.cloakProminent).disabled(busy || !chatAvailable)
                    .accessibilityIdentifier("cloak.poidh.brief.\(bounty.id.network.slug).\(bounty.id.number)")
                    .accessibilityLabel("Open unsent \(bounty.id.label) proof brief in local Chat")
                if !chatAvailable {
                    HStack {
                        Button("Open Chat") { openChat(bounty.id, nil) }.buttonStyle(.link).disabled(busy)
                            .accessibilityLabel("Open Chat without drafting for \(bounty.id.label)")
                        Text("Then return here to draft.").foregroundStyle(.secondary)
                    }.font(.callout)
                }
            } else {
                Text(bounty.stage == .open ? "No proof description listed." : "Closed to new submissions.")
                    .foregroundStyle(.secondary)
            }
        }
        .padding(16).frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
    }

    private func inspectorHeading(_ bounty: PoidhBounty, stacked: Bool) -> some View {
        rowLayout(stacked) {
            HStack {
                stage(bounty)
                Text(bounty.id.label).fontWeight(.semibold)
            }
            if !stacked { Spacer() }
            if networkNotice == nil {
                Button(bounty.claimCount == nil && !bounty.detailUnavailable ? "Load details" : "Refresh details") {
                    store.request = .detail(bounty.id)
                }.disabled(busy).accessibilityLabel("Read details for \(bounty.id.label) from POIDH")
            }
        }
    }

    private func reward(_ bounty: PoidhBounty) -> some View {
        Text(bounty.reward).fontWeight(.semibold).monospacedDigit().textSelection(.enabled)
            .lineLimit(1).minimumScaleFactor(0.6)
    }
}

private struct VoteStatus: View {
    let deadline: Date
    @State private var now = Date.now

    var body: some View {
        StatusPill(now >= deadline ? "Vote deadline passed" : PoidhBounty.Stage.voting.rawValue, .attention)
            .fixedSize()
            .task(id: deadline) {
                now = .now
                let interval = deadline.timeIntervalSince(now)
                if interval > 0 {
                    do {
                        try await Task.sleep(for: .seconds(interval))
                        now = .now
                    } catch { /* The record changed or left the screen. */ }
                }
            }
    }
}
