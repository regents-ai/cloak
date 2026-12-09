import Foundation
import os

public struct ExpiryReminder: Equatable, Sendable {
    public let id: String
    public let daysBefore: Int
    public let fireAt: Date
    public let title: String
    public let body: String

    public init(id: String, daysBefore: Int, fireAt: Date, title: String, body: String) {
        self.id = id; self.daysBefore = daysBefore; self.fireAt = fireAt; self.title = title; self.body = body
    }
}

@MainActor
public final class ExpiryGuard {
    public struct Snapshot: Equatable, Sendable {
        public var expiry: Date?
        public var autoWithdraw: Bool
        public var state: Payer.State
        public var paused: Bool
        public var busy: Bool
        public var fundingBalanceWei: String?

        public init(
            expiry: Date?,
            autoWithdraw: Bool,
            state: Payer.State,
            paused: Bool,
            busy: Bool = false,
            fundingBalanceWei: String? = nil
        ) {
            self.expiry = expiry; self.autoWithdraw = autoWithdraw; self.state = state
            self.paused = paused; self.busy = busy; self.fundingBalanceWei = fundingBalanceWei
        }
    }

    public struct Parts: Sendable {
        public var now: @MainActor () -> Date
        public var sleep: @MainActor (TimeInterval) async -> Bool
        public var autoWithdrawEnabled: @MainActor () -> Bool
        public var depositExpires: @MainActor () -> Date?
        public var payerState: @MainActor () -> Payer.State
        public var withdrawBlock: @MainActor () -> Payer.Block?
        public var isBusy: @MainActor () -> Bool
        public var estimateWithdrawalFee: @MainActor () async -> WithdrawalFeeEstimate?
        public var quoteWithdrawal: @MainActor () async -> Bool
        public var withdrawalConfirmBlock: @MainActor () -> Payer.Block?
        public var cancelReview: @MainActor () -> Void
        public var confirmWithdrawal: @MainActor () async -> Bool
        public var syncNotifications: @MainActor ([ExpiryReminder]) -> Void
        public var notifyAttention: @MainActor (String) -> Void
        public var formatWei: @MainActor (String) -> String?

        public init(
            now: @escaping @MainActor () -> Date = { .now },
            sleep: @escaping @MainActor (TimeInterval) async -> Bool = { (try? await Task.sleep(for: .seconds($0))) != nil },
            autoWithdrawEnabled: @escaping @MainActor () -> Bool,
            depositExpires: @escaping @MainActor () -> Date?,
            payerState: @escaping @MainActor () -> Payer.State,
            withdrawBlock: @escaping @MainActor () -> Payer.Block?,
            isBusy: @escaping @MainActor () -> Bool,
            estimateWithdrawalFee: @escaping @MainActor () async -> WithdrawalFeeEstimate?,
            quoteWithdrawal: @escaping @MainActor () async -> Bool,
            withdrawalConfirmBlock: @escaping @MainActor () -> Payer.Block?,
            cancelReview: @escaping @MainActor () -> Void,
            confirmWithdrawal: @escaping @MainActor () async -> Bool,
            syncNotifications: @escaping @MainActor ([ExpiryReminder]) -> Void,
            notifyAttention: @escaping @MainActor (String) -> Void,
            formatWei: @escaping @MainActor (String) -> String? = ExpiryGuard.defaultFormatWei
        ) {
            self.now = now; self.sleep = sleep; self.autoWithdrawEnabled = autoWithdrawEnabled
            self.depositExpires = depositExpires; self.payerState = payerState; self.withdrawBlock = withdrawBlock
            self.isBusy = isBusy; self.estimateWithdrawalFee = estimateWithdrawalFee; self.quoteWithdrawal = quoteWithdrawal
            self.withdrawalConfirmBlock = withdrawalConfirmBlock; self.cancelReview = cancelReview
            self.confirmWithdrawal = confirmWithdrawal; self.syncNotifications = syncNotifications
            self.notifyAttention = notifyAttention; self.formatWei = formatWei
        }
    }

    public static let notificationIDs = [
        "sh.regents.cloak.expiry.10d", "sh.regents.cloak.expiry.5d",
        "sh.regents.cloak.expiry.2d", "sh.regents.cloak.expiry.1d",
    ]
    public static let veniceKeyExpiryIDs = [
        "sh.regents.cloak.venice.key.expiry.7d", "sh.regents.cloak.venice.key.expiry.1d",
    ]
    public static let autoWithdrawFailureID = "sh.regents.cloak.expiry.autowithdraw.failed"
    public static let autoWithdrawLead: TimeInterval = 3 * 24 * 60 * 60
    public static let deferralRetryCooldown: TimeInterval = 15 * 60

    private let parts: Parts
    private let logger = Logger(subsystem: "sh.regents.cloak.app", category: "expiry")
    private var watchTask: Task<Void, Never>?
    private var autoWithdrawTask: Task<Void, Never>?
    private var autoWithdrawTaskID: UUID?
    private var scheduledKey: (expiry: Date, paused: Bool, fundingBalanceWei: String?)?
    private var deferredExpiry: Date?
    private var deferredAt: Date?
    private var deferredBalanceWei: String?
    private var notifiedEstimateErrorExpiry: Date?
    private var notifiedShortfallExpiry: Date?
    public private(set) var isExecutingAutoWithdraw = false
    public private(set) var attemptedExpiry: Date?

    public init(parts: Parts) { self.parts = parts }
    deinit { watchTask?.cancel(); autoWithdrawTask?.cancel() }

    public func attachWatch(_ task: Task<Void, Never>) { watchTask?.cancel(); watchTask = task }

    public static func reminders(for expiry: Date?, now: Date) -> [ExpiryReminder] {
        guard let expiry, expiry > now else { return [] }
        let formatted = expiry.formatted(date: .abbreviated, time: .omitted)
        return buildReminders(for: expiry, now: now, schedule: [
            (notificationIDs[0], 10, "Anon Inference deposit expires in 10 days", "Withdraw your unspent ETH in Cloak Funds before \(formatted)."),
            (notificationIDs[1], 5, "Anon Inference deposit expires in 5 days", "Open Cloak Funds and withdraw your deposit before \(formatted)."),
            (notificationIDs[2], 2, "Action needed: Anon Inference deposit expires in 2 days", "Withdraw now in Cloak Funds so unspent ETH isn't claimed after expiry."),
            (notificationIDs[3], 1, "URGENT: Anon Inference deposit expires in 24 hours", "Final reminder — withdraw your unspent ETH in Cloak Funds before \(formatted) so the operator cannot claim it."),
        ])
    }

    public static func veniceKeyReminders(for expiration: Date?, now: Date) -> [ExpiryReminder] {
        guard let expiration, expiration > now else { return [] }
        let formatted = expiration.formatted(date: .abbreviated, time: .omitted)
        return buildReminders(for: expiration, now: now, schedule: [
            (veniceKeyExpiryIDs[0], 7, "Venice API key expires in 7 days", "Rotate your Venice Inference key at venice.ai/settings/api and save it in Cloak Funds before \(formatted)."),
            (veniceKeyExpiryIDs[1], 1, "Venice API key expires tomorrow", "Replace your Venice Inference key in Cloak Funds before \(formatted) so DIEM daily credits keep working."),
        ])
    }

    private static func buildReminders(
        for target: Date,
        now: Date,
        schedule: [(id: String, daysBefore: Int, title: String, body: String)]
    ) -> [ExpiryReminder] {
        schedule.compactMap { item in
            let fireAt = target.addingTimeInterval(-TimeInterval(item.daysBefore) * 86_400)
            return fireAt > now ? ExpiryReminder(id: item.id, daysBefore: item.daysBefore, fireAt: fireAt, title: item.title, body: item.body) : nil
        }
    }

    public func handle(_ snapshot: Snapshot) {
        parts.syncNotifications(Self.reminders(for: snapshot.expiry, now: parts.now()))
        scheduleAutoWithdraw(snapshot)
    }

    public func cancelPendingAutoWithdraw() { autoWithdrawTask?.cancel(); autoWithdrawTask = nil; autoWithdrawTaskID = nil; scheduledKey = nil }
    public func waitForAutoWithdraw() async { await autoWithdrawTask?.value }

    public static func defaultFormatWei(_ wei: String) -> String? {
        guard let parsed = Decimal(string: wei, locale: Locale(identifier: "en_US_POSIX")) else { return nil }
        let eth = Decimal(sign: .plus, exponent: -18, significand: parsed)
        return "\(eth.formatted(.number.precision(.fractionLength(0...6)))) ETH"
    }

    private func scheduleAutoWithdraw(_ snapshot: Snapshot) {
        if isExecutingAutoWithdraw { return }
        guard snapshot.autoWithdraw, let expiry = snapshot.expiry, snapshot.state == .ready, attemptedExpiry != expiry else {
            cancelPendingAutoWithdraw(); return
        }
        if autoWithdrawTask != nil, let key = scheduledKey,
           key.expiry == expiry, key.paused == snapshot.paused, key.fundingBalanceWei == snapshot.fundingBalanceWei
        { return }

        var initialRetryDelay: TimeInterval = 0
        if deferredExpiry == expiry, let lastDefer = deferredAt {
            if snapshot.fundingBalanceWei != nil && snapshot.fundingBalanceWei != deferredBalanceWei {
                deferredExpiry = nil; deferredAt = nil; deferredBalanceWei = nil
            } else {
                let elapsed = parts.now().timeIntervalSince(lastDefer)
                if elapsed < Self.deferralRetryCooldown { initialRetryDelay = Self.deferralRetryCooldown - elapsed }
            }
        }

        cancelPendingAutoWithdraw()
        let taskID = UUID()
        autoWithdrawTaskID = taskID
        scheduledKey = (expiry, snapshot.paused, snapshot.fundingBalanceWei)
        let withdrawAt = expiry.addingTimeInterval(-Self.autoWithdrawLead)
        let capturedBalanceWei = snapshot.fundingBalanceWei
        autoWithdrawTask = Task { @MainActor [weak self] in
            guard let self else { return }
            defer {
                if self.autoWithdrawTaskID == taskID {
                    self.autoWithdrawTask = nil; self.autoWithdrawTaskID = nil; self.scheduledKey = nil
                }
            }
            if initialRetryDelay > 0 { guard await self.parts.sleep(initialRetryDelay), !Task.isCancelled else { return } }
            while self.parts.now() < withdrawAt {
                guard !Task.isCancelled else { return }
                let remaining = withdrawAt.timeIntervalSince(self.parts.now())
                guard remaining > 0 else { break }
                guard await self.parts.sleep(min(remaining, 3600)), !Task.isCancelled else { return }
            }
            await self.runAutoWithdrawLoop(expiry: expiry, capturedBalanceWei: capturedBalanceWei)
        }
    }

    private func runAutoWithdrawLoop(expiry: Date, capturedBalanceWei: String?) async {
        let pausedMsg = "Anon Inference withdrawals are paused by the operator. Check Cloak Funds before your deposit expires."
        func stillEligible() -> Bool { parts.autoWithdrawEnabled() && parts.payerState() == .ready && parts.depositExpires() == expiry }

        while !Task.isCancelled {
            guard stillEligible() else { return }
            if parts.withdrawBlock() == .paused {
                logger.notice("auto-withdraw deferred: vault paused by operator"); parts.notifyAttention(pausedMsg); return
            }
            if parts.isBusy() || parts.withdrawBlock() != nil {
                guard await parts.sleep(15), !Task.isCancelled else { return }; continue
            }
            let estimate = await parts.estimateWithdrawalFee()
            guard !Task.isCancelled, stillEligible() else { return }
            if parts.withdrawBlock() == .paused {
                logger.notice("auto-withdraw deferred after fee check: vault paused by operator"); parts.notifyAttention(pausedMsg); return
            }
            if parts.isBusy() || parts.withdrawBlock() != nil {
                guard await parts.sleep(15), !Task.isCancelled else { return }; continue
            }
            guard let estimate else {
                deferredExpiry = expiry; deferredAt = parts.now(); deferredBalanceWei = capturedBalanceWei
                logger.notice("auto-withdraw deferred before quoting: could not estimate live Ethereum gas fee (will retry)")
                if notifiedEstimateErrorExpiry != expiry {
                    notifiedEstimateErrorExpiry = expiry
                    parts.notifyAttention("Cloak couldn't check Ethereum gas fees for automatic Anon Inference withdrawal. Cloak will retry automatically, or open Funds to withdraw before expiry.")
                }
                return
            }
            if let shortfall = Decimal(string: estimate.shortfallWei, locale: Locale(identifier: "en_US_POSIX")), shortfall > 0 {
                deferredExpiry = expiry; deferredAt = parts.now(); deferredBalanceWei = capturedBalanceWei ?? estimate.balanceWei
                logger.notice("auto-withdraw deferred before quoting: wallet balance short of live gas reserve by \(estimate.shortfallWei, privacy: .public) wei (will retry if ETH lands)")
                if notifiedShortfallExpiry != expiry {
                    notifiedShortfallExpiry = expiry
                    let needed = parts.formatWei(estimate.shortfallWei) ?? "a small amount of ETH"
                    parts.notifyAttention("Add at least \(needed) more ETH for Ethereum gas in Cloak Funds; Cloak will retry automatic withdrawal once ETH arrives.")
                }
                return
            }
            deferredExpiry = nil; deferredAt = nil; deferredBalanceWei = nil
            isExecutingAutoWithdraw = true
            defer { isExecutingAutoWithdraw = false }
            logger.notice("auto-withdrawing zkAPI deposit approaching expiry")
            guard await parts.quoteWithdrawal() else {
                deferredExpiry = expiry; deferredAt = parts.now(); deferredBalanceWei = capturedBalanceWei ?? estimate.balanceWei
                parts.notifyAttention("Cloak couldn't prepare your automatic Anon Inference withdrawal. Cloak will retry automatically, or open Funds to withdraw before expiry.")
                return
            }
            if let block = parts.withdrawalConfirmBlock() {
                parts.cancelReview()
                deferredExpiry = expiry; deferredAt = parts.now(); deferredBalanceWei = capturedBalanceWei ?? estimate.balanceWei
                logger.notice("auto-withdraw blocked: \(String(describing: block), privacy: .public)")
                parts.notifyAttention("Add a small amount of ETH for Ethereum gas in Cloak Funds, then withdraw your expiring Anon Inference deposit.")
                return
            }
            let needsAttention = await parts.confirmWithdrawal()
            if needsAttention {
                deferredExpiry = expiry; deferredAt = parts.now(); deferredBalanceWei = capturedBalanceWei ?? estimate.balanceWei
                parts.notifyAttention("Automatic Anon Inference withdrawal needs your attention in Cloak Funds before the 30-day limit.")
            } else {
                attemptedExpiry = expiry
            }
            return
        }
    }
}
