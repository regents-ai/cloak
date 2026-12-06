---- MODULE KeychainKeySafety ----
(***************************************************************************)
(* Regents Cloak Keychain & Sealed-Store Key Safety state machine          *)
(* (app/Sources/CloakControl/KeychainStore.swift,                          *)
(*  app/Sources/CloakChat/ConversationStore.swift,                         *)
(*  app/Sources/RegentsCloak/ShieldedWalletVault.swift).                   *)
(*                                                                         *)
(* Models non-replaceable key creation (`addUnique`), Data Protection vs   *)
(* legacy login keychain isolation (`shouldSkipLegacyKeychain`), and       *)
(* sibling sealed-file lockout protection (`alsoSealed: [wallet/deposit]`).*)
(*                                                                         *)
(* Real counterexamples captured by this spec:                             *)
(*   1. RefuseOverwriteExisting = FALSE:                                   *)
(*      `addUnique` overwrites an existing key in Data Protection or       *)
(*      legacy keychain, permanently locking funds/chats -> breaks         *)
(*      NoOverwriteOfExistingKey.                                          *)
(*   2. RefuseMintOverSealedFiles = FALSE:                                 *)
(*      Minting a fresh key when sealed conversations or `wallet/deposit`  *)
(*      files already exist on disk orphans sealed state -> breaks         *)
(*      NoKeyMintOverSealedData.                                           *)
(*   3. SkipLegacyInIsolatedDev = FALSE (pre-fix d474995 KeychainStore):   *)
(*      Ad-hoc/isolated dev builds (`sh.regents.cloak.dev.*`) falling back *)
(*      to legacy login keychain trigger macOS "Keychain Not Found /       *)
(*      Reset To Defaults" dialogs -> breaks                               *)
(*      NoLegacyKeychainTouchInIsolatedDev.                                *)
(***************************************************************************)
EXTENDS Naturals

CONSTANTS
  RefuseOverwriteExisting,
  RefuseMintOverSealedFiles,
  SkipLegacyInIsolatedDev

BuildKinds == {"signed_prod", "isolated_dev"}
KeyPresence == {"absent", "present_k1", "overwritten_k2"}
RequestStates == {"idle", "resolving", "resolved", "refused"}

VARIABLES
  buildKind,              \* BuildKinds
  dpKey,                  \* KeyPresence in Data Protection keychain
  legacyKey,              \* KeyPresence in legacy login keychain
  sealedFilesExist,       \* TRUE if sealed chats or wallet/deposit exist on disk
  reqState,               \* RequestStates
  keyOverwritten,         \* ghost: an existing key was replaced
  mintedOverSealed,       \* ghost: a fresh key was minted while sealed files exist
  devTouchedLegacy        \* ghost: isolated_dev touched the legacy login keychain

vars == <<
  buildKind, dpKey, legacyKey, sealedFilesExist, reqState,
  keyOverwritten, mintedOverSealed, devTouchedLegacy
>>

TypeOK ==
  /\ buildKind \in BuildKinds
  /\ dpKey \in KeyPresence
  /\ legacyKey \in KeyPresence
  /\ sealedFilesExist \in BOOLEAN
  /\ reqState \in RequestStates
  /\ keyOverwritten \in BOOLEAN
  /\ mintedOverSealed \in BOOLEAN
  /\ devTouchedLegacy \in BOOLEAN

Init ==
  /\ buildKind \in BuildKinds
  /\ dpKey \in {"absent", "present_k1"}
  /\ legacyKey \in {"absent", "present_k1"}
  /\ sealedFilesExist \in BOOLEAN
  /\ reqState = "idle"
  /\ keyOverwritten = FALSE
  /\ mintedOverSealed = FALSE
  /\ devTouchedLegacy = FALSE

BeginKeyResolve ==
  /\ reqState = "idle"
  /\ reqState' = "resolving"
  /\ UNCHANGED <<
       buildKind, dpKey, legacyKey, sealedFilesExist,
       keyOverwritten, mintedOverSealed, devTouchedLegacy
     >>

\* Key already present in Data Protection keychain: return it cleanly.
ReadFromDataProtection ==
  /\ reqState = "resolving"
  /\ dpKey = "present_k1"
  /\ reqState' = "resolved"
  /\ UNCHANGED <<
       buildKind, dpKey, legacyKey, sealedFilesExist,
       keyOverwritten, mintedOverSealed, devTouchedLegacy
     >>

\* Signed prod build migrates existing key from legacy login keychain into Data Protection.
ReadAndMirrorLegacy ==
  /\ reqState = "resolving"
  /\ dpKey = "absent"
  /\ legacyKey = "present_k1"
  /\ (SkipLegacyInIsolatedDev => buildKind = "signed_prod")
  /\ dpKey' = IF buildKind = "signed_prod" THEN "present_k1" ELSE dpKey
  /\ devTouchedLegacy' = (devTouchedLegacy \/ buildKind = "isolated_dev")
  /\ reqState' = "resolved"
  /\ UNCHANGED <<buildKind, legacyKey, sealedFilesExist, keyOverwritten, mintedOverSealed>>

\* Isolated dev build refuses falling back to legacy login keychain (`errSecNoSuchKeychain`).
SkipLegacyAndRefuse ==
  /\ reqState = "resolving"
  /\ dpKey = "absent"
  /\ buildKind = "isolated_dev"
  /\ SkipLegacyInIsolatedDev
  /\ reqState' = "refused"
  /\ UNCHANGED <<
       buildKind, dpKey, legacyKey, sealedFilesExist,
       keyOverwritten, mintedOverSealed, devTouchedLegacy
     >>

\* No key found anywhere: mint fresh unique key only when no sealed files exist.
MintNewUniqueKey ==
  /\ reqState = "resolving"
  /\ (RefuseOverwriteExisting => (dpKey = "absent" /\ legacyKey = "absent"))
  /\ (RefuseMintOverSealedFiles => ~sealedFilesExist)
  /\ (SkipLegacyInIsolatedDev => buildKind = "signed_prod")
  /\ dpKey' = IF dpKey = "present_k1" THEN "overwritten_k2" ELSE "present_k1"
  /\ keyOverwritten' = (keyOverwritten \/ dpKey = "present_k1" \/ legacyKey = "present_k1")
  /\ mintedOverSealed' = (mintedOverSealed \/ sealedFilesExist)
  /\ devTouchedLegacy' = (devTouchedLegacy \/ buildKind = "isolated_dev")
  /\ reqState' = "resolved"
  /\ UNCHANGED <<buildKind, legacyKey, sealedFilesExist>>

\* Refuse to mint when sealed files exist on disk without a discoverable key.
RefuseMintBecauseSealed ==
  /\ reqState = "resolving"
  /\ dpKey = "absent"
  /\ legacyKey = "absent"
  /\ sealedFilesExist
  /\ RefuseMintOverSealedFiles
  /\ reqState' = "refused"
  /\ UNCHANGED <<
       buildKind, dpKey, legacyKey, sealedFilesExist,
       keyOverwritten, mintedOverSealed, devTouchedLegacy
     >>

\* Idle stutter once settled.
Idle ==
  /\ reqState \in {"resolved", "refused"}
  /\ UNCHANGED vars

Next ==
  \/ BeginKeyResolve
  \/ ReadFromDataProtection
  \/ ReadAndMirrorLegacy
  \/ SkipLegacyAndRefuse
  \/ MintNewUniqueKey
  \/ RefuseMintBecauseSealed
  \/ Idle

ResolveStep ==
  \/ ReadFromDataProtection
  \/ ReadAndMirrorLegacy
  \/ SkipLegacyAndRefuse
  \/ MintNewUniqueKey
  \/ RefuseMintBecauseSealed

Spec ==
  /\ Init
  /\ [][Next]_vars
  /\ WF_vars(ResolveStep)

\* --- Safety Invariants ---

NoOverwriteOfExistingKey ==
  ~keyOverwritten

NoKeyMintOverSealedData ==
  ~mintedOverSealed

NoLegacyKeychainTouchInIsolatedDev ==
  ~devTouchedLegacy

\* --- Liveness Property ---

KeyLookupEventuallyResolves ==
  [](reqState = "resolving" => <>(reqState \in {"resolved", "refused"}))
====
