import CloakChat
import SwiftUI

/// Inline Connections mode switcher surfaced near local Download controls when the
/// active profile (Local only, Anon only, or Strict Offline Session) blocks direct
/// Hugging Face or offline-dataset downloads.
struct InlineDownloadModeBar: View {
    @Bindable var settings: AppSettings
    let targetLabel: String
    let onContinue: () -> Void
    let onDismiss: () -> Void

    var body: some View {
        let block = DownloadModeBlockReason.evaluate(
            profile: settings.securityProfile,
            offlineSessionEnforced: settings.offlineSessionEnforced
        )
        let accent: Color = block == nil ? .green : .orange

        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Image(systemName: block == nil ? "checkmark.circle.fill" : "lock.shield")
                    .foregroundStyle(accent)
                    .accessibilityHidden(true)
                Text(block?.title ?? "Ready to download \(targetLabel)")
                    .font(.callout.weight(.semibold))
                    .fixedSize(horizontal: false, vertical: true)
                    .textSelection(.enabled)
                Spacer(minLength: 6)
                Button("Dismiss", action: onDismiss)
                    .buttonStyle(.borderless)
                    .font(.caption)
                    .fixedSize()
            }

            Text(
                settings.paranoidModeEnabled
                    ? "Paranoid Mode locks Anon only (Tor) and pauses direct model downloads. "
                        + "Turn off Paranoid Mode to switch to All modes and download \(targetLabel)."
                    : (block?.detail ?? "All modes is active. Start downloading \(targetLabel) whenever you’re ready.")
            )
                .font(.caption)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
                .textSelection(.enabled)

            let modePicker = Picker("Connections", selection: $settings.securityProfile) {
                ForEach(SecurityProfile.allCases) { profile in
                    Text(profile.title).tag(profile)
                }
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .controlSize(.small)
            .disabled(settings.paranoidModeEnabled || settings.offlineSessionEnforced)
            .accessibilityLabel("Connections mode")

            let buttonTitle = settings.paranoidModeEnabled
                ? "Turn Off Paranoid Mode & Download"
                : (block?.primaryActionTitle ?? "Download Now")
            let primaryButton = Button(buttonTitle) {
                settings.paranoidModeEnabled = false
                settings.offlineSessionEnforced = false
                settings.securityProfile = .privateCloud
                onContinue()
            }
            .buttonStyle(.cloakProminent)
            .controlSize(.small)
            .fixedSize()

            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) {
                    modePicker.fixedSize()
                    Spacer(minLength: 6)
                    primaryButton
                }
                VStack(alignment: .leading, spacing: 8) {
                    modePicker
                    HStack {
                        Spacer(minLength: 0)
                        primaryButton
                    }
                }
            }

            if settings.offlineSessionEnforced {
                Toggle("Strict Offline Session", isOn: $settings.offlineSessionEnforced)
                    .font(.caption)
                    .controlSize(.small)
            }
        }
        .padding(10)
        .background(accent.opacity(0.08), in: RoundedRectangle(cornerRadius: 8))
        .overlay {
            RoundedRectangle(cornerRadius: 8)
                .stroke(accent.opacity(0.28), lineWidth: 1)
        }
    }
}
