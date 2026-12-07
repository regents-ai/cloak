#if DARKBLOOM
import CloakDarkbloom
import CloakSupervisor
import SwiftUI

/// Payout-ranked eligible models, download progress, and model switching.
struct DarkbloomModelsSection: View {
    let mode: DarkbloomMode
    var idleMaxRAMGB: Int = 0
    let flashDownload: Bool
    let onRequestSwitch: () -> Void
    let onRequestCancelDownload: (String) -> Void

    @State private var showAllModels = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        let fitting = mode.eligibleModels
        let selectedID = mode.recommended?.id
        let topPreview: [DarkbloomSnapshot.Model] = {
            guard !showAllModels, fitting.count > 3 else { return fitting }
            var shown = Array(fitting.prefix(3))
            for c in fitting where c.id == selectedID || c.downloaded || mode.isModelServing(c) {
                if !shown.contains(where: { $0.id == c.id }) { shown.append(c) }
            }
            return shown
        }()
        let hiddenCount = max(0, fitting.count - topPreview.count)

        Section {
            if fitting.isEmpty {
                Text(noModel).foregroundStyle(.secondary)
            } else {
                ForEach(topPreview) { entry in
                    modelRow(entry, isSelected: entry.id == selectedID, isTopEarner: mode.pricing != nil && fitting.count > 1 && entry.id == mode.topEarnerID)
                }
                if hiddenCount > 0 || showAllModels && fitting.count > 3 {
                    DisclosureHeader(showAllModels ? "Show fewer" : "Show \(hiddenCount) more", isExpanded: $showAllModels, secondaryTitle: true)
                }
            }
            if let error = mode.modelRefreshError { Label(error, systemImage: "exclamationmark.circle").font(.callout).foregroundStyle(.secondary) }
        } header: {
            HStack(spacing: 6) {
                Text("Model"); InfoButton("About Model", note: modelNote)
                if idleMaxRAMGB > 0 { MetricPill("Up to \(idleMaxRAMGB) GB") }
                if MacHardwareProfile.current.isM5OrNewer { MetricPill(MacHardwareProfile.current.brandString, tint: .accentColor, fillOpacity: 0.12) }
                Spacer(minLength: 0)
                if mode.pricing != nil, fitting.count > 1 { Text("Ranked by payout").font(.caption).foregroundStyle(.secondary) }
                Button { mode.refreshModels() } label: {
                    HStack(spacing: 4) {
                        Text(mode.refreshingModels ? "Refreshing…" : "Refresh")
                        if mode.refreshingModels { ProgressView().controlSize(.small) }
                        else { Image(systemName: "arrow.clockwise").accessibilityHidden(true) }
                    }
                }
                .buttonStyle(.borderless).font(.caption).disabled(mode.refreshingModels)
                .accessibilityLabel(mode.refreshingModels ? "Refreshing model list" : "Refresh model list and payout rates")
            }
        }
    }

    @ViewBuilder
    private func modelRow(_ entry: DarkbloomSnapshot.Model, isSelected: Bool, isTopEarner: Bool) -> some View {
        let price = mode.price(for: entry)
        LabeledContent { modelAction(entry, isSelected: isSelected) } label: {
            Button { mode.selectModel(entry.id) } label: {
                HStack(spacing: 8) {
                    Image(systemName: isSelected ? "largecircle.fill.circle" : "circle")
                        .foregroundStyle(isSelected ? AnyShapeStyle(.tint) : AnyShapeStyle(.secondary)).accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 2) {
                        HStack(spacing: 6) {
                            Text(entry.displayName).fontWeight(isSelected ? .medium : .regular).lineLimit(1)
                            if mode.isModelServing(entry) { StatusPill("Serving", .ready) }
                            else if isTopEarner { StatusPill("Top Earner", .ready) }
                        }
                        Text([entry.sizeGb.map { "\($0.formatted(.number.precision(.fractionLength(1)))) GB" }, price?.compactRate].compactMap(\.self).joined(separator: " · "))
                            .font(.caption).foregroundStyle(.secondary).monospacedDigit().lineLimit(1)
                    }
                    Spacer(minLength: 0)
                }.frame(maxWidth: .infinity, alignment: .leading).contentShape(.rect)
            }.buttonStyle(.plain).accessibilityAddTraits(isSelected ? .isSelected : [])
        }
        .tip([price.map { "Darkbloom payout rate: \($0.compactRate) tokens (in | out, 0% platform cut)." }, entry.description.flatMap { $0.isEmpty ? nil : $0 }].compactMap(\.self).joined(separator: " "))
    }

    @ViewBuilder
    private func modelAction(_ model: DarkbloomSnapshot.Model, isSelected: Bool) -> some View {
        if let op = mode.activeDownload(for: model.id) {
            HStack(spacing: 6) {
                Group {
                    if let progress = op.progress { ProgressView(value: progress).accessibilityValue(progress.formatted(.percent.precision(.fractionLength(0)))) }
                    else { ProgressView(value: nil as Double?) }
                }.frame(width: 90).accessibilityLabel("Download")
                if let progress = op.progress {
                    Text(progress.formatted(.percent.precision(.fractionLength(0)))).font(.caption).foregroundStyle(.secondary).monospacedDigit().frame(minWidth: 28, alignment: .trailing)
                }
                if op.cancellable { SymbolButton("Cancel Download", symbol: "xmark.circle") { onRequestCancelDownload(op.id) }.overhanging() }
            }
        } else if model.downloaded {
            if isSelected, mode.isOn, !mode.isModelServing(model) {
                Button("Switch", action: onRequestSwitch).buttonStyle(.borderedProminent).controlSize(.small)
            } else {
                Image(systemName: "checkmark.circle.fill").foregroundStyle(.green).tip("Downloaded").accessibilityLabel("Downloaded")
            }
        } else if isSelected {
            Button { mode.downloadModel(model.id) } label: { Label("Download", systemImage: "arrow.down.circle.fill") }
                .buttonStyle(.borderedProminent).controlSize(.small)
                .overlay(RoundedRectangle(cornerRadius: 7, style: .continuous).stroke(Color.accentColor, lineWidth: flashDownload ? 2 : 0).padding(-3).opacity(flashDownload ? 1 : 0))
                .animation(reduceMotion ? nil : Motion.quick, value: flashDownload)
        } else {
            Button("Download") { mode.downloadModel(model.id) }.controlSize(.small)
        }
    }

    private var noModel: String {
        if mode.snapshot?.catalogError != nil { return "Darkbloom's model list is unavailable." }
        if mode.room == nil { return "Darkbloom doesn't say what fits." }
        return idleMaxRAMGB > 0 ? "No Darkbloom model fits within your \(idleMaxRAMGB) GB idle RAM cap. Raise Max RAM below to see fitting models." : "No model fits beside Cloak."
    }

    private var modelNote: String {
        let room = mode.snapshot?.memory.pinBudgetGb.map { " (\($0.formatted(.number.precision(.fractionLength(0)))) GB Darkbloom budget)" } ?? ""
        return "Darkbloom models that fit beside Cloak, which reserves \(Memory.text(mode.cloakMemory))\(room). Ranked highest payout first using Darkbloom's live token pricing (0% platform cut)."
    }
}
#endif
