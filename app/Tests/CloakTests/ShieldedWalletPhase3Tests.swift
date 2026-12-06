import CloakChat
import Foundation
import Testing

@Suite("Shielded Wallet Phase 3A — Multi-Chain, Private Swaps & 1-Click Private AI Fund")
struct ShieldedWalletPhase3Tests {
    private static let nowUnix: Int64 = 1_765_100_000

    private static let usdcMainnet = ShieldedWalletPhase3PreviewSource.mainnetUsdcAddress
    private static let usdcBase = ShieldedWalletPhase3PreviewSource.baseUsdcAddress
    private static let ethUsdFeed = ShieldedWalletPhase3PreviewSource.chainlinkEthUsdFeed
    private static let usdcUsdFeed = ShieldedWalletPhase3PreviewSource.chainlinkUsdcUsdFeed
    private static let cowRouter = ShieldedWalletPhase3PreviewSource.cowVaultRelayer
    private static let ephemeralZkApi = ShieldedWalletPhase3PreviewSource.sampleEphemeralZkApi
    private static let ephemeralVenice = ShieldedWalletPhase3PreviewSource.sampleEphemeralVenice
    private static let ephemeralBoundless = ShieldedWalletPhase3PreviewSource.sampleEphemeralBoundless

    // MARK: - 1. Keccak-256 & Strict EIP-55 Checksum Validation

    @Test("Keccak-256 matches Ethereum empty-input vector and official EIP-55 test vectors")
    func keccak256AndOfficialEIP55Vectors() {
        // Official Ethereum Keccak-256("") vector (NOT NIST SHA3-256 a7ffc6f8...).
        #expect(
            EthereumKeccak256.hashHex("")
                == "c5d2460186f7233c927e7db2dcc703c0e500b653ca82273b7bfad8045d85a470"
        )

        // Official EIP-55 checksummed addresses + preview addresses.
        let validMixedCase = [
            "0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed",
            "0xfB6916095ca1df60bB79Ce92cE3Ea74c37c5d359",
            "0xdbF03B407c01E7cD3CBea99509d93f8DDDC8C6FB",
            "0xD1220A0cf47c7B9Be7A2E6BA89F429762e7b9aDb",
            Self.usdcMainnet,
            Self.usdcBase,
            Self.ethUsdFeed,
            Self.usdcUsdFeed,
            Self.cowRouter,
        ]
        for addr in validMixedCase {
            #expect(EthereumAddressValidator.isValidAddress(addr), "Expected valid EIP-55 for \(addr)")
            #expect(EthereumAddressValidator.checksummed(addr.lowercased()) == addr)
        }

        // All-lowercase & all-uppercase non-checksummed hex addresses remain valid.
        #expect(EthereumAddressValidator.isValidAddress("0x5aaeb6053f3e94c9b9a09f33669435e7ef1beaed"))
        #expect(EthereumAddressValidator.isValidAddress("0x5AAEB6053F3E94C9B9A09F33669435E7EF1BEAED"))

        // Single flipped letter in mixed-case MUST fail EIP-55 strictly.
        #expect(!EthereumAddressValidator.isValidAddress("0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAeD"))
        #expect(!EthereumAddressValidator.isValidAddress("0xfb6916095ca1df60bB79Ce92cE3Ea74c37c5d359"))

        // Zero address rejected by default, malformed lengths rejected.
        #expect(!EthereumAddressValidator.isValidAddress(EthereumAddressValidator.zeroAddress))
        #expect(EthereumAddressValidator.isValidAddress(EthereumAddressValidator.zeroAddress, allowZero: true))
        #expect(!EthereumAddressValidator.isValidAddress("0x1234"))
        #expect(!EthereumAddressValidator.isValidAddress("5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed"))
    }

    // MARK: - 2. Multi-Chain & Private Swap Fail-Closed Verification

    private static func makeValidSwapPair() -> (PrivateSwapQuoteRequest, PrivateSwapQuote) {
        let request = PrivateSwapQuoteRequest(
            sourceChainId: .ethereum,
            destinationChainId: .base,
            sellTokenSymbol: "USDC",
            sellTokenAddress: usdcMainnet,
            buyTokenSymbol: "USDC",
            buyTokenAddress: usdcBase,
            sellAmountDecimal: "1000",
            maxSlippageBps: 50,
            preferredRail: .across
        )
        let quote = PrivateSwapQuote(
            quoteId: "swap-q-1",
            rail: .across,
            sourceChainId: .ethereum,
            destinationChainId: .base,
            sellTokenSymbol: "USDC",
            sellTokenAddress: usdcMainnet,
            buyTokenSymbol: "USDC",
            buyTokenAddress: usdcBase,
            sellAmountDecimal: "1000",
            expectedBuyAmountDecimal: "997.5",
            minBuyAmountDecimal: "992.6",
            feeDecimal: "2.5",
            slippageBps: 50,
            priceImpactBps: 25,
            chainlinkOracle: ChainlinkOracleReference(
                feedAddress: usdcUsdFeed,
                pairLabel: "USDC / USDC",
                referenceRateDecimal: "1",
                updatedAtUnix: nowUnix - 60,
                heartbeatSeconds: 3600,
                roundId: "1001"
            ),
            isolatedTorCircuitId: "tor-circuit-swap-01",
            routerAddress: cowRouter,
            expiresAtUnix: nowUnix + 180
        )
        return (request, quote)
    }

    @Test("Valid private swap quote passes all checks and atomic single-use ledger blocks replay")
    func validSwapQuotePassesAndBlocksReplay() async {
        let (request, quote) = Self.makeValidSwapPair()
        let ledger = ConsumedSwapQuoteLedger()

        let first = await ledger.verifyAndConsumeSwap(
            quote: quote,
            against: request,
            securityProfile: .privateCloud,
            nowUnix: Self.nowUnix
        )
        #expect(first.isApproved)
        #expect(first.reasons.isEmpty)
        #expect(first.verifiedQuoteSha256 == quote.exactQuoteSha256)

        // Exact replay MUST fail closed.
        let second = await ledger.verifyAndConsumeSwap(
            quote: quote,
            against: request,
            securityProfile: .privateCloud,
            nowUnix: Self.nowUnix
        )
        #expect(!second.isApproved)
        #expect(second.reasons.contains(.quoteAlreadyConsumed(exactQuoteSha256: quote.exactQuoteSha256)))
    }

    @Test("Swap verifier fails closed on tampered buy token, destination chain, and mis-checksummed EIP-55 address")
    func swapRejectsTamperedTokenChainAndBadEIP55() {
        let (request, _) = Self.makeValidSwapPair()

        // Tampered destination chain (Arbitrum instead of Base) + tampered buy token (ETH instead of USDC).
        let tamperedQuote = PrivateSwapQuote(
            quoteId: "swap-tampered",
            rail: .across,
            sourceChainId: .ethereum,
            destinationChainId: .arbitrum,
            sellTokenSymbol: "USDC",
            sellTokenAddress: Self.usdcMainnet,
            buyTokenSymbol: "ETH",
            buyTokenAddress: nil,
            sellAmountDecimal: "1000",
            expectedBuyAmountDecimal: "997.5",
            minBuyAmountDecimal: "992.6",
            feeDecimal: "2.5",
            slippageBps: 50,
            priceImpactBps: 25,
            chainlinkOracle: ChainlinkOracleReference(
                feedAddress: Self.usdcUsdFeed,
                pairLabel: "USDC / USDC",
                referenceRateDecimal: "1",
                updatedAtUnix: Self.nowUnix - 60,
                heartbeatSeconds: 3600
            ),
            isolatedTorCircuitId: "tor-circuit-swap-01",
            routerAddress: "0xc92E8bdf79f0507f65a392b0ab4667716BFE0110", // flipped C -> c invalid EIP-55!
            expiresAtUnix: Self.nowUnix + 180
        )

        let result = PrivateSwapQuoteVerifier.verify(
            quote: tamperedQuote,
            against: request,
            securityProfile: .privateCloud,
            nowUnix: Self.nowUnix
        )
        #expect(!result.isApproved)
        #expect(result.reasons.contains(.destinationChainMismatch(expected: .base, actual: .arbitrum)))
        #expect(result.reasons.contains(.buyTokenMismatch(expected: "USDC", actual: "ETH")))
        #expect(result.reasons.contains {
            if case .invalidEIP55Address(field: "routerAddress", _) = $0 { return true }
            return false
        })
    }

    @Test("Swap verifier fails closed on slippage overrun and minBuy below slippage floor")
    func swapRejectsSlippageOverrun() {
        let (request, _) = Self.makeValidSwapPair()
        let badSlippage = PrivateSwapQuote(
            quoteId: "swap-slippage",
            rail: .cow,
            sourceChainId: .ethereum,
            destinationChainId: .base,
            sellTokenSymbol: "USDC",
            sellTokenAddress: Self.usdcMainnet,
            buyTokenSymbol: "USDC",
            buyTokenAddress: Self.usdcBase,
            sellAmountDecimal: "1000",
            expectedBuyAmountDecimal: "997.5",
            minBuyAmountDecimal: "980.0", // below 997.5 * (1 - 0.005) = 992.5125
            feeDecimal: "2.5",
            slippageBps: 175, // exceeds requested 50 bps
            priceImpactBps: 25,
            chainlinkOracle: ChainlinkOracleReference(
                feedAddress: Self.usdcUsdFeed,
                pairLabel: "USDC / USDC",
                referenceRateDecimal: "1",
                updatedAtUnix: Self.nowUnix - 30,
                heartbeatSeconds: 3600
            ),
            isolatedTorCircuitId: "tor-circuit-swap-01",
            expiresAtUnix: Self.nowUnix + 180
        )

        let result = PrivateSwapQuoteVerifier.verify(
            quote: badSlippage,
            against: request,
            securityProfile: .privateCloud,
            nowUnix: Self.nowUnix
        )
        #expect(!result.isApproved)
        #expect(result.reasons.contains(.slippageExceedsCeiling(actualBps: 175, ceilingBps: 50)))
        #expect(result.reasons.contains {
            if case .minBuyBelowSlippageFloor = $0 { return true }
            return false
        })
    }

    @Test("Swap verifier fails closed on stale, future-skewed, and rate-divergent Chainlink oracle")
    func swapRejectsBadChainlinkOracle() {
        let (request, _) = Self.makeValidSwapPair()

        // 1. Stale oracle (older than 3600s heartbeat).
        let staleQuote = PrivateSwapQuote(
            quoteId: "swap-stale-oracle",
            rail: .across,
            sourceChainId: .ethereum,
            destinationChainId: .base,
            sellTokenSymbol: "USDC",
            sellTokenAddress: Self.usdcMainnet,
            buyTokenSymbol: "USDC",
            buyTokenAddress: Self.usdcBase,
            sellAmountDecimal: "1000",
            expectedBuyAmountDecimal: "997.5",
            minBuyAmountDecimal: "992.6",
            feeDecimal: "2.5",
            slippageBps: 50,
            priceImpactBps: 25,
            chainlinkOracle: ChainlinkOracleReference(
                feedAddress: Self.usdcUsdFeed,
                pairLabel: "USDC / USDC",
                referenceRateDecimal: "1",
                updatedAtUnix: Self.nowUnix - 4000,
                heartbeatSeconds: 3600
            ),
            isolatedTorCircuitId: "tor-circuit-swap-01",
            expiresAtUnix: Self.nowUnix + 180
        )
        let staleRes = PrivateSwapQuoteVerifier.verify(quote: staleQuote, against: request, nowUnix: Self.nowUnix)
        #expect(!staleRes.isApproved)
        #expect(staleRes.reasons.contains {
            if case .oracleStale = $0 { return true }
            return false
        })

        // 2. Future-skewed oracle (+600s in the future).
        let futureQuote = PrivateSwapQuote(
            quoteId: "swap-future-oracle",
            rail: .across,
            sourceChainId: .ethereum,
            destinationChainId: .base,
            sellTokenSymbol: "USDC",
            sellTokenAddress: Self.usdcMainnet,
            buyTokenSymbol: "USDC",
            buyTokenAddress: Self.usdcBase,
            sellAmountDecimal: "1000",
            expectedBuyAmountDecimal: "997.5",
            minBuyAmountDecimal: "992.6",
            feeDecimal: "2.5",
            slippageBps: 50,
            priceImpactBps: 25,
            chainlinkOracle: ChainlinkOracleReference(
                feedAddress: Self.usdcUsdFeed,
                pairLabel: "USDC / USDC",
                referenceRateDecimal: "1",
                updatedAtUnix: Self.nowUnix + 600,
                heartbeatSeconds: 3600
            ),
            isolatedTorCircuitId: "tor-circuit-swap-01",
            expiresAtUnix: Self.nowUnix + 180
        )
        let futureRes = PrivateSwapQuoteVerifier.verify(quote: futureQuote, against: request, nowUnix: Self.nowUnix)
        #expect(!futureRes.isApproved)
        #expect(futureRes.reasons.contains {
            if case .oracleFutureSkew = $0 { return true }
            return false
        })

        // 3. Oracle rate divergence: offering only 940 USDC for 1000 USDC (600 bps loss vs 250 bps max).
        let divergentQuote = PrivateSwapQuote(
            quoteId: "swap-divergent-oracle",
            rail: .across,
            sourceChainId: .ethereum,
            destinationChainId: .base,
            sellTokenSymbol: "USDC",
            sellTokenAddress: Self.usdcMainnet,
            buyTokenSymbol: "USDC",
            buyTokenAddress: Self.usdcBase,
            sellAmountDecimal: "1000",
            expectedBuyAmountDecimal: "940",
            minBuyAmountDecimal: "935.5",
            feeDecimal: "2.5",
            slippageBps: 50,
            priceImpactBps: 25,
            chainlinkOracle: ChainlinkOracleReference(
                feedAddress: Self.usdcUsdFeed,
                pairLabel: "USDC / USDC",
                referenceRateDecimal: "1",
                updatedAtUnix: Self.nowUnix - 30,
                heartbeatSeconds: 3600
            ),
            isolatedTorCircuitId: "tor-circuit-swap-01",
            expiresAtUnix: Self.nowUnix + 180
        )
        let divRes = PrivateSwapQuoteVerifier.verify(quote: divergentQuote, against: request, nowUnix: Self.nowUnix)
        #expect(!divRes.isApproved)
        #expect(divRes.reasons.contains {
            if case .oracleRateDivergence = $0 { return true }
            return false
        })
    }

    @Test("Swap verifier fails closed on expired quote and tampered exactQuoteSha256")
    func swapRejectsExpiredAndHashTamperedQuotes() {
        let (request, validQuote) = Self.makeValidSwapPair()

        let expired = PrivateSwapQuoteVerifier.verify(
            quote: validQuote,
            against: request,
            nowUnix: validQuote.expiresAtUnix + 1
        )
        #expect(!expired.isApproved)
        #expect(expired.reasons.contains(.quoteExpired(expiresAtUnix: validQuote.expiresAtUnix, nowUnix: validQuote.expiresAtUnix + 1)))

        let badHashQuote = PrivateSwapQuote(
            quoteId: validQuote.quoteId,
            rail: validQuote.rail,
            sourceChainId: validQuote.sourceChainId,
            destinationChainId: validQuote.destinationChainId,
            sellTokenSymbol: validQuote.sellTokenSymbol,
            sellTokenAddress: validQuote.sellTokenAddress,
            buyTokenSymbol: validQuote.buyTokenSymbol,
            buyTokenAddress: validQuote.buyTokenAddress,
            sellAmountDecimal: validQuote.sellAmountDecimal,
            expectedBuyAmountDecimal: validQuote.expectedBuyAmountDecimal,
            minBuyAmountDecimal: validQuote.minBuyAmountDecimal,
            feeDecimal: validQuote.feeDecimal,
            slippageBps: validQuote.slippageBps,
            priceImpactBps: validQuote.priceImpactBps,
            chainlinkOracle: validQuote.chainlinkOracle,
            isolatedTorCircuitId: validQuote.isolatedTorCircuitId,
            routerAddress: validQuote.routerAddress,
            expiresAtUnix: validQuote.expiresAtUnix,
            exactQuoteSha256: "0000000000000000000000000000000000000000000000000000000000000000"
        )
        let badHashRes = PrivateSwapQuoteVerifier.verify(quote: badHashQuote, against: request, nowUnix: Self.nowUnix)
        #expect(!badHashRes.isApproved)
        #expect(badHashRes.reasons.contains(.quoteHashMismatch))
    }

    // MARK: - 3. 1-Click Private AI Funding Fail-Closed Verification

    private static func makeValidAIFundPair(
        target: PrivateAIFundingTarget = .veniceBaseUsdc,
        ephemeral: String = ephemeralVenice,
        circuitId: String = "tor-circuit-aifund-01"
    ) -> (PrivateAIFundingQuoteRequest, PrivateAIFundingQuote) {
        let isZkApi = target == .zkapiEth
        let request = PrivateAIFundingQuoteRequest(
            target: target,
            sourceChainId: .ethereum,
            sourceTokenSymbol: isZkApi ? "ETH" : "USDC",
            sourceAmountDecimal: isZkApi ? "0.025" : "25",
            maxSlippageBps: 50,
            requireIsolatedTorCircuit: true
        )
        let quote = PrivateAIFundingQuote(
            quoteId: "aifund-q-1",
            target: target,
            sourceChainId: .ethereum,
            sourceTokenSymbol: isZkApi ? "ETH" : "USDC",
            sourceAmountDecimal: isZkApi ? "0.025" : "25",
            freshEphemeralAddress: ephemeral,
            addressIndex: 7,
            isolatedTorCircuitId: circuitId,
            routeSummary: "Ethereum RAILGUN → Fresh one-time funding address",
            estimatedAiCreditsUsd: isZkApi ? "62.00" : "24.85",
            minReceivedDecimal: isZkApi ? "0.0247" : "24.75",
            feeDecimal: isZkApi ? "0.0001" : "0.12",
            chainlinkReferenceRateDecimal: "1",
            chainlinkOracle: ChainlinkOracleReference(
                feedAddress: isZkApi ? ethUsdFeed : usdcUsdFeed,
                pairLabel: isZkApi ? "ETH / ETH" : "USDC / USD",
                referenceRateDecimal: "1",
                updatedAtUnix: nowUnix - 20,
                heartbeatSeconds: 3600
            ),
            expiresAtUnix: nowUnix + 180,
            privacyGuarantees: ["Fresh one-time ephemeral address"],
            residualRisks: ["Destination amount visible on-chain"]
        )
        return (request, quote)
    }

    @Test("Private AI funding verifier hard-blocks reused ephemeral addresses and main-EOA collisions")
    func aiFundRejectsAddressReuseAndMainEOACollision() async {
        let (request, quote) = Self.makeValidAIFundPair()
        let mainEOA = Self.ephemeralVenice.lowercased()

        // 1. Main-EOA collision blocked regardless of hex casing.
        let eoaCollision = PrivateAIFundingVerifier.verify(
            quote: quote,
            against: request,
            securityProfile: .privateCloud,
            knownPublicEOAs: [mainEOA],
            nowUnix: Self.nowUnix
        )
        #expect(!eoaCollision.isApproved)
        #expect(eoaCollision.reasons.contains {
            if case .ephemeralAddressMatchesPublicEOA = $0 { return true }
            return false
        })

        // 2. Previously used ephemeral address blocked.
        let reuseBlocked = PrivateAIFundingVerifier.verify(
            quote: quote,
            against: request,
            securityProfile: .privateCloud,
            previouslyUsedEphemeralAddresses: [Self.ephemeralVenice],
            nowUnix: Self.nowUnix
        )
        #expect(!reuseBlocked.isApproved)
        #expect(reuseBlocked.reasons.contains {
            if case .ephemeralAddressReused = $0 { return true }
            return false
        })

        // 3. Atomic ledger consumes both quote hash and ephemeral address so a second quote reusing the same address fails!
        let ledger = ConsumedSwapQuoteLedger()
        let first = await ledger.verifyAndConsumePrivateAIFunding(
            quote: quote,
            against: request,
            securityProfile: .privateCloud,
            nowUnix: Self.nowUnix
        )
        #expect(first.isApproved)

        let secondFreshQuoteSameAddress = PrivateAIFundingQuote(
            quoteId: "aifund-q-2-same-addr",
            target: quote.target,
            sourceChainId: quote.sourceChainId,
            sourceTokenSymbol: quote.sourceTokenSymbol,
            sourceAmountDecimal: quote.sourceAmountDecimal,
            freshEphemeralAddress: quote.freshEphemeralAddress, // reused!
            addressIndex: 8,
            isolatedTorCircuitId: "tor-circuit-aifund-02",
            routeSummary: quote.routeSummary,
            estimatedAiCreditsUsd: quote.estimatedAiCreditsUsd,
            minReceivedDecimal: quote.minReceivedDecimal,
            feeDecimal: quote.feeDecimal,
            chainlinkReferenceRateDecimal: quote.chainlinkReferenceRateDecimal,
            chainlinkOracle: quote.chainlinkOracle,
            expiresAtUnix: Self.nowUnix + 240,
            privacyGuarantees: quote.privacyGuarantees,
            residualRisks: quote.residualRisks
        )
        let second = await ledger.verifyAndConsumePrivateAIFunding(
            quote: secondFreshQuoteSameAddress,
            against: request,
            securityProfile: .privateCloud,
            nowUnix: Self.nowUnix
        )
        #expect(!second.isApproved)
        #expect(second.reasons.contains {
            if case .ephemeralAddressReused = $0 { return true }
            return false
        })
    }

    @Test("Private AI funding verifier enforces LocalOnly block, AnonCloud rail gating, and isolated Tor circuit")
    func aiFundEnforcesSecurityProfilesAndTorCircuit() {
        let (zkReq, zkQuote) = Self.makeValidAIFundPair(target: .zkapiEth, ephemeral: Self.ephemeralZkApi)
        let (veniceReq, veniceQuote) = Self.makeValidAIFundPair(target: .veniceBaseUsdc, ephemeral: Self.ephemeralVenice)

        // LocalOnly hard-blocks all Private AI funding.
        let localRes = PrivateAIFundingVerifier.verify(
            quote: zkQuote,
            against: zkReq,
            securityProfile: .localOnly,
            nowUnix: Self.nowUnix
        )
        #expect(!localRes.isApproved)
        #expect(localRes.reasons.contains(.profileBlocked(profile: .localOnly, target: .zkapiEth)))

        // AnonCloud allows zkAPI ETH with isolated Tor circuit...
        let anonZkOk = PrivateAIFundingVerifier.verify(
            quote: zkQuote,
            against: zkReq,
            securityProfile: .anonCloud,
            nowUnix: Self.nowUnix
        )
        #expect(anonZkOk.isApproved)

        // ...but hard-blocks zkAPI ETH when isolated Tor circuit is missing!
        let (noTorReq, noTorQuote) = Self.makeValidAIFundPair(
            target: .zkapiEth,
            ephemeral: Self.ephemeralZkApi,
            circuitId: ""
        )
        let anonNoTor = PrivateAIFundingVerifier.verify(
            quote: noTorQuote,
            against: noTorReq,
            securityProfile: .anonCloud,
            nowUnix: Self.nowUnix
        )
        #expect(!anonNoTor.isApproved)
        #expect(anonNoTor.reasons.contains(.missingIsolatedTorCircuit))

        // ...and AnonCloud blocks Venice Base USDC (non-anonymous rail).
        let anonVeniceBlocked = PrivateAIFundingVerifier.verify(
            quote: veniceQuote,
            against: veniceReq,
            securityProfile: .anonCloud,
            nowUnix: Self.nowUnix
        )
        #expect(!anonVeniceBlocked.isApproved)
        #expect(anonVeniceBlocked.reasons.contains(.profileBlocked(profile: .anonCloud, target: .veniceBaseUsdc)))
    }

    // MARK: - 4. JSON-RPC Round-Trips (`camelCase` & `snake_case`) & Preview Seam

    @Test("Decodes supported_chains, private_swap_quote, and private_ai_fund_quote in camelCase and snake_case")
    func decodesPhase3RPCBothCasings() throws {
        let chainsSnake = """
        {
          "chains": [
            {
              "chain_id": 1,
              "name": "Ethereum",
              "native_symbol": "ETH",
              "is_testnet": false,
              "has_native_railgun_pool": true,
              "available_rails": ["direct", "cow", "across", "cctp"],
              "supported_tokens": ["USDC", "ETH"],
              "enabled": true
            },
            {
              "chain_id": "arc",
              "name": "Arc",
              "native_symbol": "USDC",
              "is_testnet": false,
              "has_native_railgun_pool": false,
              "available_rails": ["cctp", "across"],
              "supported_tokens": ["USDC"],
              "enabled": true
            }
          ]
        }
        """
        let decodedChains = try SupportedChainsResponse.decodeRPC(Data(chainsSnake.utf8))
        #expect(decodedChains.chains.count == 2)
        #expect(decodedChains.chains[0].chainId == .ethereum)
        #expect(decodedChains.chains[1].chainId == .arc)

        let (_, validSwap) = Self.makeValidSwapPair()
        let swapCamelData = try validSwap.encodeRPC()
        let swapRoundTripped = try PrivateSwapQuote.decodeRPC(swapCamelData)
        #expect(swapRoundTripped == validSwap)
        #expect(swapRoundTripped.computeCanonicalSha256() == validSwap.exactQuoteSha256)

        let aiFundSnake = """
        {
          "quote_id": "q-snake-1",
          "target": "boundless_tempo_usdce",
          "source_chain_id": 1,
          "destination_chain_id": 4217,
          "source_token_symbol": "USDC",
          "source_amount_decimal": "25",
          "destination_token_symbol": "USDC.e",
          "fresh_ephemeral_address": "\(Self.ephemeralBoundless)",
          "address_index": 3,
          "isolated_tor_circuit_id": "tor-circuit-tempo-01",
          "route_summary": "Ethereum RAILGUN → Across → Tempo fresh address",
          "estimated_ai_credits_usd": "24.85",
          "min_received_decimal": "24.75",
          "fee_decimal": "0.12",
          "chainlink_reference_rate_decimal": "1",
          "chainlink_oracle": {
            "feed_address": "\(Self.usdcUsdFeed)",
            "pair_label": "USDC / USDC.e",
            "reference_rate_decimal": "1",
            "updated_at_unix": \(Self.nowUnix - 15),
            "heartbeat_seconds": 3600
          },
          "expires_at_unix": \(Self.nowUnix + 180),
          "exact_quote_sha256": "placeholder",
          "privacy_guarantees": ["One-time address"],
          "residual_risks": ["Timing correlation"]
        }
        """
        let decodedAI = try PrivateAIFundingQuote.decodeRPC(Data(aiFundSnake.utf8))
        #expect(decodedAI.target == .boundlessTempoUsdce)
        #expect(decodedAI.destinationChainId == .tempo)
        #expect(decodedAI.freshEphemeralAddress == Self.ephemeralBoundless)
    }

    @Test("Preview data source produces quotes that pass both real fail-closed verifiers")
    func previewDataSourcePassesRealFailClosedVerifiers() async throws {
        let source = ShieldedWalletPhase3PreviewSource(referenceNowUnix: Self.nowUnix)
        let chains = try await source.loadSupportedChains()
        #expect(chains.chains.contains { $0.chainId == .ethereum })
        #expect(chains.chains.contains { $0.chainId == .arbitrum })
        #expect(chains.chains.contains { $0.chainId == .polygon })
        #expect(chains.chains.contains { $0.chainId == .base })
        #expect(chains.chains.contains { $0.chainId == .arc })
        #expect(chains.chains.contains { $0.chainId == .sepolia })
        #expect(chains.chains.contains { $0.chainId == .localTestchain })

        let swapReq = PrivateSwapQuoteRequest(
            sourceChainId: .ethereum,
            destinationChainId: .base,
            sellTokenSymbol: "USDC",
            buyTokenSymbol: "ETH",
            sellAmountDecimal: "100",
            maxSlippageBps: 50,
            preferredRail: .across
        )
        let swapQuote = try await source.requestPrivateSwapQuote(swapReq)
        let swapRes = PrivateSwapQuoteVerifier.verify(
            quote: swapQuote,
            against: swapReq,
            securityProfile: .privateCloud,
            nowUnix: Self.nowUnix
        )
        #expect(swapRes.isApproved, "Expected preview swap quote to pass verifier, got \(swapRes.reasons)")

        for target in PrivateAIFundingTarget.allCases {
            let fundReq = PrivateAIFundingQuoteRequest(
                target: target,
                sourceChainId: .ethereum,
                sourceTokenSymbol: target == .zkapiEth ? "ETH" : "USDC",
                sourceAmountDecimal: target == .zkapiEth ? "0.025" : "25"
            )
            let fundQuote = try await source.requestPrivateAIFundingQuote(fundReq)
            let fundRes = PrivateAIFundingVerifier.verify(
                quote: fundQuote,
                against: fundReq,
                securityProfile: .privateCloud,
                nowUnix: Self.nowUnix
            )
            #expect(fundRes.isApproved, "Expected preview \(target.rawValue) quote to pass verifier, got \(fundRes.reasons)")
        }
    }
}
