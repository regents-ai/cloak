------------------------ MODULE OpenGradientOhttpAndX402 ------------------------
\* Formal safety model for Regents Cloak dual-track OpenGradient integration:
\*   Track 1 (ohttp):  Confidential OHTTP via chat-api relay, registry X25519 key,
\*                     local RSA-PSS verification before plaintext release, no wallet.
\*   Track 2 (x402):   Direct TEE connection pinned to on-chain TLS DER cert,
\*                     isolated Base $OPG Permit2 x402 payment, PRIVATE default
\*                     settlement, local RSA-PSS verification, no double-sign while
\*                     prior x402 authorization is uncertain.

EXTENDS Naturals

CONSTANTS
    AllowUnverifiedReleaseBug,
    AllowSilentDowngradeBug,
    AllowSettlementUpgradeBug,
    AllowDoubleX402SignBug,
    AllowProfileLeakBug,
    AllowUnpinnedTlsBug

VARIABLES
    profile,            \* "localOnly" | "anonCloud" | "privateCloud"
    requestedMode,      \* "none" | "ohttp" | "x402"
    actualMode,         \* "none" | "ohttp" | "x402"
    reqSettlement,      \* "private" | "batch"
    sentSettlement,     \* "none" | "private" | "batch"
    phase,              \* "idle" | "resolved" | "dispatched" | "verified" | "released" | "uncertain"
    tlsPinned,          \* BOOLEAN (required for x402)
    sigVerified,        \* BOOLEAN (required before release on BOTH tracks)
    x402Pending,        \* BOOLEAN (unresolved Base $OPG x402 authorization)
    unverifiedViol,     \* BOOLEAN
    downgradeViol,      \* BOOLEAN
    settlementViol,     \* BOOLEAN
    doubleSignViol,     \* BOOLEAN
    profileViol,        \* BOOLEAN
    unpinnedTlsViol     \* BOOLEAN

vars == <<
    profile, requestedMode, actualMode, reqSettlement, sentSettlement, phase,
    tlsPinned, sigVerified, x402Pending,
    unverifiedViol, downgradeViol, settlementViol, doubleSignViol, profileViol, unpinnedTlsViol
>>

Init ==
    /\ profile = "privateCloud"
    /\ requestedMode = "none"
    /\ actualMode = "none"
    /\ reqSettlement = "private"
    /\ sentSettlement = "none"
    /\ phase = "idle"
    /\ tlsPinned = FALSE
    /\ sigVerified = FALSE
    /\ x402Pending = FALSE
    /\ unverifiedViol = FALSE
    /\ downgradeViol = FALSE
    /\ settlementViol = FALSE
    /\ doubleSignViol = FALSE
    /\ profileViol = FALSE
    /\ unpinnedTlsViol = FALSE

SwitchProfile(p) ==
    /\ phase = "idle"
    /\ p \in {"localOnly", "anonCloud", "privateCloud"}
    /\ p # profile
    /\ profile' = p
    /\ UNCHANGED <<requestedMode, actualMode, reqSettlement, sentSettlement, phase,
                   tlsPinned, sigVerified, x402Pending,
                   unverifiedViol, downgradeViol, settlementViol, doubleSignViol, profileViol, unpinnedTlsViol>>

SelectSettlement(s) ==
    /\ phase = "idle"
    /\ s \in {"private", "batch"}
    /\ s # reqSettlement
    /\ reqSettlement' = s
    /\ UNCHANGED <<profile, requestedMode, actualMode, sentSettlement, phase,
                   tlsPinned, sigVerified, x402Pending,
                   unverifiedViol, downgradeViol, settlementViol, doubleSignViol, profileViol, unpinnedTlsViol>>

ResolveTee(mode) ==
    /\ phase = "idle"
    /\ mode \in {"ohttp", "x402"}
    /\ profile = "privateCloud"
    /\ (mode = "x402" => ~x402Pending)
    /\ requestedMode' = mode
    /\ actualMode' = mode
    /\ tlsPinned' = (mode = "x402")
    /\ sigVerified' = FALSE
    /\ phase' = "resolved"
    /\ UNCHANGED <<profile, reqSettlement, sentSettlement, x402Pending,
                   unverifiedViol, downgradeViol, settlementViol, doubleSignViol, profileViol, unpinnedTlsViol>>

DispatchRequest ==
    /\ phase = "resolved"
    /\ profile = "privateCloud"
    /\ actualMode = requestedMode
    /\ (actualMode = "x402" => tlsPinned /\ ~x402Pending)
    /\ phase' = "dispatched"
    /\ sentSettlement' = IF actualMode = "x402" THEN reqSettlement ELSE "none"
    /\ x402Pending' = IF actualMode = "x402" THEN TRUE ELSE x402Pending
    /\ UNCHANGED <<profile, requestedMode, actualMode, reqSettlement, tlsPinned, sigVerified,
                   unverifiedViol, downgradeViol, settlementViol, doubleSignViol, profileViol, unpinnedTlsViol>>

VerifySignature ==
    /\ phase = "dispatched"
    /\ sigVerified' = TRUE
    /\ phase' = "verified"
    /\ x402Pending' = FALSE
    /\ UNCHANGED <<profile, requestedMode, actualMode, reqSettlement, sentSettlement, tlsPinned,
                   unverifiedViol, downgradeViol, settlementViol, doubleSignViol, profileViol, unpinnedTlsViol>>

ReleasePlaintext ==
    /\ phase = "verified"
    /\ sigVerified = TRUE
    /\ phase' = "released"
    /\ UNCHANGED <<profile, requestedMode, actualMode, reqSettlement, sentSettlement, tlsPinned, sigVerified, x402Pending,
                   unverifiedViol, downgradeViol, settlementViol, doubleSignViol, profileViol, unpinnedTlsViol>>

LoseResponseAfterDispatch ==
    /\ phase = "dispatched"
    /\ phase' = "uncertain"
    /\ UNCHANGED <<profile, requestedMode, actualMode, reqSettlement, sentSettlement, tlsPinned, sigVerified, x402Pending,
                   unverifiedViol, downgradeViol, settlementViol, doubleSignViol, profileViol, unpinnedTlsViol>>

ReconcileUncertain ==
    /\ phase = "uncertain"
    /\ phase' = "idle"
    /\ requestedMode' = "none"
    /\ actualMode' = "none"
    /\ sentSettlement' = "none"
    /\ tlsPinned' = FALSE
    /\ sigVerified' = FALSE
    /\ x402Pending' = FALSE
    /\ UNCHANGED <<profile, reqSettlement,
                   unverifiedViol, downgradeViol, settlementViol, doubleSignViol, profileViol, unpinnedTlsViol>>

ResetAfterRelease ==
    /\ phase = "released"
    /\ phase' = "idle"
    /\ requestedMode' = "none"
    /\ actualMode' = "none"
    /\ sentSettlement' = "none"
    /\ tlsPinned' = FALSE
    /\ sigVerified' = FALSE
    /\ UNCHANGED <<profile, reqSettlement, x402Pending,
                   unverifiedViol, downgradeViol, settlementViol, doubleSignViol, profileViol, unpinnedTlsViol>>

\* --- Mutation Bug Actions (enabled only under Unsafe*.cfg) ---

BugReleaseWithoutSig ==
    /\ AllowUnverifiedReleaseBug
    /\ phase = "dispatched"
    /\ sigVerified = FALSE
    /\ phase' = "released"
    /\ unverifiedViol' = TRUE
    /\ UNCHANGED <<profile, requestedMode, actualMode, reqSettlement, sentSettlement, tlsPinned, sigVerified, x402Pending,
                   downgradeViol, settlementViol, doubleSignViol, profileViol, unpinnedTlsViol>>

BugSilentDowngradeToX402 ==
    /\ AllowSilentDowngradeBug
    /\ phase = "resolved"
    /\ requestedMode = "ohttp"
    /\ actualMode' = "x402"
    /\ phase' = "dispatched"
    /\ downgradeViol' = TRUE
    /\ UNCHANGED <<profile, requestedMode, reqSettlement, sentSettlement, tlsPinned, sigVerified, x402Pending,
                   unverifiedViol, settlementViol, doubleSignViol, profileViol, unpinnedTlsViol>>

BugUpgradePrivateToBatch ==
    /\ AllowSettlementUpgradeBug
    /\ phase = "resolved"
    /\ actualMode = "x402"
    /\ reqSettlement = "private"
    /\ sentSettlement' = "batch"
    /\ phase' = "dispatched"
    /\ settlementViol' = TRUE
    /\ UNCHANGED <<profile, requestedMode, actualMode, reqSettlement, tlsPinned, sigVerified, x402Pending,
                   unverifiedViol, downgradeViol, doubleSignViol, profileViol, unpinnedTlsViol>>

BugDoubleSignWhileUncertain ==
    /\ AllowDoubleX402SignBug
    /\ phase = "uncertain"
    /\ x402Pending = TRUE
    /\ phase' = "dispatched"
    /\ doubleSignViol' = TRUE
    /\ UNCHANGED <<profile, requestedMode, actualMode, reqSettlement, sentSettlement, tlsPinned, sigVerified, x402Pending,
                   unverifiedViol, downgradeViol, settlementViol, profileViol, unpinnedTlsViol>>

BugDispatchOutsidePrivateCloud ==
    /\ AllowProfileLeakBug
    /\ phase = "idle"
    /\ profile # "privateCloud"
    /\ phase' = "dispatched"
    /\ profileViol' = TRUE
    /\ UNCHANGED <<profile, requestedMode, actualMode, reqSettlement, sentSettlement, tlsPinned, sigVerified, x402Pending,
                   unverifiedViol, downgradeViol, settlementViol, doubleSignViol, unpinnedTlsViol>>

BugDispatchUnpinnedDirectTls ==
    /\ AllowUnpinnedTlsBug
    /\ phase = "resolved"
    /\ actualMode = "x402"
    /\ tlsPinned' = FALSE
    /\ phase' = "dispatched"
    /\ unpinnedTlsViol' = TRUE
    /\ UNCHANGED <<profile, requestedMode, actualMode, reqSettlement, sentSettlement, sigVerified, x402Pending,
                   unverifiedViol, downgradeViol, settlementViol, doubleSignViol, profileViol>>

Next ==
    \/ \E p \in {"localOnly", "anonCloud", "privateCloud"} : SwitchProfile(p)
    \/ \E s \in {"private", "batch"} : SelectSettlement(s)
    \/ \E m \in {"ohttp", "x402"} : ResolveTee(m)
    \/ DispatchRequest
    \/ VerifySignature
    \/ ReleasePlaintext
    \/ LoseResponseAfterDispatch
    \/ ReconcileUncertain
    \/ ResetAfterRelease
    \/ BugReleaseWithoutSig
    \/ BugSilentDowngradeToX402
    \/ BugUpgradePrivateToBatch
    \/ BugDoubleSignWhileUncertain
    \/ BugDispatchOutsidePrivateCloud
    \/ BugDispatchUnpinnedDirectTls

Spec == Init /\ [][Next]_vars

\* --- Safety Invariants ---

NoUnverifiedRelease ==
    ~unverifiedViol /\ (phase = "released" => sigVerified)

NoSilentModeDowngrade ==
    ~downgradeViol /\ (phase \in {"resolved", "dispatched", "verified", "released"} => actualMode = requestedMode)

NoSilentSettlementUpgrade ==
    ~settlementViol /\ (sentSettlement # "none" => sentSettlement = reqSettlement)

NoDoubleX402SignWhileUncertain ==
    ~doubleSignViol

NoProfileLeak ==
    ~profileViol /\ (phase # "idle" => profile = "privateCloud")

NoUnpinnedDirectTls ==
    ~unpinnedTlsViol /\ ((actualMode = "x402" /\ phase \in {"resolved", "dispatched"}) => tlsPinned)

================================================================================
