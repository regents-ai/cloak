import AppKit
import CloakControl
import SwiftUI

/// Official bundled brand artwork loaded from `Contents/Resources/Logos` (with SwiftPM `Bundle.module` fallback).
enum BrandLogoAsset: String, CaseIterable {
    case near, phala, blackthorn, boundless, venice, surplus, chutes, orbio
    case openGradient = "opengradient", prime, openRouter = "openrouter", pearl, engy
    case deepInfra = "deepinfra", akashMl = "akashml", malibu, gray
    case darkbloom, darkbloomWordmark = "darkbloom-wordmark", antseed, taskmarket, visa, poidh
    case arkhai, yukon, bio, molecule, imd
    case privacyPools = "privacy-pools", railgun, zcash, aztec, techtree
    case tempo, tempoWordmark = "tempo-wordmark", base, qwen, thinkingMachines = "thinking-machines"
    case tacit, seal, monerium

    private static let templates: Set<Self> = [
        .boundless, .chutes, .prime, .pearl, .akashMl, .darkbloomWordmark, .antseed, .visa,
        .arkhai, .molecule, .privacyPools, .tempo, .tempoWordmark, .base, .qwen, .thinkingMachines,
    ]
    private static let tiled: Set<Self> = [
        .near, .phala, .blackthorn, .venice, .surplus, .malibu, .gray, .taskmarket, .poidh, .yukon, .bio, .imd, .techtree, .monerium,
    ]
    var isTemplate: Bool { Self.templates.contains(self) }
    var clipsTile: Bool { Self.tiled.contains(self) }
    var hasLightTile: Bool { self == .venice || self == .surplus || self == .imd }
    func resourceName(dark: Bool) -> String {
        (self == .openGradient || self == .openRouter) ? "\(rawValue)-\(dark ? "dark" : "light")" : rawValue
    }
    var fallbackSymbol: String {
        switch self {
        case .darkbloom: "bolt.fill"
        case .antseed: "leaf.fill"
        case .malibu: "water.waves"
        case .taskmarket: "briefcase.fill"
        case .visa: "creditcard"
        case .poidh: "briefcase.fill"
        case .arkhai: "server.rack"
        case .yukon: "mountain.2"
        case .bio, .molecule: "atom"
        case .imd: "point.3.connected.trianglepath.dotted"
        case .privacyPools, .railgun, .aztec: "lock.shield.fill"
        case .zcash: "shield.lefthalf.filled"
        case .pearl: "sparkles.rectangle.stack.fill"
        case .blackthorn: "lock.shield.fill"
        case .gray: "shield.lefthalf.filled"
        case .openGradient: "checkmark.shield.fill"
        case .techtree: "network"
        default: "circle.grid.2x2"
        }
    }
}

@MainActor
private enum BrandLogoCache {
    private static var images: [String: NSImage] = [:]
    static func image(named name: String, template: Bool) -> NSImage? {
        let key = template ? "t:\(name)" : name
        if let hit = images[key] { return hit }
        let url = Bundle.main.url(forResource: name, withExtension: "png", subdirectory: "Logos")
            ?? Bundle.module.url(forResource: name, withExtension: "png", subdirectory: "Logos")
        guard let url, let img = NSImage(contentsOf: url) else { return nil }
        img.isTemplate = template
        images[key] = img
        return img
    }
}

struct BrandLogoView: View {
    let asset: BrandLogoAsset; var size: CGFloat = 18; var width: CGFloat? = nil
    @Environment(\.colorScheme) private var colorScheme
    var body: some View {
        let w = width ?? size
        let shape = RoundedRectangle(cornerRadius: max(3, size * 0.22), style: .continuous)
        Group {
            if let img = BrandLogoCache.image(named: asset.resourceName(dark: colorScheme == .dark), template: asset.isTemplate) {
                let view = Image(nsImage: img)
                    .renderingMode(asset.isTemplate ? .template : .original)
                    .resizable().interpolation(.high).scaledToFit()
                    .frame(width: w, height: size)
                if asset.clipsTile {
                    view.clipShape(shape)
                        .overlay { if asset.hasLightTile { shape.strokeBorder(Color.primary.opacity(0.12), lineWidth: 0.5) } }
                } else {
                    view
                }
            } else {
                Image(systemName: asset.fallbackSymbol).font(.system(size: size * 0.85, weight: .semibold)).frame(width: w, height: size)
            }
        }
        .accessibilityHidden(true)
    }
}

/// Authentic 13-block pixel-grid Regents Crown mark backed by `RegentsCrownGeometry`.
struct RegentsLogoMark: Shape {
    func path(in rect: CGRect) -> Path {
        let (rects, rx) = RegentsCrownGeometry.blockRects(in: rect)
        var path = Path()
        for block in rects { path.addRoundedRect(in: block, cornerSize: CGSize(width: rx, height: rx)) }
        return path
    }
}

struct RegentsMarkGlyph: View {
    var width: CGFloat = 19
    var body: some View { RegentsLogoMark().fill(.foreground).frame(width: width, height: width * 0.6).accessibilityHidden(true) }
}

struct BoundlessTempoMarks: View { var body: some View { HStack(spacing: 6) { BrandLogoView(asset: .boundless, size: 16); BrandLogoView(asset: .tempo, size: 13) }.accessibilityHidden(true) } }
struct BoundlessTempoButton: View { var arrowEdge: Edge = .bottom; var body: some View { InfoButton("Boundless and Tempo", hint: BoundlessTempoNote.words, arrowEdge: arrowEdge) { BoundlessTempoMarks() } note: { BoundlessTempoNote() } } }
struct BoundlessTempoNote: View {
    static let words = "• Pay from a USDC.e deposit on Tempo.\n• Close it to reclaim unused funds."
    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(Self.words).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            CloakExternalLink("Boundless Guide", url: URL(string: IntegrationCardSpec.boundlessGuide)!)
                .buttonStyle(.link)
        }.font(.callout).padding(14).frame(width: 310, alignment: .leading)
    }
}

struct EthereumMark: View {
    var size: CGFloat = 18
    var body: some View {
        Canvas { ctx, sz in
            let s = min(sz.width, sz.height) / 24, ox = (sz.width - 24 * s) / 2, oy = (sz.height - 24 * s) / 2
            func poly(_ pts: [(CGFloat, CGFloat)]) -> Path {
                var p = Path()
                for (i, pt) in pts.enumerated() { let c = CGPoint(x: ox + pt.0 * s, y: oy + pt.1 * s); if i == 0 { p.move(to: c) } else { p.addLine(to: c) } }
                p.closeSubpath(); return p
            }
            ctx.fill(poly([(12, 2.2), (5.8, 12.3), (12, 16), (18.2, 12.3)]), with: .style(.primary))
            ctx.fill(poly([(12, 17.5), (5.8, 13.8), (12, 21.8), (18.2, 13.8)]), with: .style(.primary.opacity(0.65)))
        }
        .frame(width: size, height: size).accessibilityHidden(true)
    }
}

struct ZkApiCircleMark: View {
    var size: CGFloat = 18
    var body: some View {
        ZStack {
            Circle().stroke(.primary, lineWidth: max(1.25, size * 0.085)).frame(width: size * 0.94, height: size * 0.94)
            EthereumMark(size: size * 0.62)
        }
        .frame(width: size, height: size).accessibilityHidden(true)
    }
}

struct CloudProviderLogo: View {
    let provider: SettingsView.CloudProviderTab; var size: CGFloat = 18
    static func forChat(kind: Chat.Kind, providerName: String?) -> SettingsView.CloudProviderTab? {
        switch kind {
        case .llama: nil
        case .near: .near
        case .v: .zkapi
        case .token:
            switch providerName?.lowercased() {
            case "venice": .venice; case "surplus": .surplus
            case "orbio", "orbio incognito", "orbio gateway": .orbio
            case "opengradient", "opengradient private", "opengradient verified": .openGradient
            case "prime", "prime intellect": .primeInference
            case "openrouter": .openRouter; case "engy": .engy; case "deepinfra": .deepInfra
            case "akashml": .akashMl; case "malibu": .malibu; case "phala": .phala; case "chutes": .chutes
            case "pearl", "pearl inference": .pearl
            case "blackthorn", "arcium", "arcium blackthorn": .blackthorn
            case "gray", "gray.ai", "gray_ai", "megaeth gray.ai": .gray
            default: .boundless
            }
        }
    }
    private static let assetByProvider: [SettingsView.CloudProviderTab: BrandLogoAsset] = [
        .near: .near, .phala: .phala, .blackthorn: .blackthorn, .boundless: .boundless, .venice: .venice, .surplus: .surplus,
        .chutes: .chutes, .orbio: .orbio, .openGradient: .openGradient, .primeInference: .prime,
        .openRouter: .openRouter, .engy: .engy, .deepInfra: .deepInfra, .akashMl: .akashMl,
        .pearl: .pearl, .malibu: .malibu, .gray: .gray,
    ]
    var body: some View {
        Group {
            if provider == .zkapi {
                ZkApiCircleMark(size: size)
            } else if let asset = Self.assetByProvider[provider] {
                BrandLogoView(asset: asset, size: size)
            } else {
                Image(systemName: "square.grid.2x2").font(.system(size: size * 0.82, weight: .semibold))
            }
        }
        .frame(width: size + 4, height: size + 4).accessibilityHidden(true)
    }
}

struct ExternalPillLink<Leading: View>: View {
    let title: String
    let url: URL
    let tip: String
    @ViewBuilder var leading: () -> Leading
    var body: some View {
        CloakExternalLink(url: url) {
            HStack(spacing: 4) {
                leading()
                Text(title).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                Image(systemName: "arrow.up.right").font(.caption2).foregroundStyle(.tertiary).accessibilityHidden(true)
            }
            .fixedSize()
            .padding(.horizontal, 6)
            .padding(.vertical, 3)
            .contentShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
        }
        .buttonStyle(.plain)
        .hover(RoundedRectangle(cornerRadius: 6, style: .continuous))
        .tip(tip)
    }
}

struct DarkbloomBrandHeader: View {
    var body: some View {
        Section {
            VStack(alignment: .leading, spacing: 8) {
                AdaptiveSplitRow(spacing: 8, verticalSpacing: 8, minSpacer: 8) {
                    HStack(spacing: 10) {
                        BrandLogoView(asset: .darkbloom, size: 22)
                        BrandLogoView(asset: .darkbloomWordmark, size: 20, width: 136).accessibilityLabel("Darkbloom")
                    }
                } trailing: {
                    TMFlowLayout(spacing: 6) {
                        ExternalPillLink(title: "Eigen Labs", url: URL(string: "https://darkbloom.dev")!, tip: "Open darkbloom.dev") { BrandLogoView(asset: .darkbloom, size: 11) }
                        ExternalPillLink(title: "GitHub", url: URL(string: "https://github.com/Layr-Labs/d-inference")!, tip: "Open Layr-Labs/d-inference on GitHub") { EmptyView() }
                    }
                }
                Text("Serve inference from your machine and earn.").font(.headline).fixedSize(horizontal: false, vertical: true)
                Text("Choose which model to serve and set how much compute and unified RAM Darkbloom can max out at while your Mac is in use versus when it's idle.").font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }.padding(.vertical, 2)
        }
    }
}

struct IntegrationCardSpec: Identifiable {
    enum MarkKind {
        case thinkingMachinesWordmark, qwen, newmean, boundless, tempo, near, phala
        case blackthorn, gray, surplus, venice, base, ethereum, darkbloom
    }
    struct Partner: Identifiable {
        let id, name: String; let mark: MarkKind; let url: URL; var hidesTextLabel = false
        init(_ id: String, name: String, mark: MarkKind, url: String, hidesTextLabel: Bool = false) { self.id = id; self.name = name; self.mark = mark; self.url = URL(string: url)!; self.hidesTextLabel = hidesTextLabel }
    }
    struct PillLink: Identifiable {
        let title: String; let url: URL; var id: String { title + url.absoluteString }
        init(_ title: String, _ url: String) { self.title = title; self.url = URL(string: url)! }
    }
    let id, eyebrow, note, summary: String; let partners: [Partner]; let noteURL: URL?; let pills: [PillLink]

    static let thinkingMachines = IntegrationCardSpec(id: "thinking-machines", eyebrow: "LOCAL AI", note: "Inkling 2 Mini · 2 Small", summary: "Open-weight reasoning models running offline on Apple silicon via MLX and nanoattention.", partners: [.init("thinking-machines", name: "Thinking Machines", mark: .thinkingMachinesWordmark, url: "https://thinkingmachines.ai", hidesTextLabel: true)], noteURL: URL(string: "https://huggingface.co/thinkingmachines/Inkling-2-Mini"), pills: [.init("thinkingmachines.ai", "https://thinkingmachines.ai")])
    static let qwen = IntegrationCardSpec(id: "qwen", eyebrow: "LOCAL AI", note: "Qwen 3.8 Flash Next · 3.8 · 3.5", summary: "Recommended local coding, vision, and on-device prompt rewriting models from the Qwen team.", partners: [.init("qwen", name: "Qwen", mark: .qwen, url: "https://qwen.ai")], noteURL: URL(string: "https://huggingface.co/Qwen"), pills: [.init("qwen.ai", "https://qwen.ai")])
    static let newmean = IntegrationCardSpec(id: "newmean", eyebrow: "LOCAL AI", note: "Newmean PII · On-device NER", summary: "Optional 12.1 MB model that finds personal details on your Mac for Cloak’s Firewall.", partners: [.init("newmean", name: "Newmean AI", mark: .newmean, url: "https://huggingface.co/newmean-ai/pii-medium")], noteURL: URL(string: "https://huggingface.co/newmean-ai/pii-medium"), pills: [.init("Hugging Face", "https://huggingface.co/newmean-ai/pii-medium")])
    static let localCards = [thinkingMachines, qwen, newmean]
    static let boundlessGuide = "https://regents.sh/docs/cloak/cloud/boundless"
    static let boundless = IntegrationCardSpec(
        id: "boundless-tempo", eyebrow: "PRIVATE CLOUD", note: "Base or Tempo",
        summary: "Pay per request with USDC on Base or use a Tempo deposit.",
        partners: [.init("boundless", name: "Boundless", mark: .boundless, url: boundlessGuide)],
        noteURL: nil, pills: []
    )
    static let near = IntegrationCardSpec(id: "near", eyebrow: "PRIVATE CLOUD", note: "Hardware TEE", summary: "Hardware-attested Intel TDX + NVIDIA GPU enclaves with end-to-end encryption and optional Trace Commons export.", partners: [.init("near", name: "NEAR AI", mark: .near, url: "https://cloud.near.ai")], noteURL: URL(string: "https://cloud.near.ai"), pills: [.init("NEAR AI Cloud", "https://cloud.near.ai"), .init("Gateway", "https://gateway.near.ai")])
    static let phala = IntegrationCardSpec(id: "phala", eyebrow: "PRIVATE CLOUD", note: "Hardware TEE", summary: "Open models behind Phala's hardware-checked gateway. Cloak checks the gateway's public code before it sends and keeps Phala's receipt for each reply.", partners: [.init("phala", name: "Phala", mark: .phala, url: "https://phala.com")], noteURL: URL(string: "https://phala.com"), pills: [.init("Phala Cloud", "https://cloud.phala.com")])
    static let blackthorn = IntegrationCardSpec(
        id: "blackthorn",
        eyebrow: "PRIVATE CLOUD",
        note: "GPU-Only CC + 3-Party MPC · No CPU TEE",
        summary: "Prompts are AES-256-GCM sealed on this Mac to NVIDIA H100/B300 GPU memory "
            + "while 3 Arcium MPC parties hold SPDM channel key shares.",
        partners: [.init("blackthorn", name: "Arcium Blackthorn", mark: .blackthorn, url: "https://www.arcium.com/blackthorn")],
        noteURL: URL(string: "https://docs.arcium.com/blackthorn"),
        pills: [
            .init("Portal", "https://www.arcium.com/blackthorn/portal"),
            .init("Docs", "https://docs.arcium.com/blackthorn"),
        ]
    )
    static let gray = IntegrationCardSpec(
        id: "gray",
        eyebrow: "PRIVATE CLOUD",
        note: "Intel TDX Gateway · MegaETH gCREDIT",
        summary: "Zero-retention Intel TDX gateway stripping account and IP before forwarding. "
            + "Serving hosts see plaintext; verify x-receipt-id locally with gray-lane-verify.",
        partners: [.init("gray", name: "MegaETH Gray.ai", mark: .gray, url: "https://gray.ai")],
        noteURL: URL(string: "https://gray.ai/docs"),
        pills: [
            .init("Console", "https://gray.ai/app/keys"),
            .init("Docs", "https://gray.ai/docs"),
        ]
    )
    static let surplus = IntegrationCardSpec(id: "surplus-base", eyebrow: "PRIVATE CLOUD", note: "Order-book · Base USDC x402", summary: "Order-book inference across 500+ models with Surplus model-integrity checks, paid per prompt via gasless Base USDC (x402) or your own Surplus API key. Cloak strips secrets/PII locally and hides your IP over Tor.", partners: [.init("surplus", name: "Surplus", mark: .surplus, url: "https://surplusintelligence.ai"), .init("base", name: "Base", mark: .base, url: "https://base.org")], noteURL: URL(string: "https://surplusintelligence.ai/docs/marketplace/provider-verification"), pills: [.init("Surplus Intelligence", "https://surplusintelligence.ai"), .init("Verification Docs", "https://surplusintelligence.ai/docs/marketplace/provider-verification"), .init("Base", "https://base.org")])
    static let venice = IntegrationCardSpec(id: "venice-base", eyebrow: "PRIVATE CLOUD", note: "DIEM / Credits · Base USDC", summary: "Zero-data-retention cloud inference using your Venice account (daily DIEM credits / account credits) or a local Base USDC wallet (x402).", partners: [.init("venice", name: "Venice", mark: .venice, url: "https://venice.ai"), .init("base", name: "Base", mark: .base, url: "https://base.org")], noteURL: URL(string: "https://venice.ai"), pills: [.init("Venice", "https://venice.ai"), .init("Base", "https://base.org")])
    static let zkapi = IntegrationCardSpec(id: "ethereum-zkapi", eyebrow: "PRIVATE CLOUD", note: "zkAPI · ETH", summary: "Unlinkable zero-knowledge ETH credentials minted freshly per prompt over Tor with Cover Traffic and local prompt rewriting.", partners: [.init("ethereum", name: "Ethereum", mark: .ethereum, url: "https://ethereum.org")], noteURL: URL(string: "https://zkapi.openanonymity.ai"), pills: [.init("zkAPI", "https://zkapi.openanonymity.ai"), .init("Ethereum", "https://ethereum.org")])
    static let privateCloudCards = [boundless, near, surplus, venice, zkapi]
    static let darkbloom = IntegrationCardSpec(id: "darkbloom", eyebrow: "DARKBLOOM EARN", note: "EigenLayer · Apple Silicon", summary: "Decentralized Apple silicon inference serving runtime and network by Eigen Labs.", partners: [.init("darkbloom", name: "Darkbloom", mark: .darkbloom, url: "https://darkbloom.dev")], noteURL: URL(string: "https://eigenlayer.xyz"), pills: [.init("darkbloom.dev", "https://darkbloom.dev"), .init("eigenlayer.xyz", "https://eigenlayer.xyz")])
    static let inferenceServingCards = [darkbloom]
}

struct PartnerMarkGlyph: View {
    let kind: IntegrationCardSpec.MarkKind; var scale: CGFloat = 1.0
    private static let spec: [IntegrationCardSpec.MarkKind: (BrandLogoAsset, CGFloat)] = [
        .qwen: (.qwen, 17), .boundless: (.boundless, 18), .tempo: (.tempo, 14),
        .near: (.near, 17), .phala: (.phala, 17), .blackthorn: (.blackthorn, 17), .gray: (.gray, 17), .surplus: (.surplus, 17),
        .venice: (.venice, 18), .base: (.base, 16), .darkbloom: (.darkbloom, 17),
    ]
    var body: some View {
        Group {
            if kind == .thinkingMachinesWordmark {
                BrandLogoView(asset: .thinkingMachines, size: 28 * scale, width: 72 * scale)
            } else if kind == .ethereum {
                EthereumMark(size: 18 * scale)
            } else if let (asset, base) = Self.spec[kind] {
                BrandLogoView(asset: asset, size: base * scale)
            } else {
                Image(systemName: "shield.lefthalf.filled").font(.system(size: 15 * scale, weight: .semibold))
            }
        }.foregroundStyle(.primary).accessibilityHidden(true)
    }
}

private struct PartnerLockupLink: View {
    let partner: IntegrationCardSpec.Partner
    var markScale: CGFloat = 1.0
    var font: Font = .title3.weight(.semibold)
    var allowShrink = false
    var body: some View {
        CloakExternalLink(url: partner.url) {
            HStack(spacing: 6) {
                PartnerMarkGlyph(kind: partner.mark, scale: markScale)
                if !partner.hidesTextLabel {
                    if allowShrink {
                        Text(partner.name).font(font).foregroundStyle(.primary).lineLimit(1).minimumScaleFactor(0.75)
                    } else {
                        Text(partner.name).font(font).foregroundStyle(.primary).lineLimit(1).fixedSize()
                    }
                }
            }
            .padding(.horizontal, 6)
            .padding(.vertical, 3)
            .contentShape(RoundedRectangle(cornerRadius: 7, style: .continuous))
        }
        .buttonStyle(.plain)
        .hover(RoundedRectangle(cornerRadius: 7, style: .continuous))
        .accessibilityLabel(partner.name)
        .tip("Open \(partner.url.host() ?? partner.name)")
    }
}

struct PrivateCloudBrandHeader: View {
    let spec: IntegrationCardSpec
    let showFunds: () -> Void
    @State private var pendingExternalURL: URL?
    private var eyebrow: String { "\(spec.eyebrow) · \(spec.note)" }
    private var pillBar: some View {
        HStack(spacing: 6) {
            ForEach(spec.pills) { pill in ExternalPillLink(title: pill.title, url: pill.url, tip: "Open \(pill.url.host() ?? pill.title)") { EmptyView() } }
            Button("Overview…", action: showFunds).controlSize(.small).fixedSize()
                .tip("Open Cloud AI Overview to inspect balances and providers.")
        }
    }
    var body: some View {
        Section {
            if spec.id == IntegrationCardSpec.boundless.id, let provider = spec.partners.first {
                HStack(spacing: 8) {
                    PartnerLockupLink(partner: provider, markScale: 1.6, font: .title.weight(.semibold), allowShrink: true)
                        .accessibilityAddTraits(.isHeader).padding(.leading, -6)
                    Spacer(minLength: 4)
                    BoundlessTourButton()
                    Menu("More", systemImage: "ellipsis.circle") {
                        Button("Cloud Overview", action: showFunds)
                        Divider()
                        Button("Boundless Guide") { pendingExternalURL = provider.url }
                    }
                    .labelStyle(.iconOnly)
                    .menuStyle(.borderlessButton)
                    .menuIndicator(.hidden)
                    .fixedSize()
                    .help("Cloud overview and Boundless guide")
                }
                .cloakExternalBrowserSheet($pendingExternalURL)
                if let payments = AppDelegate.current?.boundless {
                    BoundlessNetworks(payments: payments)
                        .boundlessTourAnchor(.boundlessRailPicker)
                }
            } else {
                VStack(alignment: .leading, spacing: 8) {
                    ViewThatFits(in: .horizontal) {
                        HStack(spacing: 8) {
                            Text(eyebrow).font(.caption2.weight(.semibold)).foregroundStyle(.secondary).lineLimit(1).truncationMode(.tail)
                            Spacer(minLength: 8)
                            pillBar.fixedSize(horizontal: true, vertical: false)
                        }
                        VStack(alignment: .leading, spacing: 6) {
                            Text(eyebrow).font(.caption2.weight(.semibold)).foregroundStyle(.secondary).lineLimit(2)
                            pillBar
                        }
                    }
                    HStack(spacing: 6) {
                        ForEach(Array(spec.partners.enumerated()), id: \.element.id) { idx, p in
                            if idx > 0 { Text("+").font(.callout.weight(.medium)).foregroundStyle(.tertiary).accessibilityHidden(true) }
                            PartnerLockupLink(partner: p, markScale: 1.15)
                        }
                    }.padding(.leading, -6)
                    Text(spec.summary).font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }.padding(.vertical, 2)
            }
        }
    }
}

struct IntegrationCardView: View {
    let spec: IntegrationCardSpec; @State private var hovering = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    private let shape = RoundedRectangle(cornerRadius: 12, style: .continuous)
    var body: some View {
        VStack(spacing: 8) {
            Text(spec.eyebrow).font(.caption2.weight(.semibold)).tracking(1.1).foregroundStyle(.secondary).lineLimit(1)
            Spacer(minLength: 2)
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 4) { ForEach(Array(spec.partners.enumerated()), id: \.element.id) { i, p in if i > 0 { Text("+").font(.caption.weight(.medium)).foregroundStyle(.tertiary).accessibilityHidden(true) }; PartnerLockupLink(partner: p) } }
                VStack(spacing: 2) { ForEach(Array(spec.partners.enumerated()), id: \.element.id) { i, p in HStack(spacing: 4) { PartnerLockupLink(partner: p, markScale: 0.95, font: .body.weight(.semibold), allowShrink: true); if i == 0 && spec.partners.count > 1 { Text("+").font(.caption2.weight(.medium)).foregroundStyle(.tertiary).accessibilityHidden(true) } } } }
            }
            Spacer(minLength: 2)
            if let url = spec.noteURL {
                CloakExternalLink(url: url) {
                    Text(spec.note)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .lineLimit(2)
                        .multilineTextAlignment(.center)
                        .truncationMode(.tail)
                }
                .buttonStyle(.plain)
                .tip("\(spec.note) — Open \(url.host() ?? spec.note)")
            } else {
                Text(spec.note)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(2)
                    .multilineTextAlignment(.center)
                    .truncationMode(.tail)
                    .help(spec.note)
            }
        }
        .frame(maxWidth: .infinity, minHeight: 96).padding(12)
        .background(Color.primary.opacity(hovering ? 0.055 : 0.03), in: shape).overlay(shape.stroke(Color.primary.opacity(hovering ? 0.22 : 0.11), lineWidth: 1))
        .onHover { hovering = $0 }.animation(reduceMotion ? nil : Motion.quick, value: hovering)
    }
}
