---- MODULE SurplusPaymentAndPrivacy ----
(***************************************************************************)
(* Regents Cloak Surplus Intelligence (api.surplusintelligence.ai)         *)
(* x402 v2 Base USDC (`exact` EIP-3009 + Permit2 `upto`) payment guard,    *)
(* SecurityProfile gating, per-turn SpendGuard ceiling, and fail-closed    *)
(* ZDR / privacy-level enforcement (`Surplus.swift`, `SurplusWallet.swift`,*)
(* `SurplusMode.swift`).                                                   *)
(*                                                                         *)
(* Toggle guard constants to reproduce planted failure modes:              *)
(*   EnforceZdrFailClosed   = FALSE -> breaks NoZdrSilentDowngrade         *)
(*   EnforceNonceGuard      = FALSE -> breaks NoDoubleSignWhileUncertain   *)
(*   EnforceTurnSpendCap    = FALSE -> breaks NeverExceedsTurnSpendCap     *)
(***************************************************************************)
EXTENDS Naturals

CONSTANTS
  EnforceZdrFailClosed,
  EnforceNonceGuard,
  EnforceTurnSpendCap

Profiles == {"localOnly", "anonCloud", "privateCloud"}
Schemes == {"none", "exact", "upto"}

VARIABLES
  profile,              \* Profiles
  requireZdr,           \* BOOLEAN: user requires Zero Data Retention
  zdrAvailable,         \* BOOLEAN: live upstream GET /api/providers flag
  permit2Allowance,     \* 0..3 micro-bucket
  turnCap,              \* 2 micro-bucket
  uncertainPending,     \* BOOLEAN: persisted SurplusPaymentGuard lock
  activeScheme,         \* Schemes
  sentOutsideProfile,   \* ghost bit: TRUE if Surplus sent under localOnly/anonCloud
  downgradedZdr,        \* ghost bit: TRUE if sent while requireZdr /\ ~zdrAvailable
  doubleSignedNonce,    \* ghost bit: TRUE if signed a 2nd nonce while uncertainPending
  exceededCap           \* ghost bit: TRUE if signed quote > turnCap

vars == <<profile, requireZdr, zdrAvailable, permit2Allowance, turnCap,
          uncertainPending, activeScheme, sentOutsideProfile, downgradedZdr,
          doubleSignedNonce, exceededCap>>

TypeOK ==
  /\ profile \in Profiles
  /\ requireZdr \in BOOLEAN
  /\ zdrAvailable \in BOOLEAN
  /\ permit2Allowance \in 0..3
  /\ turnCap = 2
  /\ uncertainPending \in BOOLEAN
  /\ activeScheme \in Schemes
  /\ sentOutsideProfile \in BOOLEAN
  /\ downgradedZdr \in BOOLEAN
  /\ doubleSignedNonce \in BOOLEAN
  /\ exceededCap \in BOOLEAN

Init ==
  /\ profile = "privateCloud"
  /\ requireZdr = FALSE
  /\ zdrAvailable = FALSE
  /\ permit2Allowance = 0
  /\ turnCap = 2
  /\ uncertainPending = FALSE
  /\ activeScheme = "none"
  /\ sentOutsideProfile = FALSE
  /\ downgradedZdr = FALSE
  /\ doubleSignedNonce = FALSE
  /\ exceededCap = FALSE

SetProfile(p) ==
  /\ p \in Profiles
  /\ p /= profile
  /\ profile' = p
  /\ UNCHANGED <<requireZdr, zdrAvailable, permit2Allowance, turnCap,
                 uncertainPending, activeScheme, sentOutsideProfile,
                 downgradedZdr, doubleSignedNonce, exceededCap>>

ToggleRequireZdr ==
  /\ requireZdr' = ~requireZdr
  /\ UNCHANGED <<profile, zdrAvailable, permit2Allowance, turnCap,
                 uncertainPending, activeScheme, sentOutsideProfile,
                 downgradedZdr, doubleSignedNonce, exceededCap>>

ToggleUpstreamZdr ==
  /\ zdrAvailable' = ~zdrAvailable
  /\ UNCHANGED <<profile, requireZdr, permit2Allowance, turnCap,
                 uncertainPending, activeScheme, sentOutsideProfile,
                 downgradedZdr, doubleSignedNonce, exceededCap>>

ApprovePermit2(cap) ==
  /\ ~uncertainPending
  /\ cap \in {0, 2, 3}
  /\ cap /= permit2Allowance
  /\ permit2Allowance' = cap
  /\ UNCHANGED <<profile, requireZdr, zdrAvailable, turnCap,
                 uncertainPending, activeScheme, sentOutsideProfile,
                 downgradedZdr, doubleSignedNonce, exceededCap>>

\* Sign an x402 payment (`exact` or Permit2 `upto`) for quoted ceiling `quote` in 1..3.
SignAndSend(quote) ==
  /\ quote \in 1..3
  /\ profile = "privateCloud"
  /\ (EnforceZdrFailClosed => (~requireZdr \/ zdrAvailable))
  /\ (EnforceNonceGuard => ~uncertainPending)
  /\ (EnforceTurnSpendCap => quote <= turnCap)
  /\ activeScheme' = IF permit2Allowance >= quote THEN "upto" ELSE "exact"
  /\ uncertainPending' = TRUE
  /\ sentOutsideProfile' = (sentOutsideProfile \/ (profile /= "privateCloud"))
  /\ downgradedZdr' = (downgradedZdr \/ (requireZdr /\ ~zdrAvailable))
  /\ doubleSignedNonce' = (doubleSignedNonce \/ uncertainPending)
  /\ exceededCap' = (exceededCap \/ (quote > turnCap))
  /\ UNCHANGED <<profile, requireZdr, zdrAvailable, permit2Allowance, turnCap>>

\* Payment resolved on-chain (settled or expired past validBefore + 30s margin).
ResolvePayment ==
  /\ uncertainPending
  /\ uncertainPending' = FALSE
  /\ activeScheme' = "none"
  /\ UNCHANGED <<profile, requireZdr, zdrAvailable, permit2Allowance, turnCap,
                 sentOutsideProfile, downgradedZdr, doubleSignedNonce, exceededCap>>

Next ==
  \/ \E p \in Profiles : SetProfile(p)
  \/ ToggleRequireZdr
  \/ ToggleUpstreamZdr
  \/ \E cap \in {0, 2, 3} : ApprovePermit2(cap)
  \/ \E q \in 1..3 : SignAndSend(q)
  \/ ResolvePayment

Spec == Init /\ [][Next]_vars

\* --- Safety Invariants ---

NoSurplusOutsidePrivateCloud ==
  ~sentOutsideProfile

NoZdrSilentDowngrade ==
  ~downgradedZdr

NoDoubleSignWhileUncertain ==
  ~doubleSignedNonce

NeverExceedsTurnSpendCap ==
  ~exceededCap

Permit2UptoRequiresAllowance ==
  (activeScheme = "upto") => (permit2Allowance >= 1)
====
