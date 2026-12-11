import AppKit
import CloakChat
import CloakControl
import SwiftUI

struct CreditsView: View {
    var onClose: (() -> Void)? = nil
    @Environment(\.dismiss) private var dismiss
    @State private var showingNotices = false

    static func window() -> NSWindow {
        let w = ClosingWindow(contentRect: .zero, styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView], backing: .buffered, defer: false)
        w.title = "Credits & Open Source"
        let content = NSHostingController(rootView: CreditsView(onClose: { [weak w] in w?.close() }))
        content.sizingOptions = []
        w.contentViewController = content
        w.enforceMinimumContentSize(NSSize(width: CloakWindowMinSize.creditsWidth, height: CloakWindowMinSize.creditsHeight))
        w.setContentSize(NSSize(width: CloakWindowMinSize.creditsDefaultWidth, height: CloakWindowMinSize.creditsDefaultHeight))
        w.setFrameAutosaveName("sh.regents.cloak.window.credits"); return w
    }

    private struct Entry: Identifiable {
        struct LinkItem: Identifiable { let title: String; let url: URL; var id: String { title + url.absoluteString }; init(_ t: String, _ raw: String) { title = t; url = URL(string: raw)! } }
        let name, summary: String; let license: String?; let links: [LinkItem]; var id: String { name }
    }

    private static let integrations: [Entry] = [
        .init(name: "Venice AI", summary: "Zero-data-retention inference and x402 Base USDC payments for Private Cloud.", license: nil, links: [.init("Website", "https://venice.ai"), .init("Docs", "https://docs.venice.ai"), .init("GitHub", "https://github.com/veniceai")]),
        .init(name: "Boundless & Tempo (MPP)", summary: "Pay-per-request open-weight inference via HTTP 402 and Tempo USDC.e channels (mpp-rs).", license: "MIT / Apache-2.0", links: [.init("Boundless", "https://boundless.network"), .init("Tempo", "https://tempo.xyz"), .init("MPP", "https://mpp.dev"), .init("GitHub", "https://github.com/tempoxyz/mpp-rs")]),
        .init(name: "NEAR AI & Dstack", summary: "Intel TDX and NVIDIA GPU hardware-attested enclaves and Trace Commons integration for NEAR AI.", license: nil, links: [.init("NEAR AI Cloud", "https://cloud.near.ai"), .init("NEAR AI Gateway", "https://gateway.near.ai"), .init("Trace Commons", "https://github.com/TraceCommons/trace-commons"), .init("Dstack", "https://github.com/Dstack-TEE/dstack")]),
        .init(name: "Open Anonymity (zkAPI)", summary: "Zero-knowledge unlinkable ETH payments powering Anon Inference, inspired by Vitalik Buterin.", license: "MIT", links: [.init("Docs", "https://zkapi.openanonymity.ai"), .init("GitHub", "https://github.com/ethereum/zkapi"), .init("Reference Fork", "https://github.com/vbuterin/zkapi")]),
        .init(name: "Darkbloom (Eigen Labs)", summary: "Decentralized Apple Silicon inference serving runtime and network.", license: nil, links: [.init("Website", "https://darkbloom.dev"), .init("GitHub", "https://github.com/Layr-Labs/d-inference")]),
    ]
    private static let engines: [Entry] = [
        .init(name: "vmlx-swift & Apple MLX", summary: "Pure-Swift MLX, JANGH2, and DSpark speculative decoding runtime for Local (Fast).", license: "MIT", links: [.init("Osaurus", "https://osaurus.ai"), .init("vmlx-swift", "https://github.com/osaurus-ai/vmlx-swift"), .init("mlx-swift", "https://github.com/ml-explore/mlx-swift")]),
        .init(name: "nanoattention (v0.3.4)", summary: "Zero-dependency Zig + Metal inference engine with Single-Sync DFlash 2, persistent KV prefix caching, and native Metal vision for Inkling 2 Mini.", license: "MIT", links: [.init("GitHub", "https://github.com/justrach/nanoattention")]),
        .init(name: "llama.cpp (ggml-org)", summary: "Local GGUF inference engine with Metal acceleration and GBNF grammar prompt rewriting.", license: "MIT", links: [.init("GitHub", "https://github.com/ggml-org/llama.cpp")]),
    ]
    private static let models: [Entry] = [
        .init(name: "Inkling 2 Mini", summary: "Local chat weights (native NVFP4 + incoai DFlash 2, OsaurusAI JANGH2, Ora Computing 2.6/2.4bpw, Unsloth & Xylolabs GGUFs, optional AtomicChat LoRA).", license: "Apache-2.0", links: [.init("Base", "https://huggingface.co/thinkingmachines/Inkling-2-Mini"), .init("Ora GGUF", "https://huggingface.co/oracomputing/Inkling-2-Mini-Ora-GGUF"), .init("JANGH2", "https://huggingface.co/OsaurusAI/Inkling-2-Mini-JANGH2"), .init("DFlash 2", "https://huggingface.co/incoai/Inkling-2-Mini-DFlash2"), .init("LoRA", "https://huggingface.co/AtomicChat/Inkling-2-Mini-Uncensored-GGUF")]),
        .init(name: "Qwen 3.8 Flash Next", summary: "Best local coding model (181B MoE / 6B active, vision + tools + native MTP) for 64 GB+ (OsaurusAI JANG_2L) and 128 GB+ (JANGQ-AI JANG_4M) Macs.", license: "qwen-community-1.0", links: [.init("Base", "https://huggingface.co/Qwen/Qwen3.8-Flash-Next"), .init("JANG_2L", "https://huggingface.co/OsaurusAI/Qwen3.8-Flash-Next-JANG_2L"), .init("JANG_4M", "https://huggingface.co/JANGQ-AI/Qwen3.8-Flash-Next-JANG_4M")]),
        .init(name: "Qwen 3.5 & 3.8 (4B / 9B / 27B)", summary: "On-device prompt rewriter (Qwen 3.5 9B) plus built-in Qwen 3.5 4B (Fast + Vision) and Qwen 3.8 27B (Coding + Vision) MLX weights.", license: "Apache-2.0", links: [.init("Qwen 3.5 9B", "https://huggingface.co/Qwen/Qwen3.5-9B"), .init("Qwen 3.5 4B", "https://huggingface.co/mlx-community/Qwen3.5-4B-MLX-4bit"), .init("Qwen 3.8 27B", "https://huggingface.co/lmstudio-community/Qwen3.8-27B-MLX-4bit")]),
        .init(name: "Newmean PII Medium", summary: "Optional 12.1 MB model that finds personal details on your Mac for Cloak’s Firewall.", license: "Apache-2.0", links: [.init("Hugging Face", "https://huggingface.co/newmean-ai/pii-medium")]),
    ]
    private static let infrastructure: [Entry] = [
        .init(name: "The Tor Project", summary: "Bundled tor daemon providing isolated per-conversation circuits and cover traffic.", license: "BSD-3-Clause", links: [.init("Website", "https://www.torproject.org"), .init("Source", "https://gitlab.torproject.org/tpo/core/tor")]),
        .init(name: "Pi Coding Agent", summary: "Autonomous coding agent harness running inside Cloak's sealed Linux system.", license: "MIT", links: [.init("GitHub", "https://github.com/earendil-works/pi")]),
        .init(name: "Node.js", summary: "Linux arm64 runtime executing Pi inside the short-lived Linux system.", license: "MIT", links: [.init("Website", "https://nodejs.org")]),
        .init(name: "Sparkle", summary: "EdDSA-verified automatic software updates for macOS.", license: "MIT", links: [.init("Website", "https://sparkle-project.org"), .init("GitHub", "https://github.com/sparkle-project/Sparkle")]),
        .init(name: "Swift Argument Parser", summary: "Command-line interface parsing for the bundled cloak CLI.", license: "Apache-2.0", links: [.init("GitHub", "https://github.com/apple/swift-argument-parser")]),
    ]

    private func cardColumns(for count: Int) -> [GridItem] {
        count <= 1 ? [GridItem(.flexible())] : [GridItem(.adaptive(minimum: 190), spacing: 10)]
    }

    private func closeSheet() { if let onClose { onClose() } else { dismiss() } }

    var body: some View {
        let hasNotices = Bundle.main.url(forResource: "THIRD_PARTY_NOTICES", withExtension: "md") != nil
        VStack(spacing: 0) {
            Form {
                cardSection("Local", cards: IntegrationCardSpec.localCards, footer: "Companies behind the open-weight local models and on-device privacy detector recommended in Cloak.")
                cardSection("Private Cloud", cards: IntegrationCardSpec.privateCloudCards, footer: "Four independent private cloud providers and settlement rails.")
                cardSection("Darkbloom Earn", cards: IntegrationCardSpec.inferenceServingCards, footer: "Serve local Apple silicon inference for your Mac apps or earn payouts on Darkbloom.")
                section("Cloud & Payment Links", entries: Self.integrations)
                section("Local Inference Engines", entries: Self.engines)
                section("Local Models", entries: Self.models)
                section("Privacy, Sandbox & Infrastructure", entries: Self.infrastructure)
            }.formStyle(.grouped).scrollContentBackground(.hidden).contentMargins(.top, 8, for: .scrollContent)
            Divider()
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 12) {
                    if hasNotices { Button("Full License Notices…") { showingNotices = true }.fixedSize() }
                    Link("regents.sh/cloak", destination: URL(string: "https://regents.sh/cloak")!).font(.callout).fixedSize()
                    Link("@regents_sh", destination: URL(string: "https://x.com/regents_sh")!).font(.callout).fixedSize()
                    Link("Feedback", destination: URL(string: "https://regents.sh/patchbay/cloak")!).font(.callout).fixedSize()
                    Spacer(minLength: 4)
                    Button("Done", action: closeSheet).keyboardShortcut(.cancelAction).buttonStyle(.cloakProminent).fixedSize()
                }
                VStack(alignment: .leading, spacing: 8) {
                    TMFlowLayout(spacing: 12, lineSpacing: 6) {
                        Link("regents.sh/cloak", destination: URL(string: "https://regents.sh/cloak")!).font(.callout)
                        Link("@regents_sh", destination: URL(string: "https://x.com/regents_sh")!).font(.callout)
                        Link("Feedback", destination: URL(string: "https://regents.sh/patchbay/cloak")!).font(.callout)
                    }
                    HStack(spacing: 10) {
                        if hasNotices { Button("Full License Notices…") { showingNotices = true }.fixedSize() }
                        Spacer(minLength: 4)
                        Button("Done", action: closeSheet).keyboardShortcut(.cancelAction).buttonStyle(.cloakProminent).fixedSize()
                    }
                }
            }.padding(.horizontal, 20).padding(.vertical, 12)
        }
        .frame(minWidth: 520, idealWidth: 640, minHeight: 460, idealHeight: 560)
        .textSelection(.enabled)
        .dismissOnSheetRequest(closeSheet)
        .sheet(isPresented: $showingNotices) { LicenseNoticesSheet() }
    }

    private func cardSection(_ title: String, cards: [IntegrationCardSpec], footer: String) -> some View {
        Section { LazyVGrid(columns: cardColumns(for: cards.count), spacing: 10) { ForEach(cards) { IntegrationCardView(spec: $0) } }.padding(.vertical, 4) } header: { Text(title) } footer: { Text(footer) }
    }

    private func licenseBadge(_ license: String) -> some View {
        Text(license).font(.caption2.weight(.medium)).foregroundStyle(.secondary).lineLimit(1).fixedSize()
            .padding(.horizontal, 6).padding(.vertical, 1).background(.quaternary.opacity(0.7), in: Capsule())
    }

    private func section(_ title: String, entries: [Entry]) -> some View {
        Section(title) {
            ForEach(entries) { e in
                VStack(alignment: .leading, spacing: 5) {
                    ViewThatFits(in: .horizontal) {
                        HStack(alignment: .firstTextBaseline, spacing: 6) {
                            Text(e.name).fontWeight(.medium).lineLimit(1).fixedSize(horizontal: true, vertical: false).help(e.name)
                            if let lic = e.license { licenseBadge(lic) }
                            Spacer(minLength: 10)
                            HStack(spacing: 10) { ForEach(e.links) { Link($0.title, destination: $0.url).font(.callout).lineLimit(1) } }.fixedSize()
                        }
                        VStack(alignment: .leading, spacing: 4) {
                            HStack(alignment: .firstTextBaseline, spacing: 6) {
                                Text(e.name).fontWeight(.medium).fixedSize(horizontal: false, vertical: true).help(e.name)
                                if let lic = e.license { licenseBadge(lic) }
                            }
                            TMFlowLayout(spacing: 10, lineSpacing: 4) {
                                ForEach(e.links) { Link($0.title, destination: $0.url).font(.callout).lineLimit(1) }
                            }
                        }
                    }
                    Text(e.summary).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }.padding(.vertical, 2)
            }
        }
    }
}

private struct LicenseNoticesSheet: View {
    @Environment(\.dismiss) private var dismiss
    @State private var blocks: [Markdown.Block<AttributedString>]?

    var body: some View {
        ActionSheetChrome(title: "Third-Party License Notices", width: 620, height: 540, onDismissRequest: { dismiss() }) {
            if let blocks {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 10) {
                        ForEach(Array(blocks.enumerated()), id: \.offset) { _, block in noticeBlock(block) }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(18)
                }
                .textSelection(.enabled)
            } else {
                VStack {
                    Spacer()
                    ProgressView("Loading license notices…").controlSize(.small)
                    Spacer()
                }.frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        } footer: {
            Spacer()
            Button("Done") { dismiss() }.keyboardShortcut(.cancelAction).fixedSize()
        }
        .task {
            guard blocks == nil else { return }
            let url = Bundle.main.url(forResource: "THIRD_PARTY_NOTICES", withExtension: "md")
            blocks = await Task.detached(priority: .userInitiated) {
                let raw = url.flatMap { try? String(contentsOf: $0, encoding: .utf8) }
                    ?? "License notices file not found in this app bundle."
                let options = AttributedString.MarkdownParsingOptions(
                    interpretedSyntax: .inlineOnlyPreservingWhitespace,
                    failurePolicy: .returnPartiallyParsedIfPossible
                )
                return Markdown.blocks(raw).map { block in
                    block.map { inline in
                        (try? AttributedString(markdown: inline, options: options)) ?? AttributedString(inline)
                    }
                }
            }.value
        }
    }

    @ViewBuilder
    private func noticeBlock(_ block: Markdown.Block<AttributedString>) -> some View {
        switch block {
        case .heading(let level, let text):
            Text(text)
                .font(level == 1 ? .title3.weight(.semibold) : (level == 2 ? .headline : .subheadline.weight(.semibold)))
                .fixedSize(horizontal: false, vertical: true)
                .padding(.top, level == 1 ? 0 : 6)
        case .paragraph(let text):
            Text(text).font(.callout).fixedSize(horizontal: false, vertical: true)
        case .list(let items):
            VStack(alignment: .leading, spacing: 4) {
                ForEach(Array(items.enumerated()), id: \.offset) { _, item in
                    HStack(alignment: .firstTextBaseline, spacing: 6) {
                        Text(item.number.map { "\($0)." } ?? (item.depth == 0 ? "•" : "◦"))
                            .font(.callout).foregroundStyle(.secondary).fixedSize()
                        Text(item.text).font(.callout).fixedSize(horizontal: false, vertical: true)
                    }.padding(.leading, CGFloat(max(0, item.depth)) * 14)
                }
            }
        case .code(let code):
            Text(verbatim: code)
                .font(.system(.caption, design: .monospaced))
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(10)
                .background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Color.primary.opacity(0.08)))
        case .math(let latex):
            Text(verbatim: latex).font(.system(.caption, design: .monospaced)).fixedSize(horizontal: false, vertical: true)
        case .quote(let inner):
            VStack(alignment: .leading, spacing: 6) {
                ForEach(Array(inner.enumerated()), id: \.offset) { _, child in AnyView(noticeBlock(child)) }
            }.padding(.leading, 10).overlay(alignment: .leading) { RoundedRectangle(cornerRadius: 1.5).fill(.separator).frame(width: 2) }
        case .rule:
            Divider().padding(.vertical, 4)
        case .table(let header, let rows):
            VStack(alignment: .leading, spacing: 8) {
                ForEach(Array(rows.enumerated()), id: \.offset) { _, row in
                    VStack(alignment: .leading, spacing: 3) {
                        if let first = row.first {
                            Text(first).font(.callout).fixedSize(horizontal: false, vertical: true)
                        }
                        ForEach(Array(row.dropFirst().enumerated()), id: \.offset) { offset, cell in
                            let colIdx = offset + 1
                            if !cell.characters.isEmpty {
                                let label = colIdx < header.count ? String(header[colIdx].characters) : ""
                                HStack(alignment: .firstTextBaseline, spacing: 6) {
                                    if !label.isEmpty {
                                        Text("\(label):").font(.caption.weight(.medium)).foregroundStyle(.secondary).fixedSize()
                                    }
                                    Text(cell).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                                }
                            }
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(10)
                    .background(Color.primary.opacity(0.035), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Color.primary.opacity(0.08)))
                }
            }
        }
    }
}
