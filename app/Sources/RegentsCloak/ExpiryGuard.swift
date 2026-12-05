import CloakChat
import Foundation
import Observation

/// Whether macOS lets deposit expiry alerts through, as Funds and Trust &
/// Proofs show it. Notices themselves go through `Notifier`.
enum ExpiryNotificationPermission: Equatable, Sendable {
    case authorized
    case notDetermined
    case denied
    case unavailable

    @MainActor
    static func check() async -> ExpiryNotificationPermission {
        await Notifier.shared.refresh()
        return current
    }

    /// Asks for permission (from the Enable Alerts press) and schedules the
    /// reminders left before `expiry`.
    @MainActor
    static func requestAndSchedule(for expiry: Date?) async -> ExpiryNotificationPermission {
        await Notifier.shared.ask()
        if current == .authorized {
            ExpiryReminders.schedule(ExpiryGuard.reminders(for: expiry, now: .now))
        }
        return current
    }

    @MainActor
    static func sendTestAlert() async -> Bool {
        await Notifier.shared.ask()
        guard current == .authorized else { return false }
        Notifier.shared.post(
            id: "sh.regents.cloak.expiry.test", title: "Cloak expiry alerts are on",
            body: "You'll be told 10, 5, 2 and 1 day before a deposit reaches its 30-day limit.")
        return true
    }

    @MainActor
    static func openSystemNotificationSettings() {
        Notifier.shared.openSystemSettings()
    }

    @MainActor
    private static var current: ExpiryNotificationPermission {
        switch Notifier.shared.permission {
        case .allowed: .authorized
        case .undecided: .notDetermined
        case .refused: .denied
        case .unavailable: .unavailable
        }
    }
}

/// The deposit's expiry reminders, scheduled through `Notifier`.
@MainActor
private enum ExpiryReminders {
    /// Replaces the reminders scheduled with `reminders`.
    static func schedule(_ reminders: [ExpiryReminder]) {
        Notifier.shared.removePending(ExpiryGuard.notificationIDs)
        guard !reminders.isEmpty else { return }
        Task {
            await askForDeposit()
            for item in reminders {
                Notifier.shared.post(id: item.id, title: item.title, body: item.body, at: item.fireAt)
            }
        }
    }

    /// Tells the deposit's owner that something in Funds needs them now.
    static func attention(_ body: String) {
        Task {
            await askForDeposit()
            Notifier.shared.post(id: ExpiryGuard.autoWithdrawFailureID, title: "Action needed in Funds", body: body)
        }
    }

    /// A deposit that can expire is the one case where Cloak asks macOS
    /// without a press: its owner has money that leaves reach at the limit,
    /// and must be able to hear of it before then.
    private static func askForDeposit() async {
        await Notifier.shared.refresh()
        if Notifier.shared.permission == .undecided { await Notifier.shared.ask() }
    }
}

extension ExpiryGuard {
    /// Wires `CloakChat.ExpiryGuard` to live `Payer`, `AppSettings`, `Observations`, and
    /// `Notifier`'s notices, which go out only while they are allowed.
    @MainActor
    convenience init(payer: Payer, settings: AppSettings) {
        let isBusy: @MainActor () -> Bool = {
            payer.queue.sending
                || payer.queue.held
                || payer.review != nil
                || payer.working > 0
                || payer.activity != nil
                || payer.view == nil
        }

        self.init(parts: Parts(
            autoWithdrawEnabled: { settings.autoWithdrawBeforeExpiry },
            depositExpires: { settings.depositExpires },
            payerState: { payer.state },
            withdrawBlock: { payer.withdrawBlock },
            isBusy: isBusy,
            estimateWithdrawalFee: { await payer.estimateWithdrawalFee() },
            quoteWithdrawal: {
                await payer.quoteWithdrawal()
                if case .withdrawal = payer.review { return true }
                return false
            },
            withdrawalConfirmBlock: {
                guard case .withdrawal(let quote) = payer.review else { return nil }
                return payer.confirmBlock(.withdrawal(quote))
            },
            cancelReview: { payer.cancelReview() },
            confirmWithdrawal: {
                await payer.confirm()
                return payer.stop != nil || payer.withdrawal?.phase == "waiting_funds"
            },
            syncNotifications: { reminders in
                ExpiryReminders.schedule(reminders)
            },
            notifyAttention: { body in
                ExpiryReminders.attention(body)
            },
            formatWei: { Ether.text(wei: $0) }
        ))

        let task = Task { [weak self] in
            guard let self else { return }
            for await snapshot in Observations({
                Snapshot(
                    expiry: settings.depositExpires,
                    autoWithdraw: settings.autoWithdrawBeforeExpiry,
                    state: payer.state,
                    paused: payer.withdrawBlock == .paused,
                    busy: isBusy())
            }) {
                self.handle(snapshot)
            }
        }
        attachWatch(task)
    }
}
