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
    static var lastError: String? {
        Notifier.shared.lastError
    }

    @MainActor
    static func check() async -> ExpiryNotificationPermission {
        await Notifier.shared.refresh()
        return current
    }

    @MainActor
    static func pendingReminderCount(for expiry: Date?) async -> Int {
        guard let expiry else { return 0 }
        let expected = Set(ExpiryGuard.reminders(for: expiry, now: .now).map(\.id))
        guard !expected.isEmpty else { return 0 }
        let pending = await Notifier.shared.pendingIdentifiers()
        return expected.intersection(pending).count
    }

    /// Asks for permission (from the Enable Alerts press) and schedules the
    /// reminders left before `expiry`.
    @MainActor
    static func requestAndSchedule(for expiry: Date?) async -> ExpiryNotificationPermission {
        await Notifier.shared.ask()
        if current == .authorized {
            await ExpiryReminders.scheduleAndAwait(ExpiryGuard.reminders(for: expiry, now: .now))
        }
        return current
    }

    @MainActor
    static func schedule(for expiry: Date?) async -> Int {
        await ExpiryReminders.scheduleAndAwait(ExpiryGuard.reminders(for: expiry, now: .now))
        return await pendingReminderCount(for: expiry)
    }

    @MainActor
    static func sendTestAlert() async -> (ok: Bool, error: String?) {
        await Notifier.shared.refresh()
        if current == .notDetermined || current == .unavailable {
            await Notifier.shared.ask()
        }
        guard current == .authorized else {
            return (false, Notifier.shared.lastError ?? "Notifications aren't enabled in System Settings.")
        }
        let error = await Notifier.shared.deliver(
            id: "sh.regents.cloak.expiry.test",
            title: "Cloak expiry alerts are on",
            body: "You'll be told 10, 5, 2 and 1 day before a deposit reaches its 30-day limit.")
        return (error == nil, error)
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
    private static var scheduleTask: Task<Void, Never>?

    /// Replaces the reminders scheduled with `reminders`.
    static func schedule(_ reminders: [ExpiryReminder]) {
        scheduleTask?.cancel()
        scheduleTask = Task { await scheduleAndAwait(reminders) }
    }

    static func scheduleAndAwait(_ reminders: [ExpiryReminder]) async {
        Notifier.shared.removePending(ExpiryGuard.notificationIDs)
        guard !reminders.isEmpty else { return }
        await askForDeposit()
        guard !Task.isCancelled else { return }
        for item in reminders {
            guard !Task.isCancelled else { return }
            await Notifier.shared.deliver(id: item.id, title: item.title, body: item.body, at: item.fireAt)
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
                    busy: isBusy(),
                    fundingBalanceWei: payer.funding?.ethBalance)
            }) {
                self.handle(snapshot)
            }
        }
        attachWatch(task)
    }
}

/// Schedules 7-day and 1-day local macOS notifications for Venice Inference API
/// keys that carry a `keyExpiration` date, without ever prompting for notification
/// permission unexpectedly. Always clears pending alerts when the key is removed.
@MainActor
enum VeniceKeyExpiryReminders {
    private static var syncTask: Task<Void, Never>?

    static func sync(expiration: Date?) {
        syncTask?.cancel()
        syncTask = Task {
            Notifier.shared.removePending(ExpiryGuard.veniceKeyExpiryIDs)
            guard let expiration else { return }
            let reminders = ExpiryGuard.veniceKeyReminders(for: expiration, now: .now)
            guard !reminders.isEmpty else { return }
            await Notifier.shared.refresh()
            guard !Task.isCancelled, Notifier.shared.permission == .allowed else { return }
            for item in reminders {
                guard !Task.isCancelled else { return }
                await Notifier.shared.deliver(id: item.id, title: item.title, body: item.body, at: item.fireAt)
            }
        }
    }
}
