// ShieldedWalletTunnel, ShieldedWalletTransport, ShieldedWalletClipboard,
// ShieldedEIP55, ShieldedWalletTransportPolicy, and ShieldedWalletProblem now
// live in CloakChat/ShieldedWalletPhase1Core.swift (gated by
// `#if CLOAK_SHIELDED_WALLET_DEV || DEBUG`) so `CloakTests` exercises the exact
// shipping tunnel, clipboard, EIP-55, and transport policy implementations
// while Prod Release (`-DDARKBLOOM`) strips 100% of Shielded Wallet symbols.
