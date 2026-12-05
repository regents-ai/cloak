import AppKit
import SwiftUI

/// Native Credits & Open Source sheet listing every upstream integration,
/// local inference engine, model, and infrastructure component Cloak uses,
/// with clickable Website and GitHub/HuggingFace links plus offline access to
/// the bundled `THIRD_PARTY_NOTICES.md`.
struct CreditsView: View {
    var onClose: (() -> Void)? = nil
    @Environment(\.dismiss) private var dismiss
    @State private var showingNotices = false

    static func window() -> NSWindow {
        let window = ClosingWindow(
            contentRect: .zero, styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
            backing: .buffered, defer: false)
        window.title = "Credits & Open Source"
        let content = NSHostingController(
            rootView: CreditsView(onClose: { [weak window] in window?.close() }))
        window.contentViewController = content
        window.contentMinSize = NSSize(width: 600, height: 520)
        window.setContentSize(NSSize(width: 680, height: 640))
        window.setFrameAutosaveName("sh.regents.cloak.window.credits")
        return window
    }

    private struct Entry: Identifiable {
        struct LinkItem: Identifiable {
            let title: String
            let url: URL
            var id: String { title + url.absoluteString }

            init(_ title: String, _ raw: String) {
                self.title = title
                // Every address passed here is a literal in this file, so it always parses.
                self.url = URL(string: raw)!
            }
        }

        let name: String
        let summary: String
        let license: String?
        let links: [LinkItem]
        var id: String { name }
    }

    private static let integrations: [Entry] = [
        Entry(
            name: "Venice AI",
            summary: "Zero-data-retention inference and x402 Base USDC payments for Private Cloud.",
            license: nil,
            links: [
                .init("Website", "https://venice.ai"),
                .init("Docs", "https://docs.venice.ai"),
                .init("GitHub", "https://github.com/veniceai"),
            ]
        ),
        Entry(
            name: "Boundless & Tempo (MPP)",
            summary: "Pay-per-request open-weight inference via HTTP 402 and Tempo USDC.e channels (mpp-rs).",
            license: "MIT / Apache-2.0",
            links: [
                .init("Boundless", "https://boundless.network"),
                .init("Tempo", "https://tempo.xyz"),
                .init("MPP", "https://mpp.dev"),
                .init("GitHub", "https://github.com/tempoxyz/mpp-rs"),
            ]
        ),
        Entry(
            name: "NEAR AI & Dstack",
            summary: "Intel TDX and NVIDIA GPU hardware-attested enclaves and Trace Commons integration for NEAR AI.",
            license: nil,
            links: [
                .init("NEAR AI Cloud", "https://cloud.near.ai"),
                .init("NEAR AI Gateway", "https://gateway.near.ai"),
                .init("Trace Commons", "https://github.com/TraceCommons/trace-commons"),
                .init("Dstack", "https://github.com/Dstack-TEE/dstack"),
            ]
        ),
        Entry(
            name: "Open Anonymity (zkAPI)",
            summary: "Zero-knowledge unlinkable ETH payments powering Anon Inference, inspired by Vitalik Buterin.",
            license: "MIT",
            links: [
                .init("Docs", "https://zkapi.openanonymity.ai"),
                .init("GitHub", "https://github.com/ethereum/zkapi"),
                .init("Reference Fork", "https://github.com/vbuterin/zkapi"),
            ]
        ),
        Entry(
            name: "Darkbloom (Eigen Labs)",
            summary: "Decentralized Apple Silicon inference serving runtime and network.",
            license: nil,
            links: [
                .init("Website", "https://darkbloom.dev"),
                .init("GitHub", "https://github.com/Layr-Labs/d-inference"),
            ]
        ),
    ]

    private static let engines: [Entry] = [
        Entry(
            name: "vmlx-swift & Apple MLX",
            summary: "Pure-Swift MLX, JANGH2, and DSpark speculative decoding runtime for Local (Fast).",
            license: "MIT",
            links: [
                .init("Osaurus", "https://osaurus.ai"),
                .init("vmlx-swift", "https://github.com/osaurus-ai/vmlx-swift"),
                .init("mlx-swift", "https://github.com/ml-explore/mlx-swift"),
            ]
        ),
        Entry(
            name: "nanoattention (v0.3.4)",
            summary: "Zero-dependency Zig + Metal inference engine with Single-Sync DFlash 2, persistent KV prefix caching, and native Metal vision for Inkling 2 Mini.",
            license: "MIT",
            links: [
                .init("GitHub", "https://github.com/justrach/nanoattention"),
            ]
        ),
        Entry(
            name: "llama.cpp (ggml-org)",
            summary: "Local GGUF inference engine with Metal acceleration and GBNF grammar prompt rewriting.",
            license: "MIT",
            links: [
                .init("GitHub", "https://github.com/ggml-org/llama.cpp"),
            ]
        ),
    ]

    private static let models: [Entry] = [
        Entry(
            name: "Inkling 2 Mini",
            summary: "Local chat weights (native NVFP4 + incoai DFlash 2, OsaurusAI JANGH2, Ora Computing 2.6/2.4bpw, Unsloth & Xylolabs GGUFs, optional AtomicChat LoRA).",
            license: "Apache-2.0",
            links: [
                .init("Base", "https://huggingface.co/thinkingmachines/Inkling-2-Mini"),
                .init("Ora GGUF", "https://huggingface.co/oracomputing/Inkling-2-Mini-Ora-GGUF"),
                .init("JANGH2", "https://huggingface.co/OsaurusAI/Inkling-2-Mini-JANGH2"),
                .init("DFlash 2", "https://huggingface.co/incoai/Inkling-2-Mini-DFlash2"),
                .init("LoRA", "https://huggingface.co/AtomicChat/Inkling-2-Mini-Uncensored-GGUF"),
            ]
        ),
        Entry(
            name: "Qwen 3.8 Flash Next",
            summary: "Best local coding model (181B MoE / 6B active, vision + tools + native MTP) for 64 GB+ (OsaurusAI JANG_2L) and 128 GB+ (JANGQ-AI JANG_4M) Macs.",
            license: "qwen-community-1.0",
            links: [
                .init("Base", "https://huggingface.co/Qwen/Qwen3.8-Flash-Next"),
                .init("JANG_2L", "https://huggingface.co/OsaurusAI/Qwen3.8-Flash-Next-JANG_2L"),
                .init("JANG_4M", "https://huggingface.co/JANGQ-AI/Qwen3.8-Flash-Next-JANG_4M"),
            ]
        ),
        Entry(
            name: "Qwen 3.5 & 3.8 (4B / 9B / 27B)",
            summary: "On-device prompt rewriter (Qwen 3.5 9B) plus built-in Qwen 3.5 4B (Fast + Vision) and Qwen 3.8 27B (Coding + Vision) MLX weights.",
            license: "Apache-2.0",
            links: [
                .init("Qwen 3.5 9B", "https://huggingface.co/Qwen/Qwen3.5-9B"),
                .init("Qwen 3.5 4B", "https://huggingface.co/mlx-community/Qwen3.5-4B-MLX-4bit"),
                .init("Qwen 3.8 27B", "https://huggingface.co/lmstudio-community/Qwen3.8-27B-MLX-4bit"),
            ]
        ),
        Entry(
            name: "Newmean PII Medium",
            summary: "Optional 12.1 MB model that finds personal details on your Mac for Cloak’s Firewall.",
            license: "Apache-2.0",
            links: [
                .init("Hugging Face", "https://huggingface.co/newmean-ai/pii-medium"),
            ]
        ),
    ]

    private static let infrastructure: [Entry] = [
        Entry(
            name: "The Tor Project",
            summary: "Bundled tor daemon providing isolated per-conversation circuits and cover traffic.",
            license: "BSD-3-Clause",
            links: [
                .init("Website", "https://www.torproject.org"),
                .init("Source", "https://gitlab.torproject.org/tpo/core/tor"),
            ]
        ),
        Entry(
            name: "Pi Coding Agent",
            summary: "Autonomous coding agent harness running inside Cloak's sealed Linux system.",
            license: "MIT",
            links: [
                .init("GitHub", "https://github.com/earendil-works/pi"),
            ]
        ),
        Entry(
            name: "Node.js",
            summary: "Linux arm64 runtime executing Pi inside the short-lived Linux system.",
            license: "MIT",
            links: [
                .init("Website", "https://nodejs.org"),
            ]
        ),
        Entry(
            name: "Sparkle",
            summary: "EdDSA-verified automatic software updates for macOS.",
            license: "MIT",
            links: [
                .init("Website", "https://sparkle-project.org"),
                .init("GitHub", "https://github.com/sparkle-project/Sparkle"),
            ]
        ),
        Entry(
            name: "Swift Argument Parser",
            summary: "Command-line interface parsing for the bundled cloak CLI.",
            license: "Apache-2.0",
            links: [
                .init("GitHub", "https://github.com/apple/swift-argument-parser"),
            ]
        ),
    ]

    private static let localColumns = Array(repeating: GridItem(.flexible(), spacing: 10), count: 3)
    private static let cloudColumns = Array(repeating: GridItem(.flexible(), spacing: 10), count: 2)
    // Literal addresses, so each one always parses.
    private static let siteURL = URL(string: "https://regents.sh/cloak")!
    private static let xURL = URL(string: "https://x.com/regents_sh")!
    private static let feedbackURL = URL(string: "https://regents.sh/patchbay/cloak")!

    var body: some View {
        VStack(spacing: 0) {
            Form {
                Section {
                    LazyVGrid(columns: Self.localColumns, spacing: 10) {
                        ForEach(IntegrationCardSpec.localCards) { spec in
                            IntegrationCardView(spec: spec)
                        }
                    }
                    .padding(.vertical, 4)
                } header: {
                    Text("Local")
                } footer: {
                    Text("Companies behind the open-weight local models and on-device privacy detector recommended in Cloak.")
                }

                Section {
                    LazyVGrid(columns: Self.cloudColumns, spacing: 10) {
                        ForEach(IntegrationCardSpec.privateCloudCards) { spec in
                            IntegrationCardView(spec: spec)
                        }
                    }
                    .padding(.vertical, 4)
                } header: {
                    Text("Private Cloud")
                } footer: {
                    Text("Four independent private cloud providers and settlement rails.")
                }

                Section {
                    LazyVGrid(columns: Self.cloudColumns, spacing: 10) {
                        ForEach(IntegrationCardSpec.inferenceServingCards) { spec in
                            IntegrationCardView(spec: spec)
                        }
                    }
                    .padding(.vertical, 4)
                } header: {
                    Text("Darkbloom Earn")
                } footer: {
                    Text("Serve local Apple silicon inference for your Mac apps or earn payouts on Darkbloom.")
                }

                section("Cloud & Payment Links", entries: Self.integrations)
                section("Local Inference Engines", entries: Self.engines)
                section("Local Models", entries: Self.models)
                section("Privacy, Sandbox & Infrastructure", entries: Self.infrastructure)
            }
            .formStyle(.grouped)
            .scrollContentBackground(.hidden)
            .contentMargins(.top, 8, for: .scrollContent)

            Divider()

            HStack(spacing: 12) {
                if Bundle.main.url(forResource: "THIRD_PARTY_NOTICES", withExtension: "md") != nil {
                    Button("Full License Notices…") { showingNotices = true }
                }
                Link("regents.sh/cloak", destination: Self.siteURL)
                    .font(.callout)
                Link("@regents_sh", destination: Self.xURL)
                    .font(.callout)
                Link("Feedback", destination: Self.feedbackURL)
                    .font(.callout)
                Spacer()
                Button("Done") {
                    if let onClose { onClose() } else { dismiss() }
                }
                    .keyboardShortcut(.cancelAction)
                    .buttonStyle(.borderedProminent)
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 12)
        }
        .frame(minWidth: 600, minHeight: 520)
        .textSelection(.enabled)
        .sheet(isPresented: $showingNotices) {
            LicenseNoticesSheet()
        }
    }

    private func section(_ title: String, entries: [Entry]) -> some View {
        Section(title) {
            ForEach(entries) { entry in
                VStack(alignment: .leading, spacing: 5) {
                    HStack(alignment: .firstTextBaseline, spacing: 6) {
                        Text(entry.name)
                            .fontWeight(.medium)
                            .lineLimit(1)
                        if let license = entry.license {
                            Text(license)
                                .font(.caption2.weight(.medium))
                                .foregroundStyle(.secondary)
                                .lineLimit(1)
                                .fixedSize()
                                .padding(.horizontal, 6)
                                .padding(.vertical, 1)
                                .background(.quaternary.opacity(0.7), in: Capsule())
                        }
                        Spacer(minLength: 10)
                        HStack(spacing: 10) {
                            ForEach(entry.links) { item in
                                Link(item.title, destination: item.url)
                                    .font(.callout)
                                    .lineLimit(1)
                            }
                        }
                        .fixedSize(horizontal: true, vertical: false)
                    }
                    Text(entry.summary)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                .padding(.vertical, 2)
            }
        }
    }
}

/// Offline viewer for the bundled `THIRD_PARTY_NOTICES.md` license file.
private struct LicenseNoticesSheet: View {
    @Environment(\.dismiss) private var dismiss

    private var noticesText: String {
        guard let url = Bundle.main.url(forResource: "THIRD_PARTY_NOTICES", withExtension: "md"),
            let text = try? String(contentsOf: url, encoding: .utf8)
        else {
            return "License notices file not found in this app bundle."
        }
        return text
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Text("Third-Party License Notices")
                    .font(.headline)
                Spacer()
                Button("Done") { dismiss() }
                    .keyboardShortcut(.cancelAction)
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 12)

            Divider()

            ScrollView {
                Text(noticesText)
                    .font(.system(.caption, design: .monospaced))
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(16)
            }
        }
        .frame(width: 600, height: 520)
    }
}
