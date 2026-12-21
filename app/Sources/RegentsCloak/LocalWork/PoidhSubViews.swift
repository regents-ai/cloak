import AppKit
import CloakChat
import SwiftUI
import UniformTypeIdentifiers

enum PoidhWorkspaceTab: String, CaseIterable, Identifiable {
    case discover = "Discover"
    case myPoidh = "My POIDH"
    case post = "Post"
    case wallet = "Wallet"

    var id: String { rawValue }
    var symbol: String {
        switch self {
        case .discover: "sparkles.rectangle.stack"
        case .myPoidh: "person.crop.square"
        case .post: "plus.square"
        case .wallet: "wallet.bifold"
        }
    }
}

struct PoidhMediaPreviewItem: Identifiable, Equatable {
    let id: String
    let title: String
    let subtitle: String
    let imageData: Data
    let sourceURL: URL?
}

/// Safe raster image decoder using `NSImage(data:)` strictly on Rust-verified PNG/JPEG/GIF/WebP bytes.
enum PoidhImageDecoder {
    static func image(from media: PoidhClaimMediaDTO?) -> NSImage? {
        guard let media, let data = Data(base64Encoded: media.imageBase64) else { return nil }
        return NSImage(data: data)
    }

    static func data(from media: PoidhClaimMediaDTO?) -> Data? {
        guard let media else { return nil }
        return Data(base64Encoded: media.imageBase64)
    }
}

struct PoidhChainDot: View {
    let network: PoidhID.Network

    private var color: Color {
        switch network {
        case .base: Color(red: 0.05, green: 0.36, blue: 0.96)
        case .arbitrum: Color(red: 0.13, green: 0.56, blue: 0.86)
        case .ethereum: Color.secondary
        }
    }

    var body: some View {
        HStack(spacing: 5) {
            Circle().fill(color).frame(width: 7, height: 7)
            Text(network.name).font(.caption.weight(.medium)).foregroundStyle(.secondary)
        }
        .fixedSize()
    }
}

struct PoidhAlbumTag: View {
    let album: String
    var capsule = true

    var body: some View {
        let base = Text("/\(album)")
            .font(capsule ? Font.caption2.weight(.medium) : Font.caption)
            .foregroundStyle(.secondary)
            .lineLimit(1)
            .truncationMode(.tail)
            .frame(maxWidth: 150, alignment: .leading)
            .help("/\(album)")
        if capsule {
            base.padding(.horizontal, 6).padding(.vertical, 2)
                .background(Color.primary.opacity(0.06), in: Capsule())
        } else {
            base
        }
    }
}

struct PoidhCreateWalletButton: View {
    let store: PoidhStore
    let policy: PoidhPolicyContext
    var prominent = true
    var small = false

    var body: some View {
        let button = Button(store.loadingWallet ? "Creating…" : "Create POIDH Wallet") {
            Task { await store.createWallet(policy: policy) }
        }
        .disabled(store.loadingWallet)
        .fixedSize()
        if prominent {
            button.buttonStyle(.cloakProminent).controlSize(small ? .small : .regular)
        } else {
            button.controlSize(small ? .small : .regular)
        }
    }
}

extension PoidhOpStatusDTO {
    var tone: Tone {
        switch self {
        case .confirmed: .ready
        case .reverted, .failedPreSend: .blocked
        case .dispatching, .submitted: .working
        case .prepared: .attention
        }
    }
}

enum PoidhFilePicker {
    @MainActor
    static func pickSingleFile() -> URL? {
        let panel = NSOpenPanel()
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = false
        return panel.runModal() == .OK ? panel.url : nil
    }

    static func handleSingleFileDrop(
        providers: [NSItemProvider],
        onURL: @escaping @MainActor (URL) -> Void
    ) -> Bool {
        guard let provider = providers.first(where: { $0.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier) }) else {
            return false
        }
        provider.loadItem(forTypeIdentifier: UTType.fileURL.identifier, options: nil) { item, _ in
            let url: URL? = if let data = item as? Data {
                URL(dataRepresentation: data, relativeTo: nil)
            } else {
                item as? URL
            }
            guard let url, url.isFileURL else { return }
            Task { @MainActor in onURL(url) }
        }
        return true
    }
}

extension View {
    func poidhCard(
        padding: CGFloat = 14,
        radius: CGFloat = 10,
        border: Color = Color.primary.opacity(0.08),
        lineWidth: CGFloat = 1
    ) -> some View {
        self.padding(padding)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: radius, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: radius, style: .continuous).strokeBorder(border, lineWidth: lineWidth))
    }
}

struct PoidhInlineFilterBar: View {
    let prompt: String
    @Binding var query: String
    let shownCount: Int
    let totalCount: Int

    var body: some View {
        let active = !query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        if totalCount > 5 || active {
            AdaptiveSplitRow(spacing: 8, minSpacer: nil) {
                TextField(prompt, text: $query)
                    .textFieldStyle(.roundedBorder)
                    .controlSize(.small)
            } trailing: {
                if active {
                    HStack(spacing: 6) {
                        Text("\(shownCount.formatted()) of \(totalCount.formatted())")
                            .font(.caption.monospacedDigit())
                            .foregroundStyle(.secondary)
                        Button("Clear") { query = "" }
                            .controlSize(.small)
                            .fixedSize()
                    }
                }
            }
        }
    }
}

struct PoidhEmptyFilterRow: View {
    let message: String
    let onClear: () -> Void

    var body: some View {
        AdaptiveSplitRow(spacing: 8, minSpacer: nil) {
            Text(message)
                .font(.caption)
                .foregroundStyle(.secondary)
        } trailing: {
            Button("Clear Filter", action: onClear)
                .controlSize(.small)
                .fixedSize()
        }
    }
}

// MARK: - Visual Bounty Card (Discover Grid / List)

struct PoidhBountyCard: View {
    let bounty: PoidhBounty
    let ethUsdRate: Double?
    let isPinned: Bool
    let hasPin: Bool
    let isVerified: Bool
    let busy: Bool
    let now: Date
    let onPin: () -> Void
    let onInspect: () -> Void

    private var usdText: String? {
        PoidhMoney.usdLabel(amountWei: bounty.amountWei, indexedPriceUsd: bounty.priceUsd, ethUsdRate: ethUsdRate)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            AdaptiveSplitRow(alignment: .top, spacing: 8) {
                TMFlowLayout(spacing: 6, lineSpacing: 4) {
                    PoidhChainDot(network: bounty.id.network)
                    Text("#\(bounty.id.number.formatted())")
                        .font(.caption.monospacedDigit())
                        .foregroundStyle(.tertiary)
                    CalmStatusLabel(bounty.kind, bounty.multiplayer ? .working : .off, sep: true)
                    if bounty.stage == .voting {
                        CalmStatusLabel(bounty.voteDeadline.map { now >= $0 ? "Vote ready" : "Voting" } ?? "Voting", .attention, sep: true)
                    }
                    if let album = bounty.album { PoidhAlbumTag(album: album) }
                    if isVerified {
                        Image(systemName: "checkmark.shield.fill")
                            .font(.caption)
                            .foregroundStyle(.green)
                            .help("Verified on POIDH v3 contract")
                            .accessibilityLabel("Verified on POIDH v3 contract")
                    }
                }
            } trailing: {
                VStack(alignment: .trailing, spacing: 1) {
                    if let usdText {
                        Text(usdText)
                            .font(.title3.weight(.bold))
                            .monospacedDigit()
                            .lineLimit(1)
                            .minimumScaleFactor(0.75)
                        Text(bounty.compactReward)
                            .font(.caption)
                            .monospacedDigit()
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                            .minimumScaleFactor(0.8)
                    } else {
                        Text(bounty.compactReward)
                            .font(.headline.weight(.bold))
                            .monospacedDigit()
                            .lineLimit(1)
                            .minimumScaleFactor(0.75)
                    }
                }
                .frame(maxWidth: 190, alignment: .trailing)
                .help(bounty.reward)
            }

            VStack(alignment: .leading, spacing: 4) {
                Text(verbatim: bounty.displayTitle)
                    .font(.headline)
                    .lineLimit(2)
                    .fixedSize(horizontal: false, vertical: true)
                    .help(bounty.displayTitle)
                let preview = bounty.requirementsPreview
                Text(verbatim: preview.isEmpty ? "No proof requirements written yet." : preview)
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .lineLimit(2)
                    .fixedSize(horizontal: false, vertical: true)
            }

            Divider()

            AdaptiveSplitRow(spacing: 8) {
                TMFlowLayout(spacing: 8, lineSpacing: 4) {
                    Label(bounty.submissions, systemImage: "photo.stack")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .monospacedDigit()
                    if let created = bounty.createdAt {
                        Text(PoidhMoney.shortTimestamp(created, relativeTo: now))
                            .font(.caption)
                            .foregroundStyle(.tertiary)
                    }
                }
            } trailing: {
                HStack(spacing: 8) {
                    Button(isPinned ? "Unpin" : "Pin", action: onPin)
                        .controlSize(.small)
                        .disabled(busy)
                        .fixedSize()
                        .help("Pin to compare two bounties side by side.")
                        .accessibilityIdentifier("cloak.poidh.pin.\(bounty.id.network.slug).\(bounty.id.number)")
                        .accessibilityLabel("\(isPinned ? "Unpin" : "Pin") \(bounty.id.label)")
                    Button(hasPin && !isPinned ? "Compare" : "Open", action: onInspect)
                        .buttonStyle(.cloakProminent)
                        .controlSize(.small)
                        .disabled(busy)
                        .fixedSize()
                        .accessibilityIdentifier("cloak.poidh.inspect.\(bounty.id.network.slug).\(bounty.id.number)")
                        .accessibilityLabel("\(hasPin && !isPinned ? "Compare" : "Open") \(bounty.id.label)")
                }
            }
        }
        .poidhCard(border: isPinned ? Color.accentColor.opacity(0.6) : Color.primary.opacity(0.08), lineWidth: isPinned ? 1.5 : 1)
    }
}

// MARK: - Visual Claim Gallery Card & Lightbox

struct PoidhClaimGalleryCard: View {
    let claim: PoidhIndexedClaim
    let media: PoidhClaimMediaDTO?
    let loadingMedia: Bool
    let mediaError: String?
    let canAccept: Bool
    let canStartVote: Bool
    let busy: Bool
    let onRetryMedia: () -> Void
    let onPreview: (PoidhMediaPreviewItem) -> Void
    let onAccept: () -> Void
    let onStartVote: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            mediaFrame
            VStack(alignment: .leading, spacing: 4) {
                TMFlowLayout(spacing: 6) {
                    Text(verbatim: claim.displayTitle)
                        .font(.callout.weight(.semibold))
                        .lineLimit(2)
                        .fixedSize(horizontal: false, vertical: true)
                    if claim.isAccepted {
                        CalmStatusLabel("Winner", .ready, symbol: "trophy.fill", sep: true)
                    }
                }
                if !claim.description.isEmpty {
                    Text(verbatim: claim.description)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .lineLimit(3)
                        .fixedSize(horizontal: false, vertical: true)
                }
                AdaptiveSplitRow(spacing: 6) {
                    Text(verbatim: claim.displayAuthor)
                        .font(.caption2.weight(.medium))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .environment(\.layoutDirection, .leftToRight)
                        .help(claim.issuerAddress)
                } trailing: {
                    if let cid = claim.claimId {
                        Text("#\(cid.formatted())")
                            .font(.caption2.monospacedDigit())
                            .foregroundStyle(.tertiary)
                    }
                }
            }
            if canAccept || canStartVote {
                Divider()
                HStack(spacing: 6) {
                    if canAccept {
                        Button("Accept Winner…", action: onAccept)
                            .buttonStyle(.cloakProminent)
                            .controlSize(.small)
                            .disabled(busy)
                            .fixedSize()
                    }
                    if canStartVote {
                        Button("Start Vote…", action: onStartVote)
                            .controlSize(.small)
                            .disabled(busy)
                            .fixedSize()
                    }
                }
            }
        }
        .poidhCard(padding: 10, radius: 8, border: claim.isAccepted ? Color.green.opacity(0.45) : Color.primary.opacity(0.08))
    }

    @ViewBuilder
    private var mediaFrame: some View {
        ZStack {
            RoundedRectangle(cornerRadius: 6, style: .continuous)
                .fill(Color.primary.opacity(0.045))
            if let nsImg = PoidhImageDecoder.image(from: media), let rawData = PoidhImageDecoder.data(from: media) {
                Button {
                    onPreview(PoidhMediaPreviewItem(
                        id: claim.id,
                        title: claim.displayTitle,
                        subtitle: "By \(claim.displayAuthor)",
                        imageData: rawData,
                        sourceURL: claim.uri.flatMap(URL.init(string:))
                    ))
                } label: {
                    Image(nsImage: nsImg)
                        .resizable()
                        .scaledToFill()
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                        .clipped()
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Preview proof image for \(claim.displayTitle)")
            } else if loadingMedia {
                VStack(spacing: 6) {
                    ProgressView().controlSize(.small)
                    Text("Loading proof media…").font(.caption2).foregroundStyle(.secondary)
                }
            } else if let mediaError {
                VStack(spacing: 6) {
                    Image(systemName: "photo.badge.exclamationmark")
                        .font(.title3)
                        .foregroundStyle(.secondary)
                    Text(verbatim: mediaError)
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                        .multilineTextAlignment(.center)
                        .lineLimit(2)
                        .padding(.horizontal, 8)
                    Button("Retry", action: onRetryMedia)
                        .controlSize(.mini)
                }
            } else {
                VStack(spacing: 4) {
                    Image(systemName: "doc.text.image")
                        .font(.title3)
                        .foregroundStyle(.tertiary)
                    Text(claim.uri?.isEmpty == false ? "External proof link" : "No media attached")
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                }
            }
        }
        .frame(height: 148)
        .frame(maxWidth: .infinity)
        .clipShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
    }
}

struct PoidhMediaLightboxSheet: View {
    let item: PoidhMediaPreviewItem
    let onOpenExternal: (URL) -> Void
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        ActionSheetChrome(
            title: item.title,
            subtitle: item.subtitle,
            symbol: "photo",
            width: 680,
            minWidth: 360,
            height: 540,
            onDismissRequest: { dismiss() }
        ) {
            VStack(spacing: 12) {
                if let img = NSImage(data: item.imageData) {
                    Image(nsImage: img)
                        .resizable()
                        .scaledToFit()
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                        .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                }
            }
            .padding(16)
        } footer: {
            if let url = item.sourceURL, url.scheme == "https" {
                Button("Open Source Link…") { onOpenExternal(url) }
                    .fixedSize()
            }
            Spacer()
            Button("Done") { dismiss() }
                .buttonStyle(.cloakProminent)
                .keyboardShortcut(.cancelAction)
                .fixedSize()
        }
    }
}

// MARK: - Full Community Discussion Section

struct PoidhCommentsSection: View {
    let comments: [PoidhComment]
    var now: Date = .now
    @State private var query = ""
    @State private var expandedCommentIDs: Set<String> = []

    private var filteredComments: [PoidhComment] {
        let q = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !q.isEmpty else { return comments }
        return comments.filter { c in
            c.body.lowercased().contains(q)
                || c.displayAuthor.lowercased().contains(q)
                || c.authorAddress.lowercased().contains(q)
        }
    }

    var body: some View {
        let shown = filteredComments
        LazyVStack(alignment: .leading, spacing: 8) {
            Text(comments.count == 1 ? "Discussion (1 comment)" : "Discussion (\(comments.count.formatted()) comments)")
                .font(.headline)
                .monospacedDigit()
            PoidhInlineFilterBar(
                prompt: "Filter comments by author or text",
                query: $query,
                shownCount: shown.count,
                totalCount: comments.count
            )
            if shown.isEmpty && !comments.isEmpty {
                PoidhEmptyFilterRow(message: "No comments match this filter.") { query = "" }
            }
            ForEach(shown) { comment in
                let expanded = expandedCommentIDs.contains(comment.id)
                VStack(alignment: .leading, spacing: 4) {
                    AdaptiveSplitRow(spacing: 6) {
                        TMFlowLayout(spacing: 6) {
                            Text(verbatim: comment.displayAuthor)
                                .font(.caption.weight(.semibold))
                                .lineLimit(1)
                                .truncationMode(.middle)
                                .environment(\.layoutDirection, .leftToRight)
                                .help(comment.authorAddress)
                            if comment.isIssuer {
                                CalmStatusLabel("Issuer", .ready, sep: true)
                            }
                            if comment.parentId != nil {
                                Text("Reply")
                                    .font(.caption2)
                                    .foregroundStyle(.tertiary)
                            }
                        }
                    } trailing: {
                        HStack(spacing: 8) {
                            if comment.upvotes > 0 {
                                Label(PoidhMoney.compactCount(comment.upvotes), systemImage: "hand.thumbsup")
                                    .font(.caption2.monospacedDigit())
                                    .foregroundStyle(.secondary)
                                    .help("\(comment.upvotes.formatted()) \(comment.upvotes == 1 ? "upvote" : "upvotes")")
                            }
                            if let ts = comment.createdAt {
                                Text(PoidhMoney.shortTimestamp(ts, relativeTo: now))
                                    .font(.caption2)
                                    .foregroundStyle(.tertiary)
                            }
                        }
                        .fixedSize()
                    }
                    Text(verbatim: (!expanded && comment.body.count > 600) ? "\(comment.body.prefix(600))…" : comment.body)
                        .font(.callout)
                        .fixedSize(horizontal: false, vertical: true)
                    if comment.body.count > 600 {
                        Button(expanded ? "Collapse" : "Expand") {
                            if expanded {
                                expandedCommentIDs.remove(comment.id)
                            } else {
                                expandedCommentIDs.insert(comment.id)
                            }
                        }
                        .controlSize(.mini)
                    }
                }
                .padding(10)
                .padding(.leading, comment.parentId != nil ? 14 : 0)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(
                    Color.primary.opacity(comment.isIssuer ? 0.055 : 0.03),
                    in: RoundedRectangle(cornerRadius: 8, style: .continuous)
                )
            }
        }
    }
}

// MARK: - My POIDH Profile & Claim NFTs Tab

struct PoidhMyProfileTabView: View {
    @Bindable var store: PoidhStore
    let policy: PoidhPolicyContext
    let readLiveContext: @MainActor () -> PoidhLiveAuthContext
    let networkNotice: String?
    let onInspectBountyLink: (String) -> Void
    let onPreviewMedia: (PoidhMediaPreviewItem) -> Void
    @State private var nftsQuery = ""
    @State private var bountiesQuery = ""
    @State private var claimsQuery = ""

    private var validAddress: Bool {
        store.inspectedAccountAddress.trimmingCharacters(in: .whitespacesAndNewlines)
            .wholeMatch(of: /0x[0-9A-Fa-f]{40}/) != nil
    }

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 16) {
                AdaptiveSplitRow(minSpacer: nil) {
                    TextField("Your POIDH wallet or any 0x address", text: $store.inspectedAccountAddress)
                        .textFieldStyle(.roundedBorder)
                        .font(.callout.monospaced())
                        .environment(\.layoutDirection, .leftToRight)
                } trailing: {
                    HStack(spacing: 8) {
                        if let myAddr = store.walletStatus?.walletAddress,
                           myAddr.lowercased() != store.inspectedAccountAddress.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                        {
                            Button("My Wallet") {
                                store.inspectedAccountAddress = myAddr
                                Task { await store.loadAccountActivity(address: myAddr, policy: readLiveContext().policy) }
                            }
                            .fixedSize()
                        }
                        Button(store.loadingAccount ? "Loading…" : "Load Profile") {
                            Task { await store.loadAccountActivity(address: store.inspectedAccountAddress, policy: readLiveContext().policy) }
                        }
                        .buttonStyle(.cloakProminent)
                        .disabled(store.loadingAccount || networkNotice != nil || !validAddress)
                        .fixedSize()
                    }
                }

                if let err = store.accountError {
                    InlineNoticeBanner(err, tone: .attention)
                }

                if let account = store.accountActivity {
                    profileHeader(account)
                    if let nfts = account.nfts, !nfts.isEmpty {
                        nftGallerySection(nfts)
                    }
                    if let bounties = account.bounties, !bounties.isEmpty {
                        accountBountiesSection(bounties)
                    }
                    if let claims = account.claims, !claims.isEmpty {
                        accountClaimsSection(claims)
                    }
                } else if store.loadingAccount {
                    HStack(spacing: 8) {
                        ProgressView().controlSize(.small)
                        Text("Loading POIDH profile, bounties, and claim NFTs…")
                            .font(.callout)
                            .foregroundStyle(.secondary)
                    }
                    .padding(.vertical, 24)
                } else {
                    ContentUnavailableView {
                        Label("My POIDH", systemImage: "person.crop.square")
                    } description: {
                        Text(
                            "Create a POIDH Work Wallet or enter any 0x address to inspect your "
                                + "bounties, submitted claims, score, and collected claim NFTs."
                        )
                    } actions: {
                        if store.walletStatus?.configured != true {
                            PoidhCreateWalletButton(store: store, policy: policy)
                        }
                    }
                    .padding(.vertical, 32)
                }
            }
            .padding(16)
            .frame(maxWidth: 960, alignment: .leading)
            .frame(maxWidth: .infinity, alignment: .leading)
            .onChange(of: store.accountActivity?.address) { _, _ in
                nftsQuery = ""
                bountiesQuery = ""
                claimsQuery = ""
            }
        }
        .task(id: "\(store.walletStatus?.walletAddress ?? "")|\(networkNotice == nil)") {
            if store.accountActivity == nil,
               let addr = store.walletStatus?.walletAddress,
               !addr.isEmpty,
               networkNotice == nil
            {
                store.inspectedAccountAddress = addr
                await store.loadAccountActivity(address: addr, policy: readLiveContext().policy)
            }
        }
    }

    private func profileHeader(_ account: PoidhAccountActivityDTO) -> some View {
        let handle = PoidhMoney.displayHandle(
            name: account.profile?.name,
            farcaster: account.profile?.farcasterHandle,
            twitter: account.profile?.twitterHandle,
            address: account.address
        )
        let summary = account.summary
        return VStack(alignment: .leading, spacing: 12) {
            AdaptiveSplitRow(spacing: 10) {
                VStack(alignment: .leading, spacing: 3) {
                    Text(verbatim: handle)
                        .font(.title3.weight(.semibold))
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .help(handle)
                    Text(account.address)
                        .font(.caption.monospaced())
                        .foregroundStyle(.secondary)
                        .textSelection(.enabled)
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .environment(\.layoutDirection, .leftToRight)
                }
            } trailing: {
                if let score = account.poidhScore {
                    VStack(alignment: .trailing, spacing: 1) {
                        Text(score.formatted())
                            .font(.title2.weight(.bold))
                            .monospacedDigit()
                            .lineLimit(1)
                            .minimumScaleFactor(0.8)
                        Text("POIDH score").font(.caption2).foregroundStyle(.secondary)
                    }
                    .fixedSize()
                }
            }
            TMFlowLayout(spacing: 10, lineSpacing: 8) {
                statChip("Bounties Created", value: summary?.bountiesCreated ?? 0)
                statChip("Claims Submitted", value: summary?.claimsSubmitted ?? 0)
                statChip("Claims Won", value: summary?.claimsWon ?? 0)
                statChip("Claim NFTs", value: summary?.nftsHeld ?? account.nfts?.count ?? 0)
            }
        }
        .poidhCard()
    }

    private func statChip(_ label: String, value: Int) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(PoidhMoney.compactCount(value))
                .font(.headline.monospacedDigit())
                .lineLimit(1)
                .minimumScaleFactor(0.8)
                .help("\(value.formatted()) \(label.lowercased())")
            Text(label).font(.caption2).foregroundStyle(.secondary).lineLimit(1)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
    }

    private func nftGallerySection(_ nfts: [PoidhAccountActivityDTO.AccountNFT]) -> some View {
        let q = nftsQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let shown = q.isEmpty ? nfts : nfts.filter { nft in
            (nft.title ?? nft.name ?? "").lowercased().contains(q)
                || (nft.uri ?? nft.proofUri ?? "").lowercased().contains(q)
                || nft.id.lowercased().contains(q)
        }
        return LazyVStack(alignment: .leading, spacing: 8) {
            Text(nfts.count == 1 ? "Collected Claim NFT (1)" : "Collected Claim NFTs (\(nfts.count.formatted()))")
                .font(.headline)
                .monospacedDigit()
            PoidhInlineFilterBar(
                prompt: "Filter collected NFTs by title or ID",
                query: $nftsQuery,
                shownCount: shown.count,
                totalCount: nfts.count
            )
            if shown.isEmpty && !nfts.isEmpty {
                PoidhEmptyFilterRow(message: "No claim NFTs match this filter.") { nftsQuery = "" }
            }
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 180, maximum: 260), spacing: 12)], spacing: 12) {
                ForEach(shown) { nft in
                    let uri = nft.uri ?? nft.proofUri ?? nft.image ?? ""
                    let media = store.claimMedia[uri]
                    let mediaErr = uri.isEmpty ? nil : store.mediaErrors[uri]
                    let nftTitle = nft.title ?? nft.name ?? "Claim NFT"
                    VStack(alignment: .leading, spacing: 6) {
                        ZStack {
                            RoundedRectangle(cornerRadius: 6, style: .continuous).fill(Color.primary.opacity(0.05))
                            if let img = PoidhImageDecoder.image(from: media), let raw = PoidhImageDecoder.data(from: media) {
                                Button {
                                    onPreviewMedia(PoidhMediaPreviewItem(
                                        id: nft.id,
                                        title: nftTitle,
                                        subtitle: "POIDH Claim NFT",
                                        imageData: raw,
                                        sourceURL: URL(string: uri)
                                    ))
                                } label: {
                                    Image(nsImage: img).resizable().scaledToFill().frame(maxWidth: .infinity, maxHeight: .infinity).clipped()
                                }
                                .buttonStyle(.plain)
                            } else if store.loadingMediaURIs.contains(uri) {
                                ProgressView().controlSize(.small)
                            } else if let mediaErr {
                                VStack(spacing: 4) {
                                    Image(systemName: "photo.badge.exclamationmark").foregroundStyle(.secondary)
                                    Text(verbatim: mediaErr)
                                        .font(.caption2)
                                        .foregroundStyle(.secondary)
                                        .multilineTextAlignment(.center)
                                        .lineLimit(2)
                                        .padding(.horizontal, 6)
                                    Button("Retry") {
                                        Task { await store.retryClaimMedia(uri: uri, policy: readLiveContext().policy) }
                                    }
                                    .controlSize(.mini)
                                }
                            } else {
                                Image(systemName: "photo").foregroundStyle(.tertiary)
                            }
                        }
                        .frame(height: 128)
                        .clipShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
                        Text(verbatim: nftTitle)
                            .font(.caption.weight(.medium))
                            .lineLimit(2)
                            .help(nftTitle)
                    }
                    .poidhCard(padding: 8, radius: 8)
                    .task(id: "\(uri)|\(networkNotice == nil)") {
                        if !uri.isEmpty && networkNotice == nil {
                            await store.loadClaimMedia(uri: uri, policy: readLiveContext().policy)
                        }
                    }
                }
            }
        }
    }

    private func accountBountiesSection(_ bounties: [PoidhAccountActivityDTO.AccountBounty]) -> some View {
        let q = bountiesQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let shown = q.isEmpty ? bounties : bounties.filter { b in
            (b.title ?? "").lowercased().contains(q)
                || (b.album ?? "").lowercased().contains(q)
                || (b.statusLabel ?? b.status ?? "").lowercased().contains(q)
                || (b.relationship ?? "").lowercased().contains(q)
        }
        return LazyVStack(alignment: .leading, spacing: 8) {
            Text(bounties.count == 1 ? "Bounties (1)" : "Bounties (\(bounties.count.formatted()))")
                .font(.headline)
                .monospacedDigit()
            PoidhInlineFilterBar(
                prompt: "Filter bounties by title, album, or status",
                query: $bountiesQuery,
                shownCount: shown.count,
                totalCount: bounties.count
            )
            if shown.isEmpty && !bounties.isEmpty {
                PoidhEmptyFilterRow(message: "No account bounties match this filter.") { bountiesQuery = "" }
            }
            ForEach(shown) { b in
                AdaptiveSplitRow(spacing: 8) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(verbatim: b.title ?? "Untitled bounty")
                            .font(.callout.weight(.medium))
                            .lineLimit(2)
                        TMFlowLayout(spacing: 6) {
                            if let st = b.statusLabel ?? b.status { CalmStatusLabel(st, .off) }
                            if let rel = b.relationship { Text(rel.capitalized).font(.caption).foregroundStyle(.secondary) }
                            if let album = b.album, !album.isEmpty { PoidhAlbumTag(album: album, capsule: false) }
                            if let usd = b.priceUsd.flatMap(PoidhMoney.formatUSD) {
                                Text(usd).font(.caption.weight(.semibold)).monospacedDigit()
                            }
                        }
                    }
                } trailing: {
                    if let url = b.url, !url.isEmpty {
                        Button("Inspect") { onInspectBountyLink(url) }
                            .controlSize(.small)
                            .fixedSize()
                    }
                }
                .padding(10)
                .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
            }
        }
    }

    private func accountClaimsSection(_ claims: [PoidhAccountActivityDTO.AccountClaim]) -> some View {
        let q = claimsQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let shown = q.isEmpty ? claims : claims.filter { c in
            (c.title ?? "").lowercased().contains(q)
                || (c.description ?? "").lowercased().contains(q)
                || (c.claimStatus ?? "").lowercased().contains(q)
        }
        return LazyVStack(alignment: .leading, spacing: 8) {
            Text(claims.count == 1 ? "Submitted Claims (1)" : "Submitted Claims (\(claims.count.formatted()))")
                .font(.headline)
                .monospacedDigit()
            PoidhInlineFilterBar(
                prompt: "Filter submitted claims by title or status",
                query: $claimsQuery,
                shownCount: shown.count,
                totalCount: claims.count
            )
            if shown.isEmpty && !claims.isEmpty {
                PoidhEmptyFilterRow(message: "No submitted claims match this filter.") { claimsQuery = "" }
            }
            ForEach(shown) { c in
                AdaptiveSplitRow(spacing: 8) {
                    VStack(alignment: .leading, spacing: 2) {
                        TMFlowLayout(spacing: 6) {
                            Text(verbatim: c.title ?? "Claim")
                                .font(.callout.weight(.medium))
                                .lineLimit(2)
                            if c.isAccepted == true { CalmStatusLabel("Won", .ready, sep: true) }
                            else if let st = c.claimStatus { CalmStatusLabel(st.capitalized, .off, sep: true) }
                        }
                        if let desc = c.description, !desc.isEmpty {
                            Text(verbatim: desc).font(.caption).foregroundStyle(.secondary).lineLimit(2)
                        }
                    }
                } trailing: {
                    if let cid = c.claimId {
                        Text("#\(cid.formatted())").font(.caption2.monospacedDigit()).foregroundStyle(.tertiary).fixedSize()
                    }
                }
                .padding(10)
                .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
            }
        }
    }
}

// MARK: - Post Bounty & Private Drafts Tab

struct PoidhPostTabView: View {
    @Bindable var store: PoidhStore
    let policy: PoidhPolicyContext
    let networkNotice: String?
    let onCreateNew: () -> Void
    let onOpenDraft: (PoidhLocalDraftDTO) -> Void
    var onOpenWallet: (() -> Void)? = nil
    @State private var draftsQuery = ""

    private var filteredDrafts: [PoidhLocalDraftDTO] {
        let q = draftsQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !q.isEmpty else { return store.drafts }
        return store.drafts.filter { d in
            d.name.lowercased().contains(q)
                || d.description.lowercased().contains(q)
                || d.network.lowercased().contains(q)
        }
    }

    var body: some View {
        let offlineOrNoWallet = networkNotice != nil || store.walletStatus?.configured != true
        let shownDrafts = filteredDrafts
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 16) {
                VStack(alignment: .leading, spacing: 10) {
                    Text("Post a Proof Bounty")
                        .font(.title3.weight(.semibold))
                    Text("Escrow ETH on Base, Arbitrum, or Ethereum. Draft privately on this Mac (0600, zero network traffic) or publish directly on POIDH v3 with simulation and Touch ID.")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    TMFlowLayout(spacing: 8) {
                        Button(offlineOrNoWallet ? "New Private Draft…" : "New Bounty…", action: onCreateNew)
                            .buttonStyle(.cloakProminent)
                            .fixedSize()
                        if store.walletStatus?.configured != true {
                            PoidhCreateWalletButton(store: store, policy: policy, prominent: false)
                        } else if store.allLoadedBalancesZero, let onOpenWallet {
                            Button("Fund Wallet in Wallet Tab…", action: onOpenWallet)
                                .fixedSize()
                        }
                    }
                    if networkNotice != nil {
                        Text("Private drafts save locally while offline; connect to simulate and publish on chain.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }
                .poidhCard(padding: 16)

                LazyVStack(alignment: .leading, spacing: 8) {
                    Text(store.drafts.count == 1 ? "Private Local Draft (1)" : "Private Local Drafts (\(store.drafts.count.formatted()))")
                        .font(.headline)
                        .monospacedDigit()
                    if store.drafts.isEmpty {
                        Text("No saved drafts yet. Drafts stay strictly local on this Mac until you publish on chain.")
                            .font(.callout)
                            .foregroundStyle(.secondary)
                    } else {
                        PoidhInlineFilterBar(
                            prompt: "Filter local drafts by title, description, or chain",
                            query: $draftsQuery,
                            shownCount: shownDrafts.count,
                            totalCount: store.drafts.count
                        )
                        if shownDrafts.isEmpty {
                            PoidhEmptyFilterRow(message: "No local drafts match this filter.") { draftsQuery = "" }
                        }
                        ForEach(shownDrafts) { draft in
                            AdaptiveSplitRow(spacing: 10) {
                                VStack(alignment: .leading, spacing: 3) {
                                    Text(verbatim: draft.name)
                                        .font(.callout.weight(.semibold))
                                        .lineLimit(2)
                                    TMFlowLayout(spacing: 8) {
                                        Text(draft.amountEth).font(.caption.weight(.semibold)).monospacedDigit()
                                        Text(draft.network.capitalized).font(.caption).foregroundStyle(.secondary)
                                        CalmStatusLabel(draft.isOpen ? "Open pool" : "Solo", .off, sep: true)
                                    }
                                    if !draft.description.isEmpty {
                                        Text(verbatim: draft.description).font(.caption).foregroundStyle(.secondary).lineLimit(2)
                                    }
                                }
                            } trailing: {
                                HStack(spacing: 6) {
                                    Button("Continue…") { onOpenDraft(draft) }
                                        .buttonStyle(.cloakProminent)
                                        .controlSize(.small)
                                        .fixedSize()
                                    Button("Delete", role: .destructive) {
                                        Task { await store.deleteDraft(draft.draftId, policy: policy) }
                                    }
                                    .controlSize(.small)
                                    .disabled(store.deletingDraftIDs.contains(draft.draftId))
                                    .fixedSize()
                                }
                            }
                            .poidhCard(padding: 12, radius: 8)
                        }
                    }
                }
            }
            .padding(16)
            .frame(maxWidth: 840, alignment: .leading)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}

// MARK: - Wallet, Private Funds Bridge, IPFS Pinning & Activity Tab

struct PoidhWalletTabView: View {
    @Bindable var store: PoidhStore
    let policy: PoidhPolicyContext
    let readLiveContext: @MainActor () -> PoidhLiveAuthContext
    let networkNotice: String?
    let onWithdraw: (PoidhID.Network, String) -> Void
    let onReviewProposal: (PoidhOpRecordDTO) -> Void
    let onOpenPrivateFunds: () -> Void
    @State private var showDepositToPrivateSheet = false
    @State private var pinningProvider = "pinataJwt"
    @State private var pinataJWT = ""
    @State private var kuboURL = "http://127.0.0.1:5001"
    @State private var pinningSavedNotice: String?
    @State private var copiedAddressNotice = false
    @State private var withdrawalAddress = ""
    @State private var withdrawalNetwork: PoidhID.Network = .base
    @State private var opsQuery = ""
    @State private var showImportKey = false
    @State private var importKeyInput = ""
    @State private var walletNotice: String?
    @State private var exportingKey = false
    @State private var walletActionGen = 0

    private var filteredOps: [PoidhOpRecordDTO] {
        let q = opsQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !q.isEmpty else { return store.ops }
        return store.ops.filter { op in
            op.actionLabel.lowercased().contains(q)
                || op.network.lowercased().contains(q)
                || op.status.label.lowercased().contains(q)
                || (op.proposedBy?.lowercased().contains(q) ?? false)
                || (op.txHash?.lowercased().contains(q) ?? false)
        }
    }

    private var validWithdrawalAddress: Bool {
        withdrawalAddress.trimmingCharacters(in: .whitespacesAndNewlines)
            .wholeMatch(of: /0x[0-9A-Fa-f]{40}/) != nil
    }

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 16) {
                walletCard
                privateFundsCard
                ipfsPinningCard
                activityCard
                anyAddressWithdrawCard
            }
            .padding(16)
            .frame(maxWidth: 920, alignment: .leading)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .sheet(isPresented: $showDepositToPrivateSheet) {
            SendToPrivateWalletSheet(initialSourceKind: .poidh)
        }
        .task(id: "\(store.walletStatus?.walletAddress ?? "")|\(networkNotice == nil)") {
            let live = readLiveContext()
            guard live.connection.canRead, store.walletStatus?.configured == true else { return }
            for net in PoidhID.Network.allCases where store.walletBalances[net] == nil {
                await store.refreshWalletBalance(network: net, policy: live.policy)
            }
        }
        .onDisappear {
            walletActionGen &+= 1
            exportingKey = false
            importKeyInput = ""
            showImportKey = false
        }
    }

    private var walletCard: some View {
        VStack(alignment: .leading, spacing: 12) {
            AdaptiveSplitRow(spacing: 8) {
                VStack(alignment: .leading, spacing: 2) {
                    Text("POIDH Work Wallet (EOA)")
                        .font(.headline)
                    Text("Dedicated v3 EOA sealed locally on this Mac and backed up in .cloakvault.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            } trailing: {
                if store.walletStatus?.configured == true {
                    TMFlowLayout(spacing: 6, lineSpacing: 4) {
                        Button(exportingKey ? "Authorizing…" : "Export Key") {
                            walletActionGen &+= 1
                            let gen = walletActionGen
                            Task {
                                exportingKey = true
                                walletNotice = nil
                                defer { if walletActionGen == gen { exportingKey = false } }
                                let live = readLiveContext()
                                if let key = await store.exportWalletPrivateKey(
                                    policy: live.policy,
                                    policyProvider: readLiveContext
                                ), walletActionGen == gen {
                                    ConcealedClipboard.copy(key, clearAfter: 30)
                                    walletNotice = "Private key copied to concealed clipboard (auto-clears in 30s)."
                                }
                            }
                        }
                        .controlSize(.small)
                        .disabled(exportingKey || store.loadingWallet)
                        .fixedSize()

                        Button("Refresh All Chains") {
                            Task {
                                let live = readLiveContext()
                                for net in PoidhID.Network.allCases {
                                    await store.refreshWalletBalance(network: net, policy: live.policy)
                                }
                                await store.refreshEthUsdPrice(network: .base, policy: live.policy)
                            }
                        }
                        .controlSize(.small)
                        .disabled(networkNotice != nil)
                        .fixedSize()
                    }
                } else {
                    TMFlowLayout(spacing: 6, lineSpacing: 4) {
                        Button(showImportKey ? "Cancel Import" : "Import Key") {
                            walletActionGen &+= 1
                            showImportKey.toggle()
                            importKeyInput = ""
                            walletNotice = nil
                        }
                        .controlSize(.small)
                        .disabled(store.loadingWallet)
                        .fixedSize()

                        PoidhCreateWalletButton(store: store, policy: policy)
                    }
                }
            }

            if store.walletStatus?.configured != true && showImportKey {
                VStack(alignment: .leading, spacing: 8) {
                    Text("Import an existing EVM private key into the isolated POIDH vault (input clears immediately).")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    HStack(spacing: 8) {
                        SecureField("0x… 64-hex private key", text: $importKeyInput)
                            .textFieldStyle(.roundedBorder)
                            .font(.callout.monospaced())
                            .frame(minWidth: 0, maxWidth: .infinity)
                        Button(store.loadingWallet ? "Importing…" : "Import") {
                            walletActionGen &+= 1
                            let gen = walletActionGen
                            let candidate = importKeyInput
                            importKeyInput = ""
                            Task {
                                walletNotice = nil
                                let ok = await store.importWallet(
                                    privateKeyHex: candidate,
                                    policy: readLiveContext().policy
                                )
                                if ok && walletActionGen == gen {
                                    showImportKey = false
                                    walletNotice = "Imported POIDH Work Wallet into local vault."
                                }
                            }
                        }
                        .buttonStyle(.cloakProminent)
                        .controlSize(.small)
                        .disabled(
                            store.loadingWallet
                                || importKeyInput.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                        )
                        .fixedSize()
                    }
                }
            }

            if let notice = walletNotice {
                Text(verbatim: notice)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }

            if let addr = store.walletStatus?.walletAddress {
                AdaptiveSplitRow(spacing: 8) {
                    TMFlowLayout(spacing: 8, lineSpacing: 4) {
                        CalmStatusLabel("EOA Ready", .ready, symbol: "key.fill")
                        Text(addr)
                            .font(.callout.monospaced())
                            .textSelection(.enabled)
                            .lineLimit(1)
                            .truncationMode(.middle)
                            .environment(\.layoutDirection, .leftToRight)
                            .help(addr)
                    }
                } trailing: {
                    CopyButton("Copy POIDH wallet address", side: 20, text: addr)
                }

                if store.allLoadedBalancesZero {
                    InlineNoticeBanner(
                        "0 ETH on checked chains — send ETH to this address (or fund privately below) "
                            + "on Base or Arbitrum (<$0.01 gas) before submitting claims or posting bounties.",
                        tone: .working
                    )
                }

                Divider()

                ForEach(PoidhID.Network.allCases) { net in
                    let bal = store.walletBalances[net]
                    let loading = store.loadingBalanceNetworks.contains(net)
                    let rate = store.ethUsdRates[net]?.priceUsd ?? store.primaryEthUsdRate
                    AdaptiveSplitRow(spacing: 8) {
                        TMFlowLayout(spacing: 10, lineSpacing: 4) {
                            PoidhChainDot(network: net)
                            if let bal {
                                VStack(alignment: .leading, spacing: 1) {
                                    let usd = PoidhMoney.usdLabel(amountWei: bal.balanceWei, indexedPriceUsd: nil, ethUsdRate: rate)
                                    Text(verbatim: usd.map { "\(bal.balanceEth) (\($0))" } ?? bal.balanceEth)
                                        .font(.callout.weight(.medium))
                                        .monospacedDigit()
                                        .fixedSize(horizontal: false, vertical: true)
                                    Text(verbatim: "Pending withdrawal: \(bal.pendingWithdrawalEth)")
                                        .font(.caption)
                                        .monospacedDigit()
                                        .foregroundStyle(bal.hasWithdrawable ? .green : .secondary)
                                        .fixedSize(horizontal: false, vertical: true)
                                }
                            } else {
                                Text(loading ? "Checking…" : "Not loaded yet")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                        }
                    } trailing: {
                        HStack(spacing: 6) {
                            if let bal, bal.hasWithdrawable, bal.isEoa, networkNotice == nil {
                                Button("Withdraw…") { onWithdraw(net, bal.pendingWithdrawalEth) }
                                    .buttonStyle(.cloakProminent)
                                    .controlSize(.small)
                                    .fixedSize()
                            }
                            Button(loading ? "…" : "Check") {
                                Task { await store.refreshWalletBalance(network: net, policy: readLiveContext().policy) }
                            }
                            .controlSize(.small)
                            .disabled(loading || networkNotice != nil)
                            .fixedSize()
                        }
                    }
                }
            }
            if let err = store.walletError {
                Text(verbatim: err).font(.caption).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
            }
        }
        .poidhCard()
    }

    private var privateFundsCard: some View {
        VStack(alignment: .leading, spacing: 10) {
            VStack(alignment: .leading, spacing: 2) {
                Label("Private Funds Bridge (Privacy Pools v2 · Tor)", systemImage: "lock.shield")
                    .font(.headline)
                Text("Fund your isolated POIDH EOA from shielded Base ETH, or sweep Base bounty winnings back into Private Funds over Tor.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            let baseBalance = store.walletBalances[.base]
            let baseZero = baseBalance?.isZeroBalance == true
            TMFlowLayout(spacing: 8) {
                Button {
                    if let addr = store.walletStatus?.walletAddress {
                        Clipboard.copy(addr)
                        copiedAddressNotice = true
                    }
                    onOpenPrivateFunds()
                } label: {
                    Label("Fund Privately from Private Funds…", systemImage: "arrow.down.left.circle")
                }
                .disabled(store.walletStatus?.configured != true)
                .help("Copies your POIDH EOA address and opens Private Funds to withdraw shielded ETH over Tor.")

                Button {
                    showDepositToPrivateSheet = true
                } label: {
                    Label("Shield POIDH Winnings to Private Funds…", systemImage: "arrow.up.right.circle")
                }
                .buttonStyle(.cloakProminent)
                .disabled(store.walletStatus?.configured != true || networkNotice != nil || baseZero)
            }
            if copiedAddressNotice {
                Text("POIDH address copied — paste it as the recipient in Private Funds.")
                    .font(.caption2)
                    .foregroundStyle(.secondary)
            } else if baseZero {
                Text("Deposit or withdraw Base ETH into your POIDH wallet before shielding winnings to Private Funds.")
                    .font(.caption2)
                    .foregroundStyle(.secondary)
            }
        }
        .poidhCard()
    }

    private var ipfsPinningCard: some View {
        VStack(alignment: .leading, spacing: 10) {
            AdaptiveSplitRow(spacing: 8) {
                VStack(alignment: .leading, spacing: 2) {
                    Text("IPFS Proof Pinning (1-Click Claim Uploads)")
                        .font(.headline)
                    Text("Bring your own Pinata JWT or local IPFS (Kubo) node. Credentials are sealed locally (0600) — Cloak never embeds shared upload keys.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            } trailing: {
                if let st = store.pinningStatus, st.configured {
                    let allowed = st.isAllowed(under: policy)
                    CalmStatusLabel(allowed ? "Connected" : "Paused · needs All modes", allowed ? .ready : .attention)
                }
            }

            if let st = store.pinningStatus, st.configured {
                AdaptiveSplitRow(spacing: 8) {
                    Text(verbatim: "\(st.endpointDisplay ?? "IPFS") · sealed in \(st.secretBacking)")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                } trailing: {
                    Button("Disconnect", role: .destructive) {
                        Task { await store.clearPinningConfig(policy: policy) }
                    }
                    .controlSize(.small)
                    .fixedSize()
                }
                if !st.isAllowed(under: policy) {
                    InlineNoticeBanner(
                        st.provider == "localKubo"
                            ? "Local IPFS (Kubo) is paused under your current posture because it announces "
                                + "CIDs to the public IPFS network. Switch to All modes with Strict Offline Session off to pin."
                            : "IPFS pinning is paused until POIDH network access is connected.",
                        tone: .attention
                    )
                }
            } else {
                Picker("Provider", selection: $pinningProvider) {
                    Text("Pinata JWT").tag("pinataJwt")
                    Text("Local IPFS (Kubo)").tag("localKubo")
                }
                .pickerStyle(.segmented)
                .frame(maxWidth: 320)

                if pinningProvider == "pinataJwt" {
                    SecureField("Pinata JWT", text: $pinataJWT, prompt: Text("eyJhbGciOi…"))
                        .textFieldStyle(.roundedBorder)
                        .environment(\.layoutDirection, .leftToRight)
                } else {
                    TextField("Local Kubo RPC URL", text: $kuboURL, prompt: Text("http://127.0.0.1:5001"))
                        .textFieldStyle(.roundedBorder)
                        .environment(\.layoutDirection, .leftToRight)
                    Text("Local Kubo publishes CIDs to the public IPFS network and requires All modes with Strict Offline Session off.")
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                AdaptiveSplitRow(spacing: 8) {
                    if let pinningSavedNotice {
                        Text(pinningSavedNotice).font(.caption).foregroundStyle(.green)
                    } else {
                        EmptyView()
                    }
                } trailing: {
                    Button("Save Pinning Config") {
                        Task {
                            let ok = await store.savePinningConfig(
                                provider: pinningProvider,
                                jwt: pinningProvider == "pinataJwt" ? pinataJWT : nil,
                                kuboURL: pinningProvider == "localKubo" ? kuboURL : nil,
                                policy: policy
                            )
                            if ok {
                                pinataJWT = ""
                                pinningSavedNotice = "Sealed locally."
                            }
                        }
                    }
                    .buttonStyle(.cloakProminent)
                    .controlSize(.small)
                    .disabled(pinningProvider == "pinataJwt" && pinataJWT.trimmingCharacters(in: .whitespacesAndNewlines).count < 16)
                    .fixedSize()
                }
            }
            if let err = store.pinningError {
                Text(verbatim: err).font(.caption).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
            }
        }
        .poidhCard()
    }

    private var activityCard: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text("Transaction & Proposal Activity").font(.headline)
                Spacer()
                Button("Refresh") { Task { await store.refreshOps(policy: policy) } }
                    .controlSize(.small)
                    .fixedSize()
            }
            if store.ops.isEmpty {
                Text("No POIDH transactions or agent proposals yet.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
            } else {
                let shownOps = filteredOps
                PoidhInlineFilterBar(
                    prompt: "Filter transactions by action, chain, status, agent, or hash",
                    query: $opsQuery,
                    shownCount: shownOps.count,
                    totalCount: store.ops.count
                )
                if shownOps.isEmpty {
                    PoidhEmptyFilterRow(message: "No transactions match this filter.") { opsQuery = "" }
                }
                LazyVStack(alignment: .leading, spacing: 8) {
                    ForEach(shownOps) { op in
                        AdaptiveSplitRow(spacing: 8) {
                            VStack(alignment: .leading, spacing: 3) {
                                TMFlowLayout(spacing: 6) {
                                    CalmStatusLabel(op.status.label, op.status.tone)
                                    Text(verbatim: "\(op.actionLabel) · \(op.network.capitalized)")
                                        .font(.callout.weight(.medium))
                                    if let proposer = op.proposedBy, !proposer.isEmpty {
                                        CalmStatusLabel(proposer, .off, sep: true)
                                    }
                                    if op.valueWei != "0" {
                                        Text(op.valueEth).font(.caption).monospacedDigit().foregroundStyle(.secondary)
                                    }
                                }
                                if let txHash = op.txHash {
                                    TMFlowLayout(spacing: 6) {
                                        Text(verbatim: "\(txHash.prefix(14))…\(txHash.suffix(6))")
                                            .font(.caption2.monospaced())
                                            .foregroundStyle(.secondary)
                                            .textSelection(.enabled)
                                            .environment(\.layoutDirection, .leftToRight)
                                            .help(txHash)
                                        CopyButton("Copy transaction hash", side: 16, text: txHash)
                                        if let block = op.blockNumber {
                                            Text("Block \(block.formatted())").font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                                        }
                                    }
                                }
                                if let err = op.lastError {
                                    Text(verbatim: err)
                                        .font(.caption2)
                                        .foregroundStyle(.secondary)
                                        .fixedSize(horizontal: false, vertical: true)
                                }
                            }
                        } trailing: {
                            if op.status == .prepared {
                                let liveEpoch = AgentHomeStore.shared.livePolicy?.policyEpoch ?? store.walletStatus?.livePolicyEpoch
                                let staleEpoch = op.isPolicyEpochDrifted(livePolicyEpoch: liveEpoch)
                                HStack(spacing: 6) {
                                    if op.isExpired {
                                        CalmStatusLabel("Expired", .off)
                                    } else if staleEpoch {
                                        CalmStatusLabel("Stale Epoch", .blocked)
                                    } else {
                                        Button("Review & Sign…") { onReviewProposal(op) }
                                            .buttonStyle(.cloakProminent)
                                            .controlSize(.small)
                                            .fixedSize()
                                    }
                                    Button("Dismiss") { Task { await store.dismissPreparedOp(op.opId, policy: policy) } }
                                        .controlSize(.small)
                                        .fixedSize()
                                }
                            } else if op.status.needsReconciliation && networkNotice == nil {
                                Button(store.reconcilingOpIDs.contains(op.opId) ? "Checking…" : "Refresh") {
                                    Task { await store.reconcileOp(op.opId, policy: readLiveContext().policy) }
                                }
                                .controlSize(.small)
                                .disabled(store.reconcilingOpIDs.contains(op.opId))
                                .fixedSize()
                            }
                        }
                        Divider()
                    }
                }
            }
        }
        .poidhCard()
    }

    private var anyAddressWithdrawCard: some View {
        let addrBinding = Binding(get: { withdrawalAddress }, set: { withdrawalAddress = String($0.prefix(64)) })
        return VStack(alignment: .leading, spacing: 8) {
            Text("Check Withdrawable ETH for Any Address")
                .font(.subheadline.weight(.semibold))
            AdaptiveSplitRow(minSpacer: nil) {
                TextField("0x EVM address", text: addrBinding)
                    .textFieldStyle(.roundedBorder)
                    .environment(\.layoutDirection, .leftToRight)
            } trailing: {
                TMFlowLayout(spacing: 8) {
                    Picker("Chain", selection: $withdrawalNetwork) {
                        ForEach(PoidhID.Network.allCases) { Text($0.name).tag($0) }
                    }
                    .labelsHidden()
                    .fixedSize()
                    Button(store.checkingWithdrawal ? "Checking…" : "Check") {
                        Task {
                            await store.checkPendingWithdrawals(
                                network: withdrawalNetwork,
                                address: withdrawalAddress,
                                policy: readLiveContext().policy
                            )
                        }
                    }
                    .disabled(store.checkingWithdrawal || networkNotice != nil || !validWithdrawalAddress)
                    .fixedSize()
                }
            }
            if !withdrawalAddress.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && !validWithdrawalAddress {
                Text("Enter a valid 42-character 0x EVM address.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            if let check = store.withdrawalCheck {
                Text(verbatim: "\(check.network.capitalized) Withdrawable ETH: \(check.amountEth) (\(check.verifiedViaTor ? "Tor" : "Direct HTTPS"))")
                    .font(.caption)
                    .monospacedDigit()
                    .textSelection(.enabled)
            } else if let err = store.withdrawalError {
                Text(verbatim: err).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
        }
        .poidhCard()
    }
}
