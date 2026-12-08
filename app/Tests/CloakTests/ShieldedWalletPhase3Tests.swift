import CloakChat
import Foundation
import Testing

@Suite("Shielded Wallet Phase 3A — Multi-Chain, Private Swaps & 1-Click Private AI Fund")
struct ShieldedWalletPhase3Tests {
    private static let nowUnix: Int64 = 1_765_100_000
    private static let usdcMainnet = ShieldedWalletPhase3PreviewSource.mainnetUsdcAddress, usdcBase = ShieldedWalletPhase3PreviewSource.baseUsdcAddress
    private static let ethUsdFeed = ShieldedWalletPhase3PreviewSource.chainlinkEthUsdFeed, usdcUsdFeed = ShieldedWalletPhase3PreviewSource.chainlinkUsdcUsdFeed
    private static let cowRouter = ShieldedWalletPhase3PreviewSource.cowVaultRelayer
    private static let ephemeralZkApi = ShieldedWalletPhase3PreviewSource.sampleEphemeralZkApi, ephemeralVenice = ShieldedWalletPhase3PreviewSource.sampleEphemeralVenice, ephemeralBoundless = ShieldedWalletPhase3PreviewSource.sampleEphemeralBoundless

    @Test("Keccak-256 matches Ethereum empty-input vector and official EIP-55 test vectors")
    func keccak256AndOfficialEIP55Vectors() {
        #expect(EthereumKeccak256.hashHex("") == "c5d2460186f7233c927e7db2dcc703c0e500b653ca82273b7bfad8045d85a470")
        let validMixedCase = [
            "0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed", "0xfB6916095ca1df60bB79Ce92cE3Ea74c37c5d359",
            "0xdbF03B407c01E7cD3CBea99509d93f8DDDC8C6FB", "0xD1220A0cf47c7B9Be7A2E6BA89F429762e7b9aDb",
            Self.usdcMainnet, Self.usdcBase, Self.ethUsdFeed, Self.usdcUsdFeed, Self.cowRouter,
        ]
        for addr in validMixedCase {
            #expect(EthereumAddressValidator.isValidAddress(addr), "Expected valid EIP-55 for \(addr)")
            #expect(EthereumAddressValidator.checksummed(addr.lowercased()) == addr)
        }
        #expect(EthereumAddressValidator.isValidAddress("0x5aaeb6053f3e94c9b9a09f33669435e7ef1beaed"))
        #expect(EthereumAddressValidator.isValidAddress("0x5AAEB6053F3E94C9B9A09F33669435E7EF1BEAED"))
        #expect(!EthereumAddressValidator.isValidAddress("0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAeD"))
        #expect(!EthereumAddressValidator.isValidAddress("0xfb6916095ca1df60bB79Ce92cE3Ea74c37c5d359"))
        #expect(!EthereumAddressValidator.isValidAddress(EthereumAddressValidator.zeroAddress))
        #expect(EthereumAddressValidator.isValidAddress(EthereumAddressValidator.zeroAddress, allowZero: true))
        #expect(!EthereumAddressValidator.isValidAddress("0x1234"))
        #expect(!EthereumAddressValidator.isValidAddress("5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed"))
    }

    private static func makeValidSwapPair(
        quoteId: String = "swap-q-1", rail: ShieldedBridgeRail = .across, dest: ShieldedChainId = .base, buySymbol: String = "USDC",
        buyAddr: String? = usdcBase, expectedBuy: String = "997.5", minBuy: String = "992.6", slippageBps: Int = 50,
        oracleUpdatedAt: Int64 = nowUnix - 60, router: String? = cowRouter, hash: String? = nil
    ) -> (PrivateSwapQuoteRequest, PrivateSwapQuote) {
        let req = PrivateSwapQuoteRequest(sourceChainId: .ethereum, destinationChainId: .base, sellTokenSymbol: "USDC", sellTokenAddress: usdcMainnet, buyTokenSymbol: "USDC", buyTokenAddress: usdcBase, sellAmountDecimal: "1000", maxSlippageBps: 50, preferredRail: .across)
        let quote = PrivateSwapQuote(
            quoteId: quoteId, rail: rail, sourceChainId: .ethereum, destinationChainId: dest, sellTokenSymbol: "USDC", sellTokenAddress: usdcMainnet, buyTokenSymbol: buySymbol, buyTokenAddress: buyAddr,
            sellAmountDecimal: "1000", expectedBuyAmountDecimal: expectedBuy, minBuyAmountDecimal: minBuy, feeDecimal: "2.5", slippageBps: slippageBps, priceImpactBps: 25,
            chainlinkOracle: ChainlinkOracleReference(feedAddress: usdcUsdFeed, pairLabel: "USDC / USDC", referenceRateDecimal: "1", updatedAtUnix: oracleUpdatedAt, heartbeatSeconds: 3600, roundId: "1001"),
            isolatedTorCircuitId: "tor-circuit-swap-01", routerAddress: router, expiresAtUnix: nowUnix + 180, exactQuoteSha256: hash
        )
        return (req, quote)
    }

    @Test("Valid private swap quote passes all checks and atomic single-use ledger blocks replay")
    func validSwapQuotePassesAndBlocksReplay() async {
        let (request, quote) = Self.makeValidSwapPair(), ledger = ConsumedSwapQuoteLedger()
        let first = await ledger.verifyAndConsumeSwap(quote: quote, against: request, securityProfile: .privateCloud, nowUnix: Self.nowUnix)
        #expect(first.isApproved); #expect(first.reasons.isEmpty); #expect(first.verifiedQuoteSha256 == quote.exactQuoteSha256)
        let second = await ledger.verifyAndConsumeSwap(quote: quote, against: request, securityProfile: .privateCloud, nowUnix: Self.nowUnix)
        #expect(!second.isApproved); #expect(second.reasons.contains(.quoteAlreadyConsumed(exactQuoteSha256: quote.exactQuoteSha256)))
    }

    @Test("Swap verifier fails closed on tampered buy token, destination chain, and mis-checksummed EIP-55 address")
    func swapRejectsTamperedTokenChainAndBadEIP55() {
        let (request, tampered) = Self.makeValidSwapPair(quoteId: "swap-tampered", dest: .arbitrum, buySymbol: "ETH", buyAddr: nil, router: "0xc92E8bdf79f0507f65a392b0ab4667716BFE0110")
        let result = PrivateSwapQuoteVerifier.verify(quote: tampered, against: request, securityProfile: .privateCloud, nowUnix: Self.nowUnix)
        #expect(!result.isApproved)
        #expect(result.reasons.contains(.destinationChainMismatch(expected: .base, actual: .arbitrum)))
        #expect(result.reasons.contains(.buyTokenMismatch(expected: "USDC", actual: "ETH")))
        #expect(result.reasons.contains { if case .invalidEIP55Address(field: "routerAddress", _) = $0 { return true }; return false })
    }

    @Test("Swap verifier fails closed on slippage overrun and minBuy below slippage floor")
    func swapRejectsSlippageOverrun() {
        let (request, badSlippage) = Self.makeValidSwapPair(quoteId: "swap-slippage", rail: .cow, minBuy: "980.0", slippageBps: 175, oracleUpdatedAt: Self.nowUnix - 30, router: nil)
        let result = PrivateSwapQuoteVerifier.verify(quote: badSlippage, against: request, securityProfile: .privateCloud, nowUnix: Self.nowUnix)
        #expect(!result.isApproved)
        #expect(result.reasons.contains(.slippageExceedsCeiling(actualBps: 175, ceilingBps: 50)))
        #expect(result.reasons.contains { if case .minBuyBelowSlippageFloor = $0 { return true }; return false })
    }

    @Test("Swap verifier fails closed on stale, future-skewed, and rate-divergent Chainlink oracle")
    func swapRejectsBadChainlinkOracle() {
        let (request, staleQuote) = Self.makeValidSwapPair(quoteId: "swap-stale-oracle", oracleUpdatedAt: Self.nowUnix - 4000, router: nil)
        let staleRes = PrivateSwapQuoteVerifier.verify(quote: staleQuote, against: request, nowUnix: Self.nowUnix)
        #expect(!staleRes.isApproved); #expect(staleRes.reasons.contains { if case .oracleStale = $0 { return true }; return false })

        let (_, futureQuote) = Self.makeValidSwapPair(quoteId: "swap-future-oracle", oracleUpdatedAt: Self.nowUnix + 600, router: nil)
        let futureRes = PrivateSwapQuoteVerifier.verify(quote: futureQuote, against: request, nowUnix: Self.nowUnix)
        #expect(!futureRes.isApproved); #expect(futureRes.reasons.contains { if case .oracleFutureSkew = $0 { return true }; return false })

        let (_, divergentQuote) = Self.makeValidSwapPair(quoteId: "swap-divergent-oracle", expectedBuy: "940", minBuy: "935.5", oracleUpdatedAt: Self.nowUnix - 30, router: nil)
        let divRes = PrivateSwapQuoteVerifier.verify(quote: divergentQuote, against: request, nowUnix: Self.nowUnix)
        #expect(!divRes.isApproved); #expect(divRes.reasons.contains { if case .oracleRateDivergence = $0 { return true }; return false })
    }

    @Test("Swap verifier fails closed on expired quote and tampered exactQuoteSha256")
    func swapRejectsExpiredAndHashTamperedQuotes() {
        let (request, validQuote) = Self.makeValidSwapPair()
        let expired = PrivateSwapQuoteVerifier.verify(quote: validQuote, against: request, nowUnix: validQuote.expiresAtUnix + 1)
        #expect(!expired.isApproved); #expect(expired.reasons.contains(.quoteExpired(expiresAtUnix: validQuote.expiresAtUnix, nowUnix: validQuote.expiresAtUnix + 1)))
        let (_, badHashQuote) = Self.makeValidSwapPair(hash: "0000000000000000000000000000000000000000000000000000000000000000")
        let badHashRes = PrivateSwapQuoteVerifier.verify(quote: badHashQuote, against: request, nowUnix: Self.nowUnix)
        #expect(!badHashRes.isApproved); #expect(badHashRes.reasons.contains(.quoteHashMismatch))
    }

    private static func makeValidAIFundPair(target: PrivateAIFundingTarget = .veniceBaseUsdc, ephemeral: String = ephemeralVenice, circuitId: String = "tor-circuit-aifund-01") -> (PrivateAIFundingQuoteRequest, PrivateAIFundingQuote) {
        let isZkApi = target == .zkapiEth
        let req = PrivateAIFundingQuoteRequest(target: target, sourceChainId: .ethereum, sourceTokenSymbol: isZkApi ? "ETH" : "USDC", sourceAmountDecimal: isZkApi ? "0.025" : "25", maxSlippageBps: 50, requireIsolatedTorCircuit: true)
        let quote = PrivateAIFundingQuote(
            quoteId: "aifund-q-1", target: target, sourceChainId: .ethereum, sourceTokenSymbol: isZkApi ? "ETH" : "USDC", sourceAmountDecimal: isZkApi ? "0.025" : "25",
            freshEphemeralAddress: ephemeral, addressIndex: 7, isolatedTorCircuitId: circuitId, routeSummary: "Ethereum RAILGUN → Fresh one-time funding address",
            estimatedAiCreditsUsd: isZkApi ? "62.00" : "24.85", minReceivedDecimal: isZkApi ? "0.0247" : "24.75", feeDecimal: isZkApi ? "0.0001" : "0.12", chainlinkReferenceRateDecimal: "1",
            chainlinkOracle: ChainlinkOracleReference(feedAddress: isZkApi ? ethUsdFeed : usdcUsdFeed, pairLabel: isZkApi ? "ETH / ETH" : "USDC / USD", referenceRateDecimal: "1", updatedAtUnix: nowUnix - 20, heartbeatSeconds: 3600),
            expiresAtUnix: nowUnix + 180, privacyGuarantees: ["Fresh one-time ephemeral address"], residualRisks: ["Destination amount visible on-chain"]
        )
        return (req, quote)
    }

    @Test("Private AI funding verifier hard-blocks reused ephemeral addresses and main-EOA collisions")
    func aiFundRejectsAddressReuseAndMainEOACollision() async {
        let (request, quote) = Self.makeValidAIFundPair(), mainEOA = Self.ephemeralVenice.lowercased()
        let eoaCollision = PrivateAIFundingVerifier.verify(quote: quote, against: request, securityProfile: .privateCloud, knownPublicEOAs: [mainEOA], nowUnix: Self.nowUnix)
        #expect(!eoaCollision.isApproved); #expect(eoaCollision.reasons.contains { if case .ephemeralAddressMatchesPublicEOA = $0 { return true }; return false })
        let reuseBlocked = PrivateAIFundingVerifier.verify(quote: quote, against: request, securityProfile: .privateCloud, previouslyUsedEphemeralAddresses: [Self.ephemeralVenice], nowUnix: Self.nowUnix)
        #expect(!reuseBlocked.isApproved); #expect(reuseBlocked.reasons.contains { if case .ephemeralAddressReused = $0 { return true }; return false })

        let ledger = ConsumedSwapQuoteLedger()
        #expect(await ledger.verifyAndConsumePrivateAIFunding(quote: quote, against: request, securityProfile: .privateCloud, nowUnix: Self.nowUnix).isApproved)
        let secondQuote = PrivateAIFundingQuote(
            quoteId: "aifund-q-2-same-addr", target: quote.target, sourceChainId: quote.sourceChainId, sourceTokenSymbol: quote.sourceTokenSymbol, sourceAmountDecimal: quote.sourceAmountDecimal,
            freshEphemeralAddress: quote.freshEphemeralAddress, addressIndex: 8, isolatedTorCircuitId: "tor-circuit-aifund-02", routeSummary: quote.routeSummary,
            estimatedAiCreditsUsd: quote.estimatedAiCreditsUsd, minReceivedDecimal: quote.minReceivedDecimal, feeDecimal: quote.feeDecimal,
            chainlinkReferenceRateDecimal: quote.chainlinkReferenceRateDecimal, chainlinkOracle: quote.chainlinkOracle, expiresAtUnix: Self.nowUnix + 240,
            privacyGuarantees: quote.privacyGuarantees, residualRisks: quote.residualRisks
        )
        let second = await ledger.verifyAndConsumePrivateAIFunding(quote: secondQuote, against: request, securityProfile: .privateCloud, nowUnix: Self.nowUnix)
        #expect(!second.isApproved); #expect(second.reasons.contains { if case .ephemeralAddressReused = $0 { return true }; return false })
    }

    @Test("Private AI funding verifier enforces LocalOnly block, AnonCloud rail gating, and isolated Tor circuit")
    func aiFundEnforcesSecurityProfilesAndTorCircuit() {
        let (zkReq, zkQuote) = Self.makeValidAIFundPair(target: .zkapiEth, ephemeral: Self.ephemeralZkApi)
        let (veniceReq, veniceQuote) = Self.makeValidAIFundPair(target: .veniceBaseUsdc, ephemeral: Self.ephemeralVenice)
        let localRes = PrivateAIFundingVerifier.verify(quote: zkQuote, against: zkReq, securityProfile: .localOnly, nowUnix: Self.nowUnix)
        #expect(!localRes.isApproved); #expect(localRes.reasons.contains(.profileBlocked(profile: .localOnly, target: .zkapiEth)))
        #expect(PrivateAIFundingVerifier.verify(quote: zkQuote, against: zkReq, securityProfile: .anonCloud, nowUnix: Self.nowUnix).isApproved)
        let (noTorReq, noTorQuote) = Self.makeValidAIFundPair(target: .zkapiEth, ephemeral: Self.ephemeralZkApi, circuitId: "")
        let anonNoTor = PrivateAIFundingVerifier.verify(quote: noTorQuote, against: noTorReq, securityProfile: .anonCloud, nowUnix: Self.nowUnix)
        #expect(!anonNoTor.isApproved); #expect(anonNoTor.reasons.contains(.missingIsolatedTorCircuit))
        let anonVeniceBlocked = PrivateAIFundingVerifier.verify(quote: veniceQuote, against: veniceReq, securityProfile: .anonCloud, nowUnix: Self.nowUnix)
        #expect(!anonVeniceBlocked.isApproved); #expect(anonVeniceBlocked.reasons.contains(.profileBlocked(profile: .anonCloud, target: .veniceBaseUsdc)))
    }

    @Test("Decodes supported_chains, private_swap_quote, and private_ai_fund_quote in camelCase and snake_case")
    func decodesPhase3RPCBothCasings() throws {
        let chainsSnake = #"{"chains":[{"chain_id":1,"name":"Ethereum","native_symbol":"ETH","is_testnet":false,"has_native_railgun_pool":true,"available_rails":["direct","cow","across","cctp"],"supported_tokens":["USDC","ETH"],"enabled":true},{"chain_id":"arc","name":"Arc","native_symbol":"USDC","is_testnet":false,"has_native_railgun_pool":false,"available_rails":["cctp","across"],"supported_tokens":["USDC"],"enabled":true}]}"#
        let decodedChains = try SupportedChainsResponse.decodeRPC(Data(chainsSnake.utf8))
        #expect(decodedChains.chains.count == 2); #expect(decodedChains.chains[0].chainId == .ethereum); #expect(decodedChains.chains[1].chainId == .arc)
        let (_, validSwap) = Self.makeValidSwapPair()
        let swapRoundTripped = try PrivateSwapQuote.decodeRPC(try validSwap.encodeRPC())
        #expect(swapRoundTripped == validSwap); #expect(swapRoundTripped.computeCanonicalSha256() == validSwap.exactQuoteSha256)
        let aiFundSnake = "{\"quote_id\":\"q-snake-1\",\"target\":\"boundless_tempo_usdce\",\"source_chain_id\":1,\"destination_chain_id\":4217,\"source_token_symbol\":\"USDC\",\"source_amount_decimal\":\"25\",\"destination_token_symbol\":\"USDC.e\",\"fresh_ephemeral_address\":\"\(Self.ephemeralBoundless)\",\"address_index\":3,\"isolated_tor_circuit_id\":\"tor-circuit-tempo-01\",\"route_summary\":\"Ethereum RAILGUN → Across → Tempo fresh address\",\"estimated_ai_credits_usd\":\"24.85\",\"min_received_decimal\":\"24.75\",\"fee_decimal\":\"0.12\",\"chainlink_reference_rate_decimal\":\"1\",\"chainlink_oracle\":{\"feed_address\":\"\(Self.usdcUsdFeed)\",\"pair_label\":\"USDC / USDC.e\",\"reference_rate_decimal\":\"1\",\"updated_at_unix\":\(Self.nowUnix - 15),\"heartbeat_seconds\":3600},\"expires_at_unix\":\(Self.nowUnix + 180),\"exact_quote_sha256\":\"placeholder\",\"privacy_guarantees\":[\"One-time address\"],\"residual_risks\":[\"Timing correlation\"]}"
        let decodedAI = try PrivateAIFundingQuote.decodeRPC(Data(aiFundSnake.utf8))
        #expect(decodedAI.target == .boundlessTempoUsdce); #expect(decodedAI.destinationChainId == .tempo); #expect(decodedAI.freshEphemeralAddress == Self.ephemeralBoundless)
    }

    @Test("Preview data source produces quotes that pass both real fail-closed verifiers")
    func previewDataSourcePassesRealFailClosedVerifiers() async throws {
        let source = ShieldedWalletPhase3PreviewSource(referenceNowUnix: Self.nowUnix)
        let chains = try await source.loadSupportedChains()
        for id: ShieldedChainId in [.ethereum, .arbitrum, .polygon, .base, .arc, .sepolia, .localTestchain] { #expect(chains.chains.contains { $0.chainId == id }) }
        let swapReq = PrivateSwapQuoteRequest(sourceChainId: .ethereum, destinationChainId: .base, sellTokenSymbol: "USDC", buyTokenSymbol: "ETH", sellAmountDecimal: "100", maxSlippageBps: 50, preferredRail: .across)
        let swapRes = PrivateSwapQuoteVerifier.verify(quote: try await source.requestPrivateSwapQuote(swapReq), against: swapReq, securityProfile: .privateCloud, nowUnix: Self.nowUnix)
        #expect(swapRes.isApproved, "Expected preview swap quote to pass verifier, got \(swapRes.reasons)")
        for target in PrivateAIFundingTarget.allCases {
            let fundReq = PrivateAIFundingQuoteRequest(target: target, sourceChainId: .ethereum, sourceTokenSymbol: target == .zkapiEth ? "ETH" : "USDC", sourceAmountDecimal: target == .zkapiEth ? "0.025" : "25")
            let fundRes = PrivateAIFundingVerifier.verify(quote: try await source.requestPrivateAIFundingQuote(fundReq), against: fundReq, securityProfile: .privateCloud, nowUnix: Self.nowUnix)
            #expect(fundRes.isApproved, "Expected preview \(target.rawValue) quote to pass verifier, got \(fundRes.reasons)")
        }
    }
}
