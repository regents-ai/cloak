import CloakSupervisor
import SwiftUI

/// The Welcome sheet over Chat: shown once on the first launch, and again
/// from the menu, Settings → General or ⌘/. One page with two buttons. Get
/// started puts Chat in Local and, while no Local model can answer, starts
/// the download it needs (`Chat.neededLocalDownload`, the 3.1 GB starter on
/// a new install); a Mac too small for any starts in NEAR AI instead.
/// Connect apps opens Connected Apps.
struct TourView: View {
    let chat: Chat
    let showConnectedApps: () -> Void
    var showPhonePairing: () -> Void = {}
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(spacing: 24) {
            VStack(spacing: 6) {
                Text("Welcome")
                    .font(.title.weight(.semibold))
                Text("Private AI that runs on this Mac.")
                    .foregroundStyle(.secondary)
            }
            VStack(spacing: 10) {
                Button(action: getStarted) {
                    Text("Get started")
                        .frame(maxWidth: .infinity)
                }
                .buttonStyle(.borderedProminent)
                .keyboardShortcut(.defaultAction)
                Button {
                    dismiss()
                    showConnectedApps()
                } label: {
                    Text("Connect apps")
                        .frame(maxWidth: .infinity)
                }
                Button {
                    dismiss()
                    showPhonePairing()
                } label: {
                    Label("Pair iPhone & Web (Optional)", systemImage: "laptopcomputer.and.iphone")
                        .frame(maxWidth: .infinity)
                }
            }
            .controlSize(.extraLarge)
            if let caption {
                Text(caption)
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(.center)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(32)
        .frame(width: 400)
        .onExitCommand { dismiss() }
    }

    /// What Get started will do, when it does more than open Chat.
    private var caption: String? {
        guard chat.firstLocalDownload.fits else {
            return chat.isModeAllowed(.near)
                ? "This Mac can't run a local model, so Cloak starts with \(Chat.Kind.near.name)."
                : "This Mac can't run a local model."
        }
        guard let needed = chat.neededLocalDownload, needed.state != .installed else { return nil }
        return "Downloads a \(DownloadSection.text(needed.total)) model. You can type your first question while it arrives."
    }

    private func getStarted() {
        if chat.firstLocalDownload.fits {
            chat.selectMode(.llama)
            chat.downloadNeededLocalModel()
        } else {
            chat.selectMode(.near)
        }
        dismiss()
    }
}
