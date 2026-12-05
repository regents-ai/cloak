import CloakChat
import CloakSupervisor
import SwiftUI

/// NEAR mode's switch, Tor (`AppSettings.nearTor`), and beside it what
/// NEAR's hardware check last found. The check runs as this shows, and
/// again each time the route changes.
struct NearSwitches: View {
    @Bindable var settings: AppSettings
    let nearMode: NearMode
    let supervisor: Supervisor
    let download: ModelDownload

    var body: some View {
        HStack(spacing: 6) {
            CompactPrivacyToggleButton(
                symbol: torSymbol,
                label: "Tor",
                isOn: settings.nearTor,
                isActive: settings.nearTor && supervisor.phase == .running,
                isBusy: settings.nearTor && supervisor.phase.state == .preparing,
                tip: settings.nearTor
                    ? (supervisor.phase == .running
                        ? "Tor is ON for NEAR — NEAR and Intel see a Tor exit IP (slower). Click to turn off."
                        : "Tor is ON for NEAR (starting Cloak…). Click to switch back to direct.")
                    : "Tor is OFF for NEAR — NEAR and Intel see this Mac's IP. Click to route through Tor."
            ) {
                let next = !settings.nearTor
                settings.nearTor = next
                if next, supervisor.phase != .running, supervisor.phase.state != .preparing, download.state == .installed {
                    supervisor.send(.start)
                }
            }
            if settings.nearTor {
                CoverTrafficToggleButton(settings: settings, supervisor: supervisor)
            }
            NearStatus(settings: settings, nearMode: nearMode)
                .font(.caption)
                .padding(.leading, 2)
        }
        .task(id: "\(nearMode.route == nil ? "nil" : (settings.nearTor ? "tor" : "direct"))|\(settings.nearModel)") {
            await nearMode.check()
            await nearMode.refreshModels()
        }
    }
}

struct CoverTrafficToggleButton: View {
    let settings: AppSettings
    let supervisor: Supervisor

    var body: some View {
        let locked = settings.securityProfile.enforcesTorAndCover
        CompactPrivacyToggleButton(
            symbol: "waveform.path",
            label: "Cover Traffic",
            isOn: settings.cover,
            isActive: settings.cover && supervisor.phase == .running,
            isBusy: false,
            tip: locked
                ? "Cover Traffic is locked ON with the Anon only profile."
                : (settings.cover
                    ? (supervisor.phase == .running
                        ? "Cover Traffic is ON — sending random public Tor fetches (~3/min) to blur prompt timing. Click to turn off."
                        : "Cover Traffic is ON (starts when Cloak runs). Click to turn off.")
                    : "Cover Traffic is OFF — click to send random public Tor fetches (~3/min) to blur prompt timing.")
        ) {
            if !locked {
                settings.cover.toggle()
            }
        }
    }
}

/// What NEAR's hardware check last found: under way, with how long it has
/// taken; passed, as a pill and how long ago, the pill grey once the next
/// message checks again; verified and refused, red, with Check Again;
/// failed to reach NEAR or Intel, orange, with Check Again; or paused while
/// Tor needs Cloak running.
private struct NearStatus: View {
    let settings: AppSettings
    let nearMode: NearMode

    var body: some View {
        if nearMode.route == nil {
            StatusPill("Tor paused", .off)
                .tip("Hardware check over Tor runs once Cloak starts.")
        } else if let started = nearMode.checking {
            Busy(title: settings.nearTor ? "Checking NEAR's hardware through Tor" : "Checking NEAR's hardware", started: started)
        } else if let stop = nearMode.checkStop {
            let verificationFailed = stop.kind == .refused || stop.kind == .pin || stop.kind == .reply
            let viaTor = settings.nearTor
            HStack(spacing: 4) {
                StatusPill(
                    stop.title(viaTor: viaTor), verificationFailed ? .blocked : .attention,
                    symbol: verificationFailed ? "exclamationmark.shield.fill" : "shield.slash"
                )
                .tip("\(stop.title(viaTor: viaTor)): \(stop.words(viaTor: viaTor))")
                SymbolButton("Check Again", symbol: "arrow.clockwise") { Task { await nearMode.check() } }
            }
        } else if let proof = nearMode.proof {
            // Each minute from the check, so the age and the freshness
            // passing show as they happen.
            TimelineView(.periodic(from: proof.passedAt, by: 60)) { context in
                let age = context.date.timeIntervalSince(proof.passedAt)
                let everyMessage = settings.proofFreshness == .everyMessage
                let fresh = everyMessage ? age < 300 : age < Double(settings.proofFreshness.rawValue)
                let words = Self.checked(proof, age: age) + (everyMessage ? ". Next message checks again." : (fresh ? "." : ". Next message checks again."))
                HStack(spacing: 4) {
                    StatusPill("Hardware checked", fresh ? .ready : .off, symbol: "checkmark.shield")
                    Text(Self.age(age))
                        .foregroundStyle(.secondary)
                }
                .tip(words)
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(words)
            }
        }
    }

    /// "Checked 2 min ago: 1 server, 8 GPUs", or with several servers,
    /// "Checked 2 min ago: 3 servers, 8 GPUs on one", plus negotiated TLS
    /// key exchange when reported by `cloak-near`.
    private static func checked(_ proof: NearProof, age: TimeInterval) -> String {
        let minutes = Int(age / 60)
        let when = minutes < 1 ? "just now" : "\(minutes) min ago"
        let gpus = proof.gpus == 1 ? "1 GPU" : "\(proof.gpus) GPUs"
        let base = proof.modelServers == 1
            ? "NEAR attestation checked \(when): 1 server, \(gpus) · \(Near.encryptionLabel)"
            : "NEAR attestation checked \(when): \(proof.modelServers) servers, \(gpus) on one · \(Near.encryptionLabel)"
        if let tls = proof.tlsSummary {
            return "\(base) · \(tls)"
        }
        return base
    }

    /// "just now", or "9 min ago".
    private static func age(_ age: TimeInterval) -> String {
        let minutes = Int(age / 60)
        return minutes < 1 ? "just now" : "\(minutes) min ago"
    }
}
