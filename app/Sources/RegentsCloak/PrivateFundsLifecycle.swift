import AppKit
import CloakChat
import CloakControl
import Foundation

enum PrivateFundsRail: String, CaseIterable, Identifiable, Sendable {
    case overview = "Overview"
    case privacyPools = "Privacy Pools v2"
    case railgun = "RAILGUN"
    case zcash = "Zcash (ZEC)"
    case pqaiEthereum = "PQAI Ethereum"
    case aztec = "Aztec"
    case tacit = "Tacit"
    case seal = "SEAL (Sepolia)"
    case zama = "Zama"
    case monerium = "Monerium"
    case gnosisVpn = "Gnosis VPN"

    static let defaultRail: Self = .overview
    var id: Self { self }

    var usesEvmWallet: Bool {
        self == .privacyPools || self == .railgun
    }

    var adapterID: String? {
        switch self {
        case .overview: nil
        case .privacyPools, .railgun: "evm"
        case .zcash: "zcash"
        case .pqaiEthereum: "pqai"
        case .aztec: "aztec"
        case .tacit: "tacit"
        case .seal: "seal"
        case .zama: "zama"
        case .monerium: "monerium"
        case .gnosisVpn: "gnosisVpn"
        }
    }

    var pinKey: String {
        switch self {
        case .overview: "private.overview"
        case .privacyPools: "private.privacyPools"
        case .railgun: "private.railgun"
        case .zcash: "private.zcash"
        case .pqaiEthereum: "private.pqai"
        case .aztec: "private.aztec"
        case .tacit: "private.tacit"
        case .seal: "private.seal"
        case .zama: "private.zama"
        case .monerium: "private.monerium"
        case .gnosisVpn: "private.gnosisVpn"
        }
    }
}

/// App-level singleton for `PrivateFundsTeardownCoordinator` with EVM & Zcash default adapters.
enum PrivateFundsLifecycle {
    @MainActor static let shared: PrivateFundsTeardownCoordinator = {
        let coordinator = PrivateFundsTeardownCoordinator()
        coordinator.registerAdapter(.init(
            id: "evm",
            deactivate: { reason in
                guard let wallet = ShieldedWallet.ifInitialized else { return }
                let locked = reason.locksWalletsHard
                    || AppSettings.standard.effectiveSecurityProfile == .localOnly
                if locked {
                    wallet.forceTeardown(reason: reason.lockMessage)
                }
                wallet.setPaneVisible(false)
            },
            profileChanged: { reason in
                guard let wallet = ShieldedWallet.ifInitialized else { return }
                if reason.locksWalletsHard || AppSettings.standard.effectiveSecurityProfile == .localOnly {
                    wallet.forceTeardown(reason: reason.lockMessage)
                } else {
                    wallet.securityProfileChanged()
                }
            },
            stopForQuit: {
                ShieldedWallet.ifInitialized?.stopForQuit()
            }
        ))
        coordinator.registerAdapter(.init(
            id: "zcash",
            deactivate: { _ in
                ZcashWallet.ifInitialized?.lock()
            },
            profileChanged: { _ in
                ZcashWallet.ifInitialized?.securityProfileChanged()
            },
            stopForQuit: {
                ZcashWallet.ifInitialized?.stopForQuit()
            }
        ))
        coordinator.registerAdapter(.init(
            id: "pqai",
            deactivate: { reason in
                PqaiEthereumSession.ifInitialized?.deactivate(reason: reason)
            },
            profileChanged: { reason in
                PqaiEthereumSession.ifInitialized?.profileChanged(reason: reason)
            },
            stopForQuit: {
                PqaiEthereumSession.ifInitialized?.stopForQuit()
            }
        ))
        coordinator.registerAdapter(.init(
            id: "aztec",
            deactivate: { _ in
                AztecWallet.ifInitialized?.lock()
            },
            profileChanged: { _ in
                AztecWallet.ifInitialized?.securityProfileChanged()
            },
            stopForQuit: {
                AztecWallet.ifInitialized?.stopForQuit()
            }
        ))
        coordinator.registerAdapter(.init(
            id: "zama",
            deactivate: { _ in
                ZamaWallet.ifInitialized?.lock()
            },
            profileChanged: { _ in
                ZamaWallet.ifInitialized?.securityProfileChanged()
            },
            stopForQuit: {
                ZamaWallet.ifInitialized?.stopForQuit()
            }
        ))
        coordinator.registerAdapter(.init(
            id: "seal",
            deactivate: { _ in
                SealSession.ifInitialized?.teardownVolatileState()
            },
            profileChanged: { _ in
                guard let session = SealSession.ifInitialized, !session.networkPosture.isAllowed else { return }
                session.teardownVolatileState()
            },
            stopForQuit: {
                SealSession.ifInitialized?.teardownVolatileState()
            }
        ))
        coordinator.registerAdapter(.init(
            id: "monerium",
            deactivate: { reason in
                guard let store = MoneriumStore.ifInitialized else { return }
                store.setVisible(false)
                if reason.locksWalletsHard
                    || AppSettings.standard.effectiveSecurityProfile == .localOnly
                    || AppSettings.standard.offlineSessionEnforced {
                    store.forceTeardown(reason: reason.lockMessage)
                }
            },
            profileChanged: { _ in
                MoneriumStore.ifInitialized?.securityProfileChanged()
            },
            stopForQuit: {
                MoneriumStore.ifInitialized?.stopForQuit()
            }
        ))
        coordinator.registerAdapter(.init(
            id: "gnosisVpn",
            deactivate: { reason in
                if let session = GnosisVpnSession.ifInitialized {
                    session.deactivate(reason: reason)
                } else {
                    GnosisVpnSession.teardownDetachedIfNeeded(reason: reason)
                }
            },
            profileChanged: { reason in
                if let session = GnosisVpnSession.ifInitialized {
                    session.profileChanged(reason: reason)
                } else {
                    GnosisVpnSession.teardownDetachedIfNeeded(reason: reason)
                }
            },
            stopForQuit: {
                if let session = GnosisVpnSession.ifInitialized {
                    session.stopForQuit()
                } else {
                    GnosisVpnSession.teardownDetachedIfNeeded(reason: .appQuit)
                }
            }
        ))
        return coordinator
    }()
}

extension PrivateFundsTeardownCoordinator {
    private var currentBlockedReason: PrivateFundsTeardownReason? {
        if AppSettings.standard.offlineSessionEnforced {
            return .offlineEnforced
        }
        if AppSettings.standard.effectiveSecurityProfile == .localOnly {
            return .localOnlyProfile
        }
        return nil
    }

    func handleSphereChange(
        sphere: CloakSphere,
        activeRail: PrivateFundsRail,
        termsAccepted: Bool
    ) {
        guard sphere == .privateFunds else {
            if surfaceState != .inactive {
                deactivateAll(reason: .sphereChanged)
            }
            return
        }
        let entered = enterSurface(
            railID: activeRail.adapterID,
            termsAccepted: termsAccepted,
            blockedReason: currentBlockedReason
        )
        if entered, activeRail.usesEvmWallet {
            ShieldedWallet.shared.setPaneVisible(true)
        }
    }

    func handleRailPickerChange(to rail: PrivateFundsRail, termsAccepted: Bool) {
        let selected = selectRail(
            rail.adapterID,
            termsAccepted: termsAccepted,
            blockedReason: currentBlockedReason
        )
        if selected, rail.usesEvmWallet {
            ShieldedWallet.shared.setPaneVisible(true)
        }
    }

    func handleSecurityOrProfileChange(
        reason: PrivateFundsTeardownReason,
        resetSelection: (() -> Void)? = nil
    ) {
        let blocked = currentBlockedReason
        handleSecurityOrProfileChange(
            reason: blocked ?? reason,
            lockedOut: blocked != nil,
            resetSelection: resetSelection
        )
        if blocked == nil,
           !NSApp.isHidden,
           let app = AppDelegate.current,
           app.mainSelection.sphere == .privateFunds,
           app.mainWindow.isVisible {
            handleSphereChange(
                sphere: .privateFunds,
                activeRail: app.mainSelection.privateRail,
                termsAccepted: AppSettings.standard.anonFundsTermsAccepted
            )
        }
    }
}
