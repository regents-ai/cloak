import CloakChat
import CloakDoor
import CloakSupervisor
import SwiftUI

struct IncognitoSwitch: View {
    @Bindable var settings: AppSettings
    var compact = false

    var body: some View {
        HStack(spacing: 8) {
            if compact {
                Image(systemName: "theatermasks").frame(width: 28).foregroundStyle(.secondary).accessibilityHidden(true)
            }
            Toggle(isOn: $settings.doorMaskEntities) {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Incognito").font(.callout.weight(compact ? .semibold : .medium))
                    if !compact {
                        Text("Mask detected personal details in new requests. Cloak restores them in replies on this Mac.")
                            .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .toggleStyle(.switch)
            .controlSize(compact ? .small : .regular)
            .accessibilityLabel("Incognito, mask personal details")
            .help("Applies to Chat and connected apps. Tor and secret blocking are separate settings.")
        }
    }
}

extension AgentAppPolicy.TempoAllowance {
    var remainingLabel: String {
        let left = ArcUSDC(microUnits: remaining).formattedUSD
        let total = ArcUSDC(microUnits: limit).formattedUSD
        return remaining == 0 ? "Budget used · Open Rules to reset" : "\(left) of \(total) left"
    }
}

struct TempoBudgetPicker: View {
    @Binding var allowance: AgentAppPolicy.TempoAllowance?

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            Picker("Budget per app", selection: Binding(
                get: { allowance?.limit ?? 0 },
                set: { amount in
                    if amount != allowance?.limit {
                        allowance = amount == 0 ? nil : .init(microUSD: amount)
                    }
                }
            )) {
                Text("Standard limits").tag(UInt64(0))
                ForEach([1, 5, 10, 25], id: \.self) { amount in
                    Text("$\(amount)").tag(UInt64(amount) * 1_000_000)
                }
            }
            .accessibilityLabel("One-time budget per app")
            if let active = allowance, active.remaining < active.limit {
                AdaptiveSplitRow {
                    Text("\(ArcUSDC(microUnits: active.remaining).formattedUSD) left").monospacedDigit()
                } trailing: {
                    Button("Reset to \(ArcUSDC(microUnits: active.limit).formattedUSD)") {
                        allowance = .init(microUSD: active.limit)
                    }.controlSize(.small)
                }
            }
            Text("Covers Tempo inference only. Deposits and network fees are separate. Pending requests count. No automatic renewal.")
                .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
        }
    }
}

struct AppRequestsSwitch: View {
    let settings: AppSettings
    var compact = false

    static func enabled(in settings: AppSettings) -> Binding<Bool> {
        Binding(get: { !settings.doorPaused }, set: { settings.doorPaused = !$0 })
    }

    var body: some View {
        Toggle(isOn: Self.enabled(in: settings)) {
            if !compact { Text("App requests").font(.callout.weight(.medium)) }
        }
        .toggleStyle(.switch)
        .controlSize(.small)
        .accessibilityLabel("Allow requests from connected apps")
        .tip("Pause or resume all connected apps. Cloak Chat and your app settings stay unchanged.")
    }
}

struct AgentSetup: View {
    let settings: AppSettings
    let supervisor: Supervisor
    @Binding var route: Door.MacRoute
    @Binding var allowance: AgentAppPolicy.TempoAllowance?
    @Binding var tempoModel: String?
    @State private var model: String?

    private var provider: SettingsView.CloudProviderTab? {
        switch route {
        case .boundlessX402, .boundlessKey, .tempo: .boundless
        case .near: .near
        case .zkapi: .zkapi
        default: PayProvider.allCases.first { $0.macRoute == route }?.cloudTab
        }
    }

    var body: some View {
        Section {
            if settings.doorPaused {
                Label("Requests are paused. Use the switch above to resume.", systemImage: "pause.circle")
            }
            Picker("New apps use", selection: $route) {
                Text("Boundless · Tempo").tag(Door.MacRoute.tempo)
                Text("Boundless · Base").tag(Door.MacRoute.boundlessX402)
                Text("Boundless · API key").tag(Door.MacRoute.boundlessKey)
                Divider()
                ForEach(Door.MacRoute.allCases.filter { $0 != .tempo && !$0.isPinnedBoundless }) { Text($0.title).tag($0) }
            }
            if let refusal = AppSettings.doorRouteRefusal(for: route, in: .standard) {
                Text(refusal).foregroundStyle(.secondary)
                Button("Open security settings") { AppDelegate.current?.showGeneralSettings(.preferences) }
            } else {
                if route == .boundlessX402 {
                    boundless
                } else if route == .tempo {
                    let models = AppDelegate.current?.madeChat?.wallet.look?.models ?? []
                    if !models.isEmpty {
                        Picker("Model", selection: $tempoModel) {
                            Text("Let the app choose").tag(String?.none)
                            ForEach(models) { item in
                                Text(verbatim: BoundlessMode.modelTitle(item.id)).tag(Optional(item.id))
                            }
                        }
                    } else {
                        Text("Use the app’s model or refresh Tempo in Cloud to choose one here.").foregroundStyle(.secondary)
                    }
                    TempoBudgetPicker(allowance: $allowance)
                        .onChange(of: models.map(\.id)) { _, ids in
                            if let tempoModel, !ids.contains(tempoModel) { self.tempoModel = nil }
                        }
                    if supervisor.phase != .running {
                        InlineStartTorBanner(message: "Start Tor to use Tempo with connected apps.",
                                             supervisor: supervisor, settings: settings)
                    }
                } else if route == .local {
                    Button("Open Local Models") {
                        AppDelegate.current?.openLocalModels(returnTo: .init(sphere: .chat, label: "Agent"))
                    }
                }
                if let provider {
                    Button("Open \(route.providerName) settings") {
                        AppDelegate.current?.showPrivateCloudSettings(provider, returnTo: .init(sphere: .chat, label: "Agent"))
                    }
                }
            }
        } header: {
            Text("Choose a provider")
        } footer: {
            Text("To change a connected app, open Rules and choose Run with.")
        }
        Section {
            IncognitoSwitch(settings: settings)
            if route == .boundlessX402 && settings.effectiveSecurityProfile.allowsTokenInference {
                TokenTorToggleRow(settings: settings)
            }
        } header: {
            Text("Privacy for Chat and apps")
        } footer: {
            Text("Only requests sent through Cloak use these settings. Turn off other providers in your app to keep all requests here.")
        }
    }

    @ViewBuilder private var boundless: some View {
        Text("Pay per request. Review each price before paying. Text Chat Completions only, without tools or files.")
        Text("For Claude Code or Codex, choose Tempo or another compatible provider.")
            .font(.callout).foregroundStyle(.secondary)
        if settings.tokenTor && supervisor.phase != .running {
            InlineStartTorBanner(message: "Boundless is waiting for Tor.", supervisor: supervisor, settings: settings)
        }
        if let payments = AppDelegate.current?.boundless {
            if payments.rail != .base {
                Text("Choose Base in Boundless settings, then refresh the model list.")
            } else {
                if let reason = payments.setupHint { Text(reason).foregroundStyle(.secondary) }
                let models = payments.models
                if !models.isEmpty {
                    let id = model ?? payments.model
                    let selected = models.contains { $0.id == id } ? id : ""
                    AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, trailingWrap: .trailing) {
                        Text("Use this exact model ID in your app")
                    } trailing: {
                        BoundlessModelMenu(model: selected, catalog: models) { model = $0 }
                    }
                    if !selected.isEmpty {
                        Copyable(text: selected).font(.callout)
                    }
                }
            }
        }
    }
}
