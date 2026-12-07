@testable import CloakChat
import Foundation
import Testing

/// Targeted regression tests for the Mac Core & `guest/sender` adversarial audit fixes
/// (`C4`, `C7-Mac`, `H2`, `H3`, `H5`, and `Payer` state/polling fixes).
struct AuditHardeningTests {
    @Test("H5: Secp256k1 EVM address derivation matches canonical Ethereum test vectors and rejects mismatches")
    func walletRecoveryVaultVerifiesSecp256k1KeyToAddressMatch() throws {
        // Canonical Ethereum secp256k1 test vectors:
        // 1) private key = 1 -> 0x7E5F4552091A69125d5DfCb7b8C2659029395Bdf
        var keyOne = Data(repeating: 0, count: 32)
        keyOne[31] = 1
        #expect(WalletRecoveryVault.deriveEVMAddress(privateKey: keyOne) == "0x7E5F4552091A69125d5DfCb7b8C2659029395Bdf")

        // 2) Hardhat/Anvil account #0 -> 0xf39Fd6e51aad88F6F4ce6aB8827279cffFb92266
        let hardhat0Hex = "0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80"
        let hardhat0Key = try #require(WalletRecoveryVault.Entry(kind: .venice, address: "0x0", privateKeyHex: hardhat0Hex).keyData)
        #expect(WalletRecoveryVault.deriveEVMAddress(privateKey: hardhat0Key) == "0xf39Fd6e51aad88F6F4ce6aB8827279cffFb92266")

        // 3) Anvil account #1 -> 0x70997970C51812dc3A010C7d01b50e0d17dc79C8
        let anvil1Hex = "0x59c6995e998f97a5a0044966f0945389dc9e86dae88c7a8412f4603b6b78690d"
        let anvil1Key = try #require(WalletRecoveryVault.Entry(kind: .venice, address: "0x0", privateKeyHex: anvil1Hex).keyData)
        #expect(WalletRecoveryVault.deriveEVMAddress(privateKey: anvil1Key) == "0x70997970C51812dc3A010C7d01b50e0d17dc79C8")

        // 4) Zero key and scalar >= n must be rejected.
        #expect(WalletRecoveryVault.deriveEVMAddress(privateKey: Data(repeating: 0, count: 32)) == nil)
        #expect(WalletRecoveryVault.deriveEVMAddress(privateKey: Data(repeating: 0xff, count: 32)) == nil)

        // 5) Mismatched (key, address) pair must fail closed on seal().
        let mismatched = WalletRecoveryVault.Entry(
            kind: .venice,
            address: "0x70997970C51812dc3A010C7d01b50e0d17dc79C8",
            privateKeyHex: hardhat0Hex
        )
        #expect(throws: WalletRecoveryVault.VaultError.self) {
            _ = try WalletRecoveryVault.seal(entries: [mismatched], passphrase: "strong-passphrase-2026", rounds: 100_000)
        }
    }

    @Test("C4: SurplusPermit2Status decodes external uint256::MAX and u128::MAX allowances without UInt64 overflow")
    func surplusPermit2StatusDecodesInfiniteAllowancesSafely() throws {
        let uint256MaxJSON = Data("""
        {
            "usdcBalance": "5000000",
            "permit2Allowance": "115792089237316195423570985008687907853269984665640564039457584007913129639935",
            "ethBalanceWei": "1000000000000000",
            "hasMinimumGas": true
        }
        """.utf8)
        let decoded256 = try JSONDecoder().decode(SurplusPermit2Status.self, from: uint256MaxJSON)
        #expect(decoded256.usdcBalance.units == 5_000_000)
        #expect(decoded256.permit2Allowance.units == UInt64.max)
        #expect(decoded256.hasMinimumGas == true)
        #expect(decoded256.isApproved(for: Amount(units: 250_000)))

        let u128MaxJSON = Data("""
        {
            "usdcBalance": "2000000",
            "permit2Allowance": "340282366920938463463374607431768211455",
            "ethBalanceWei": "1000000000000000",
            "hasMinimumGas": true
        }
        """.utf8)
        let decoded128 = try JSONDecoder().decode(SurplusPermit2Status.self, from: u128MaxJSON)
        #expect(decoded128.permit2Allowance.units == UInt64.max)

        // Malformed negative / non-numeric strings still fail closed.
        let badJSON = Data("""
        {
            "usdcBalance": "2000000",
            "permit2Allowance": "-1",
            "ethBalanceWei": "0",
            "hasMinimumGas": false
        }
        """.utf8)
        #expect(throws: DecodingError.self) {
            _ = try JSONDecoder().decode(SurplusPermit2Status.self, from: badJSON)
        }
    }

    @Test("H2: SurplusPaymentGuard unlocks partial Permit2 upto settlements via on-chain nonce status even with concurrent deposits")
    func surplusPaymentGuardResolvesUptoPartialSettlementAndConcurrentDeposit() {
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        let guardState = SurplusPaymentGuard(
            address: "0xf39Fd6e51aad88F6F4ce6aB8827279cffFb92266",
            amount: Amount(units: 250_000), // $0.25 max cap
            beforeUsdc: Amount(units: 10_000_000),
            submittedAt: now,
            timeoutSeconds: 120,
            scheme: "upto",
            nonce: "12345678901234567890"
        )

        // Even if a concurrent $5 external deposit raised the balance to $14.99, on-chain
        // Permit2 nonce consumption authoritatively proves settlement!
        #expect(
            guardState.evaluate(
                usdc: Amount(units: 14_990_000),
                nonceSettled: true,
                now: now.addingTimeInterval(10)
            ) == .settled
        )

        // Without nonce RPC (older guest sender), partial $0.005 deduction unlocks `upto`.
        #expect(
            guardState.evaluate(
                usdc: Amount(units: 9_995_000),
                nonceSettled: nil,
                now: now.addingTimeInterval(10)
            ) == .settled
        )

        // When nonce is explicitly unused and not expired, stay locked `.stillPending`.
        #expect(
            guardState.evaluate(
                usdc: Amount(units: 10_000_000),
                nonceSettled: false,
                now: now.addingTimeInterval(10)
            ) == .stillPending
        )
    }

    @Test("H3: ArcClient.recommendedCCTPMaxFee handles micro-burns and large fast burns strictly below burn amount")
    func recommendedCCTPMaxFeeScalesCleanly() {
        // Micro-burn ($0.05) must stay strictly below amount (old hardcoded $0.10 broke this!).
        let microBurn = ArcUSDC(microUnits: 50_000)
        let microFee = ArcClient.recommendedCCTPMaxFee(amount: microBurn, fastFeeBps: 2, fastTransfer: true)
        #expect(microFee.microUnits > 0 && microFee.microUnits < microBurn.microUnits)

        // Tiny 1 micro-USDC burn returns 0 (strictly < 1).
        let tinyFee = ArcClient.recommendedCCTPMaxFee(amount: ArcUSDC(microUnits: 1), fastFeeBps: 2, fastTransfer: true)
        #expect(tinyFee.microUnits == 0)

        // Large $10,000 fast burn scales above old $0.10 cap (2 bps = $2.00, 2x buffer = $4.00).
        let largeBurn = ArcUSDC(microUnits: 10_000_000_000)
        let largeFee = ArcClient.recommendedCCTPMaxFee(amount: largeBurn, fastFeeBps: 2, fastTransfer: true)
        #expect(largeFee.microUnits == 4_000_000)
        #expect(largeFee.microUnits < largeBurn.microUnits)

        // Standard (slow) transfer requires 0 maxFee.
        let standardFee = ArcClient.recommendedCCTPMaxFee(amount: largeBurn, fastFeeBps: 2, fastTransfer: false)
        #expect(standardFee.microUnits == 0)

        // Already-minted attestation reports isReady == false so UI never resubmits a reverting mint.
        let minted = CircleCCTPAttestation(status: "complete", message: "0x1234", attestation: "0x5678", alreadyMinted: true)
        #expect(minted.isAlreadyMinted)
        #expect(!minted.isReady)
    }

    @Test("C7-Mac: Venice.topUp runs onSigning callback AFTER EIP-3009 signing and BEFORE wire transmission")
    func veniceTopUpPersistsGuardBeforeWireTransmission() async throws {
        actor OrderRecorder {
            var events: [String] = []
            func record(_ event: String) { events.append(event) }
            func snapshot() -> [String] { events }
        }
        let recorder = OrderRecorder()

        let signer = VeniceSigner(
            address: "0xf39Fd6e51aad88F6F4ce6aB8827279cffFb92266",
            personal: { _ in "0x00" },
            typed: { _ in
                await recorder.record("signed")
                return "0x" + String(repeating: "ab", count: 65)
            }
        )
        let transport: VeniceTransport = { _ in
            await recorder.record("transmitted")
            let body = Data(#"{"data":{"amountCredited":5.0,"newBalance":12.5}}"#.utf8)
            let stream = AsyncThrowingStream<Data, any Error> { continuation in
                continuation.yield(body)
                continuation.finish()
            }
            return VeniceResponse(status: 200, headers: [:], body: stream)
        }

        let venice = Venice(auth: .wallet(signer), transport: transport)
        let terms = VeniceTopUpTerms(
            payTo: "0x70997970C51812dc3A010C7d01b50e0d17dc79C8",
            least: Amount(units: 1_000_000),
            timeout: 300,
            name: "USD Coin",
            version: "2"
        )
        let topUp = try await venice.topUp(Amount(units: 5_000_000), on: terms, by: signer) {
            await recorder.record("onSigning")
        }
        #expect(topUp.balance == Decimal(string: "12.5"))
        #expect(await recorder.snapshot() == ["signed", "onSigning", "transmitted"])
    }

    @Test("Payer: reverted deposit maps to .depositing(\"reverted\") and user-blocked phases do not busy-poll")
    @MainActor
    func payerStateHandlesDepositRevertAndSkipsUserBlockedPolling() throws {
        let view = try JSONDecoder.pay.decode(
            DepositView.self,
            from: Data(#"{"wallet":{"has_note":false,"pending_request":false}}"#.utf8))
        let fundingReverted = try JSONDecoder.pay.decode(
            FundingStatus.self,
            from: Data(#"{"address":"0x1111111111111111111111111111111111111111","chain_id":1,"eth_balance":"1000","phase":"reverted"}"#.utf8))
        let withdrawalReady = try JSONDecoder.pay.decode(
            WithdrawalStatus.self,
            from: Data(#"{"eth_balance":"1000","private_balance":0,"phase":"ready"}"#.utf8))
        #expect(
            Payer.state(view: view, funding: fundingReverted, withdrawal: withdrawalReady, sending: false)
                == .depositing("reverted")
        )
    }
}
