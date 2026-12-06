import CloakChat
import Foundation
import Testing

@Suite("Shielded Wallet Phase 4B — USB-Only Hardware-Derived Custody & 2-Hop AI Activation")
struct ShieldedWalletHardwareCustodyTests {

    @Test("USB-only policy blocks Bluetooth/BLE, EOL Nano S, and unsafe Ledger/Trezor versions fail-closed")
    func usbPolicyBlocksUnsafeTransportsAndVersions() {
        // Bluetooth/BLE MUST be blocked even with safe firmware & app versions.
        let ble = ShieldedHardwarePolicy.evaluate(
            vendor: "ledger",
            model: "nano_x",
            transport: "bluetooth",
            firmwareVersion: "2.2.4",
            appVersion: "1.12.0"
        )
        #expect(!ble.isAllowed)
        #expect(ble.blockReason?.contains("Bluetooth") == true)

        // Ledger Ethereum app < 1.11.0 MUST be blocked fail-closed.
        let oldApp = ShieldedHardwarePolicy.evaluate(
            vendor: "ledger",
            model: "nano_x",
            transport: "usb_hid",
            firmwareVersion: "2.2.4",
            appVersion: "1.10.4"
        )
        #expect(!oldApp.isAllowed)
        #expect(oldApp.blockReason?.contains("1.11.0") == true)

        // EOL Ledger Nano S MUST be blocked fail-closed.
        let eol = ShieldedHardwarePolicy.evaluate(
            vendor: "ledger",
            model: "nano_s",
            transport: "usb_hid",
            firmwareVersion: "2.1.0",
            appVersion: "1.12.0"
        )
        #expect(!eol.isAllowed)
        #expect(eol.blockReason?.contains("end-of-life") == true)

        // Outdated Trezor Safe 3 firmware (< 2.7.0) MUST be blocked fail-closed.
        let oldTrezor = ShieldedHardwarePolicy.evaluate(
            vendor: "trezor",
            model: "trezor_safe_3",
            transport: "usb_hid",
            firmwareVersion: "2.6.9",
            appVersion: nil
        )
        #expect(!oldTrezor.isAllowed)

        // Safe USB Ledger Nano X and Trezor Safe 3 MUST pass.
        let safeLedger = ShieldedHardwarePolicy.evaluate(
            vendor: "ledger",
            model: "nano_x",
            transport: "usb_hid",
            firmwareVersion: "2.2.4",
            appVersion: "1.12.0"
        )
        #expect(safeLedger.isAllowed)

        let safeTrezor = ShieldedHardwarePolicy.evaluate(
            vendor: "trezor",
            model: "trezor_safe_3",
            transport: "usb_hid",
            firmwareVersion: "2.8.0",
            appVersion: nil
        )
        #expect(safeTrezor.isAllowed)
    }

    @Test("Ledger 64-byte USB HID APDU framing and Trezor wire framing round-trip cleanly")
    func hidFramersRoundTrip() {
        #expect(LedgerHIDFramer.getAppConfigurationAPDU == Data([0xE0, 0x06, 0x00, 0x00, 0x00]))
        let parsedVer = LedgerHIDFramer.parseAppConfigurationResponse(Data([0x01, 1, 12, 0, 0x90, 0x00]))
        #expect(parsedVer == HardwareSemVer(major: 1, minor: 12, patch: 0))

        let challenge = ShieldedHardwareDisclosure.challengeMessage(accountIndex: 0)
        let apdus = LedgerHIDFramer.signPersonalMessageAPDUs(accountIndex: 0, message: challenge)
        #expect(!apdus.isEmpty)
        let packets = LedgerHIDFramer.frameHIDPackets(apdu: apdus[0])
        #expect(packets.count >= 2)
        #expect(packets.allSatisfy { $0.count == 64 })
        #expect(LedgerHIDFramer.unframeHIDPackets(packets) == apdus[0])

        let trezorPackets = TrezorWireFramer.frameWireMessage(messageType: 0, payload: Data())
        #expect(trezorPackets.count == 1)
        #expect(trezorPackets[0].prefix(3) == Data([0x3F, 0x23, 0x23])) // "?##"
    }

    @Test("2-hop PrivateAIFundingQuote preserves 24-field golden vector when nil and binds field #25 when set")
    func twoHopAiQuoteDigestAndVerifier() {
        let fixedNow: Int64 = 1_760_000_000
        let baseline = PrivateAIFundingQuote(
            quoteId: "golden-ai-1",
            target: .veniceBaseUsdc,
            sourceChainId: .ethereum,
            destinationChainId: .base,
            sourceTokenSymbol: "USDC",
            sourceTokenAddress: "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48",
            sourceAmountDecimal: "25",
            destinationTokenSymbol: "USDC",
            freshEphemeralAddress: "0xfB6916095ca1df60bB79Ce92cE3Ea74c37c5d359",
            destinationDepositAddress: nil,
            addressIndex: 0,
            isolatedTorCircuitId: "cloak-ai-golden-01",
            routeSummary: "Shielded USDC -> Across -> fresh one-time USDC ephemeral address (index #0)",
            estimatedAiCreditsUsd: "24.875",
            minReceivedDecimal: "24.750625",
            feeDecimal: "0.125",
            chainlinkReferenceRateDecimal: "1",
            chainlinkOracle: ChainlinkOracleReference(
                feedAddress: "0x8fFfFfd4AfB6115b954Bd326cbe7B4BA576818f6",
                pairLabel: "USDC/USD",
                referenceRateDecimal: "1",
                updatedAtUnix: fixedNow - 30,
                heartbeatSeconds: 3_600,
                roundId: "18446744073709561299"
            ),
            expiresAtUnix: fixedNow + 180,
            privacyGuarantees: [],
            residualRisks: []
        )
        #expect(
            baseline.computeCanonicalSha256()
                == "0ec9b700b762be7a3e780dac85084b9d1575c2bcc26c16182a4c19c2c7c1fe5e"
        )

        let escrow = "0x000000000000000000000000000000000000a101"
        let twoHop = PrivateAIFundingQuote(
            quoteId: baseline.quoteId,
            target: baseline.target,
            sourceChainId: baseline.sourceChainId,
            destinationChainId: baseline.destinationChainId,
            sourceTokenSymbol: baseline.sourceTokenSymbol,
            sourceTokenAddress: baseline.sourceTokenAddress,
            sourceAmountDecimal: baseline.sourceAmountDecimal,
            destinationTokenSymbol: baseline.destinationTokenSymbol,
            freshEphemeralAddress: baseline.freshEphemeralAddress,
            destinationDepositAddress: escrow,
            addressIndex: baseline.addressIndex,
            isolatedTorCircuitId: baseline.isolatedTorCircuitId,
            routeSummary: baseline.routeSummary,
            estimatedAiCreditsUsd: baseline.estimatedAiCreditsUsd,
            minReceivedDecimal: baseline.minReceivedDecimal,
            feeDecimal: baseline.feeDecimal,
            chainlinkReferenceRateDecimal: baseline.chainlinkReferenceRateDecimal,
            chainlinkOracle: baseline.chainlinkOracle,
            expiresAtUnix: baseline.expiresAtUnix,
            privacyGuarantees: [],
            residualRisks: []
        )
        #expect(twoHop.computeCanonicalSha256() != baseline.computeCanonicalSha256())

        let mainEOA = "0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed"
        let req = PrivateAIFundingQuoteRequest(
            target: .veniceBaseUsdc,
            sourceChainId: .ethereum,
            sourceTokenSymbol: "USDC",
            sourceTokenAddress: "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48",
            sourceAmountDecimal: "25",
            maxSlippageBps: 50,
            requireIsolatedTorCircuit: true,
            destinationDepositAddress: escrow
        )
        let ok = PrivateAIFundingVerifier.verify(
            quote: twoHop,
            against: req,
            securityProfile: .privateCloud,
            knownPublicEOAs: [mainEOA],
            nowUnix: fixedNow
        )
        #expect(ok.isApproved)

        // Destination equal to main public EOA MUST fail closed!
        let linked = PrivateAIFundingQuote(
            quoteId: baseline.quoteId,
            target: baseline.target,
            sourceChainId: baseline.sourceChainId,
            destinationChainId: baseline.destinationChainId,
            sourceTokenSymbol: baseline.sourceTokenSymbol,
            sourceTokenAddress: baseline.sourceTokenAddress,
            sourceAmountDecimal: baseline.sourceAmountDecimal,
            destinationTokenSymbol: baseline.destinationTokenSymbol,
            freshEphemeralAddress: baseline.freshEphemeralAddress,
            destinationDepositAddress: mainEOA,
            addressIndex: baseline.addressIndex,
            isolatedTorCircuitId: baseline.isolatedTorCircuitId,
            routeSummary: baseline.routeSummary,
            estimatedAiCreditsUsd: baseline.estimatedAiCreditsUsd,
            minReceivedDecimal: baseline.minReceivedDecimal,
            feeDecimal: baseline.feeDecimal,
            chainlinkReferenceRateDecimal: baseline.chainlinkReferenceRateDecimal,
            chainlinkOracle: baseline.chainlinkOracle,
            expiresAtUnix: baseline.expiresAtUnix,
            privacyGuarantees: [],
            residualRisks: []
        )
        let blocked = PrivateAIFundingVerifier.verify(
            quote: linked,
            against: req,
            securityProfile: .privateCloud,
            knownPublicEOAs: [mainEOA],
            nowUnix: fixedNow
        )
        #expect(!blocked.isApproved)
    }

    @Test("Live Rust cloak-wallet subprocess hardwareDevices RPC decodes cleanly in Swift")
    func liveRustHardwareDevicesRoundTrip() throws {
        guard let binary = locateCompiledWalletBinary() else { return }
        let proc = Process()
        proc.executableURL = binary
        let stdinPipe = Pipe()
        let stdoutPipe = Pipe()
        proc.standardInput = stdinPipe
        proc.standardOutput = stdoutPipe
        proc.standardError = FileHandle.nullDevice
        try proc.run()

        try stdinPipe.fileHandleForWriting.write(contentsOf: Data("{\"op\":\"hardwareDevices\",\"accountIndex\":0}\n".utf8))
        try stdinPipe.fileHandleForWriting.close()
        proc.waitUntilExit()
        #expect(proc.terminationStatus == 0)

        let rawOut = stdoutPipe.fileHandleForReading.readDataToEndOfFile()
        let line = try #require(String(decoding: rawOut, as: UTF8.self).split(separator: "\n").first)
        let obj = try #require(try JSONSerialization.jsonObject(with: Data(line.utf8)) as? [String: Any])
        let okData = try JSONSerialization.data(withJSONObject: try #require(obj["ok"]))
        let resp = try HardwareDevicesResponse.decodeRPC(okData)
        #expect(resp.usbOnly == true)
        #expect(resp.bluetoothBlocked == true)
        #expect(resp.custodyModel == ShieldedHardwareDisclosure.custodyModel)
        #expect(resp.challengeMessage == ShieldedHardwareDisclosure.challengeMessage(accountIndex: 0))
        #expect(resp.minimumVersions.ledgerEthereumApp == ShieldedHardwarePolicy.minLedgerEthereumApp.description)
    }

    private func locateCompiledWalletBinary() -> URL? {
        let envTarget = ProcessInfo.processInfo.environment["CARGO_TARGET_DIR"]
        var candidates: [String] = []
        if let envTarget {
            candidates.append("\(envTarget)/release/cloak-wallet")
        }
        let home = FileManager.default.homeDirectoryForCurrentUser.path
        candidates.append("\(home)/.cache/cloak-wallet-target/release/cloak-wallet")
        for path in candidates where FileManager.default.isExecutableFile(atPath: path) {
            return URL(fileURLWithPath: path)
        }
        return nil
    }
}
