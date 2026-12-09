import AppKit
import CloakChat
import CloakDoor
import Observation
import SwiftUI

/// Non-activating Liquid Glass floating permission prompt when a Connected App
/// calls Cloak's Local Context API without an active grant. Fails closed to `.deny`.
@MainActor
final class PermissionPromptHUDController {
    static let shared = PermissionPromptHUDController()

    @MainActor
    @Observable
    final class State {
        var prompt: PermissionRequestPrompt?
        var isPreview = false
        var selectedCategories: Set<AIProfileCategory> = Set(AIProfileCategory.allCases)
        var selectedInferenceBudgetMicroUSD: UInt64? = nil
        var remainingSeconds: Double = 25
        var totalSeconds: Double = 25
    }

    private struct PendingRequest {
        let prompt: PermissionRequestPrompt
        let isPreview: Bool
        let continuation: CheckedContinuation<PermissionDecision, Never>
    }

    private let state = State()
    private let panel = FloatingGlassHUDPanel(width: 412, height: 280)
    private let hosting: NSHostingController<PermissionPromptHUDView>
    private var queue: [PendingRequest] = []
    private var active: PendingRequest?
    private var countdownTask: Task<Void, Never>?

    private init() {
        hosting = NSHostingController(rootView: PermissionPromptHUDView(state: state, decide: { _ in }))
        hosting.rootView = PermissionPromptHUDView(state: state) { [weak self] in self?.resolveActive(with: $0) }
        panel.installGlassContent(hosting) { [weak self] in self?.resolveActive(with: .deny) }
    }

    func decide(for prompt: PermissionRequestPrompt, isPreview: Bool = false) async -> PermissionDecision {
        await withCheckedContinuation { continuation in
            queue.append(PendingRequest(prompt: prompt, isPreview: isPreview, continuation: continuation))
            if active == nil { presentNext() }
        }
    }

    func preview() {
        guard active?.isPreview != true, !queue.contains(where: \.isPreview) else { return }
        Task { @MainActor in
            let sample = PermissionRequestPrompt(
                appID: UUID(), appName: "Claude Code", purpose: "Prepare a weekly project report.",
                endpoint: "mcp:cloak_write_draft",
                requestedScopes: [.readLibraryFiles, .readAIProfile, .writeDrafts],
                requestedCategories: [.howIWork, .myProjects, .myInstructions],
                folderNames: ["Regents Docs"], outputDestinationLabel: "Reports",
                requestedInferenceBudgetMicroUSD: 500_000, timeoutSeconds: 20)
            _ = await decide(for: sample, isPreview: true)
        }
    }

    private func presentNext() {
        countdownTask?.cancel(); countdownTask = nil
        guard !queue.isEmpty else {
            active = nil; state.prompt = nil; state.isPreview = false
            panel.fadeOutIfVisible { [weak self] in self?.active == nil }
            return
        }
        let next = queue.removeFirst()
        active = next
        let total = max(next.prompt.timeoutSeconds, 5)
        state.prompt = next.prompt; state.isPreview = next.isPreview
        state.selectedCategories = next.prompt.requestedCategories.isEmpty ? Set(AIProfileCategory.allCases) : next.prompt.requestedCategories
        state.selectedInferenceBudgetMicroUSD = next.prompt.requestedInferenceBudgetMicroUSD
        state.totalSeconds = total; state.remainingSeconds = total
        panel.presentTopRight(hosting: hosting, width: 412, minHeight: 220, maxHeight: 460, fitHeight: 480, priority: .interactive)

        let promptID = next.prompt.id
        countdownTask = Task { [weak self] in
            let start = ContinuousClock.now
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(100))
                guard let self, self.active?.prompt.id == promptID else { return }
                let elapsed = start.duration(to: .now)
                let left = max(0, total - (Double(elapsed.components.seconds) + Double(elapsed.components.attoseconds) / 1e18))
                self.state.remainingSeconds = left
                if left <= 0 { self.resolveActive(with: .deny); return }
            }
        }
    }

    private func resolveActive(with decision: PermissionDecision) {
        guard let current = active else { return }
        countdownTask?.cancel(); countdownTask = nil; active = nil
        current.continuation.resume(returning: decision)
        presentNext()
    }
}

private struct PermissionPromptHUDView: View {
    @Bindable var state: PermissionPromptHUDController.State
    let decide: (PermissionDecision) -> Void

    var body: some View {
        if let prompt = state.prompt {
            let progress = state.totalSeconds > 0 ? max(0, min(1, state.remainingSeconds / state.totalSeconds)) : 0
            let missingCategories = prompt.requestedScopes.contains(.readAIProfile) && state.selectedCategories.isEmpty
            VStack(alignment: .leading, spacing: 11) {
                HStack(alignment: .top, spacing: 8) {
                    Image(systemName: "hand.raised.app.fill").font(.title3).foregroundStyle(.tint).accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 2) {
                        HStack(spacing: 6) {
                            Text("\(prompt.appName) is requesting access").font(.callout.weight(.semibold)).lineLimit(2)
                            if state.isPreview { StatusPill("PREVIEW", .attention) }
                        }
                        Text("Purpose: \(prompt.purpose)").font(.caption).foregroundStyle(.secondary).lineLimit(2)
                    }
                    Spacer(minLength: 6)
                    Text("\(Int(ceil(state.remainingSeconds)))s")
                        .font(.caption.monospacedDigit().weight(.semibold)).foregroundStyle(.secondary)
                        .padding(.horizontal, 6).padding(.vertical, 2).background(Color.secondary.opacity(0.14), in: Capsule())
                }

                VStack(alignment: .leading, spacing: 6) {
                    Text("Requested permissions").font(.caption2.weight(.semibold)).foregroundStyle(.secondary)
                    ForEach(prompt.requestedScopes) { scope in
                        HStack(spacing: 6) {
                            Image(systemName: scope.symbol).font(.caption).foregroundStyle(.tint).frame(width: 16).accessibilityHidden(true)
                            Text(scope.title).font(.caption.weight(.medium))
                            Spacer()
                            if scope == .readLibraryFiles, !prompt.folderNames.isEmpty {
                                Text(prompt.folderNames.prefix(2).joined(separator: ", ")).font(.caption2).foregroundStyle(.secondary).lineLimit(1)
                            } else if scope == .writeDrafts {
                                Text(prompt.outputDestinationLabel ?? "Private Inbox").font(.caption2).foregroundStyle(.secondary).lineLimit(1)
                            }
                        }
                    }
                    HStack(spacing: 6) {
                        Image(systemName: "creditcard").font(.caption).foregroundStyle(.tint).frame(width: 16).accessibilityHidden(true)
                        Text("Inference spend cap").font(.caption.weight(.medium))
                        Spacer()
                        Picker("Inference spend cap", selection: $state.selectedInferenceBudgetMicroUSD) {
                            Text("Default rules").tag(UInt64?.none)
                            Text("Up to $0.25").tag(UInt64?.some(250_000))
                            Text("Up to $0.50").tag(UInt64?.some(500_000))
                            Text("Up to $1.00").tag(UInt64?.some(1_000_000))
                            Text("Up to $2.00").tag(UInt64?.some(2_000_000))
                        }
                        .labelsHidden().controlSize(.mini).frame(maxWidth: 130)
                    }
                    if prompt.requestedScopes.contains(.readAIProfile) {
                        VStack(alignment: .leading, spacing: 4) {
                            Text("Profile categories to share").font(.caption2).foregroundStyle(.secondary)
                            let cats = prompt.requestedCategories.isEmpty ? AIProfileCategory.allCases : AIProfileCategory.allCases.filter { prompt.requestedCategories.contains($0) }
                            LazyVGrid(columns: [GridItem(.adaptive(minimum: 120), spacing: 6)], alignment: .leading, spacing: 4) {
                                ForEach(cats) { cat in
                                    Toggle(cat.title, isOn: Binding(
                                        get: { state.selectedCategories.contains(cat) },
                                        set: { if $0 { state.selectedCategories.insert(cat) } else { state.selectedCategories.remove(cat) } }
                                    ))
                                    .toggleStyle(.checkbox).controlSize(.mini)
                                }
                            }
                        }
                        .padding(.top, 2)
                    }
                }
                .padding(8)
                .background(Color(nsColor: .controlBackgroundColor).opacity(0.65), in: RoundedRectangle(cornerRadius: 8))

                VStack(alignment: .leading, spacing: 4) {
                    ForEach(prompt.blockedBoundaries) { blocked in
                        HStack(spacing: 6) {
                            Image(systemName: blocked.symbol).font(.caption2).foregroundStyle(.secondary).frame(width: 16).accessibilityHidden(true)
                            Text(blocked.title).font(.caption2).foregroundStyle(.secondary)
                            Spacer()
                            StatusPill("Not permitted", .blocked)
                        }
                    }
                }

                GeometryReader { proxy in
                    Capsule().fill(Color.secondary.opacity(0.18))
                        .overlay(alignment: .leading) { Capsule().fill(Color.accentColor.opacity(0.75)).frame(width: proxy.size.width * progress) }
                }
                .frame(height: 3)

                HStack(spacing: 8) {
                    Button("Deny") { decide(.deny) }.controlSize(.small)
                    Spacer()
                    Button("Allow once") {
                        decide(.allowOnce(categories: state.selectedCategories, inferenceBudgetMicroUSD: state.selectedInferenceBudgetMicroUSD))
                    }.controlSize(.small).disabled(missingCategories)
                    Button("Allow for 1 hour") {
                        decide(.allowForOneHour(categories: state.selectedCategories, inferenceBudgetMicroUSD: state.selectedInferenceBudgetMicroUSD))
                    }.buttonStyle(.cloakProminent).controlSize(.small).disabled(missingCategories)
                }
            }
            .padding(14)
        }
    }
}
