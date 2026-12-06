---- MODULE ShieldedWalletHardwareCustody ----
(***************************************************************************)
(* Regents Cloak Shielded Wallet Phase 4B — USB-Only Ledger & Trezor       *)
(* Hardware-Derived Custody & Secure Enclave Key Wrap                      *)
(* (wallet/engine/src/hardware.rs,                                         *)
(*  app/Sources/CloakChat/ShieldedWalletHardwareCustody.swift,             *)
(*  app/Sources/RegentsCloak/{ShieldedWalletHardwareHID,                   *)
(*                            ShieldedWalletVault}.swift).                 *)
(*                                                                         *)
(* Formally verifies four core hardware-derived custody safety invariants  *)
(* plus temporal liveness:                                                 *)
(*   1. EnforceUsbOnly = TRUE:                                             *)
(*      Only direct USB HID (`usb_hid`) is accepted; Bluetooth/BLE, NFC,   *)
(*      and wireless bridges are rejected fail-closed.                     *)
(*      Setting FALSE breaks NoBluetoothOrWirelessDerivation.              *)
(*   2. EnforceSafeVersionAllowlist = TRUE:                                *)
(*      Outdated or known-unsafe Ledger Ethereum app (< 1.11.0), EOL       *)
(*      Ledger Nano S, or outdated Ledger/Trezor firmware versions are     *)
(*      blocked fail-closed before derivation.                             *)
(*      Setting FALSE breaks NoUnsafeFirmwareOrAppDerivation.              *)
(*   3. EnforceVerifiedSignature = TRUE:                                   *)
(*      Deterministic RAILGUN 0zk seed derivation requires a verified      *)
(*      EIP-191 personal_sign signature whose ecrecover matches the USB    *)
(*      device's EIP-55 address.                                           *)
(*      Setting FALSE breaks NoUnverifiedSignatureDerivation.              *)
(*   4. EnforceDisclosureAndKeyWrap = TRUE:                                *)
(*      The user must explicitly acknowledge the honest hardware-derived   *)
(*      software custody disclosure, and derived 0zk keys must be wrapped  *)
(*      at rest (Secure Enclave / Touch ID Keychain or Windows DPAPI).     *)
(*      Setting FALSE breaks NoUndisclosedOrUnwrappedKeyPersistence.       *)
(***************************************************************************)
EXTENDS Naturals

CONSTANTS
  EnforceUsbOnly,
  EnforceSafeVersionAllowlist,
  EnforceVerifiedSignature,
  EnforceDisclosureAndKeyWrap

Stages == {"idle", "challenged", "derived", "blocked"}
Transports == {"usb_hid", "bluetooth"}

VARIABLES
  transport,             \* Transports
  versionSafe,           \* TRUE iff vendor/model/firmware/app passes explicit minimum allowlist
  sigVerified,           \* TRUE iff ecrecover(eip191(challenge), sig) == deviceAddress
  disclosureAck,         \* TRUE iff user acknowledged hardware-derived software custody boundary
  keyWrappedAtRest,      \* TRUE iff derived key is sealed with Secure Enclave / Touch ID / DPAPI
  round,                 \* 0..2 bounded sequential derivation attempts
  stage,                 \* Stages
  derivedCount,          \* number of persisted derivations
  wirelessDerived,       \* ghost: derived keys over Bluetooth/wireless
  unsafeVersionDerived,  \* ghost: derived keys from unsafe/EOL firmware or app version
  badSigDerived,         \* ghost: derived keys without verified ecrecover match
  undisclosedOrRawSaved  \* ghost: persisted derived keys without disclosure or rest-encryption wrap

vars == <<
  transport, versionSafe, sigVerified, disclosureAck, keyWrappedAtRest,
  round, stage, derivedCount,
  wirelessDerived, unsafeVersionDerived, badSigDerived, undisclosedOrRawSaved
>>

TypeOK ==
  /\ transport \in Transports
  /\ versionSafe \in BOOLEAN
  /\ sigVerified \in BOOLEAN
  /\ disclosureAck \in BOOLEAN
  /\ keyWrappedAtRest \in BOOLEAN
  /\ round \in 0..2
  /\ stage \in Stages
  /\ derivedCount \in 0..2
  /\ wirelessDerived \in BOOLEAN
  /\ unsafeVersionDerived \in BOOLEAN
  /\ badSigDerived \in BOOLEAN
  /\ undisclosedOrRawSaved \in BOOLEAN

Init ==
  /\ transport \in Transports
  /\ versionSafe \in BOOLEAN
  /\ sigVerified \in BOOLEAN
  /\ disclosureAck \in BOOLEAN
  /\ keyWrappedAtRest \in BOOLEAN
  /\ round = 0
  /\ stage = "idle"
  /\ derivedCount = 0
  /\ wirelessDerived = FALSE
  /\ unsafeVersionDerived = FALSE
  /\ badSigDerived = FALSE
  /\ undisclosedOrRawSaved = FALSE

UsbSafe == transport = "usb_hid"
VersionSafe == versionSafe
SignatureSafe == sigVerified
CustodyWrapSafe == disclosureAck /\ keyWrappedAtRest

BeginChallenge ==
  /\ stage \in {"idle", "derived", "blocked"}
  /\ round < 2
  /\ stage' = "challenged"
  /\ round' = round + 1
  /\ UNCHANGED <<
       transport, versionSafe, sigVerified, disclosureAck, keyWrappedAtRest,
       derivedCount, wirelessDerived, unsafeVersionDerived, badSigDerived,
       undisclosedOrRawSaved
     >>

DeriveAndWrap ==
  /\ stage = "challenged"
  /\ (EnforceUsbOnly => UsbSafe)
  /\ (EnforceSafeVersionAllowlist => VersionSafe)
  /\ (EnforceVerifiedSignature => SignatureSafe)
  /\ (EnforceDisclosureAndKeyWrap => CustodyWrapSafe)
  /\ stage' = "derived"
  /\ derivedCount' = derivedCount + 1
  /\ wirelessDerived' = (wirelessDerived \/ ~UsbSafe)
  /\ unsafeVersionDerived' = (unsafeVersionDerived \/ ~VersionSafe)
  /\ badSigDerived' = (badSigDerived \/ ~SignatureSafe)
  /\ undisclosedOrRawSaved' = (undisclosedOrRawSaved \/ ~CustodyWrapSafe)
  /\ UNCHANGED <<
       transport, versionSafe, sigVerified, disclosureAck, keyWrappedAtRest, round
     >>

BlockDerivation ==
  /\ stage = "challenged"
  /\ ( \/ (EnforceUsbOnly /\ ~UsbSafe)
       \/ (EnforceSafeVersionAllowlist /\ ~VersionSafe)
       \/ (EnforceVerifiedSignature /\ ~SignatureSafe)
       \/ (EnforceDisclosureAndKeyWrap /\ ~CustodyWrapSafe) )
  /\ stage' = "blocked"
  /\ UNCHANGED <<
       transport, versionSafe, sigVerified, disclosureAck, keyWrappedAtRest,
       round, derivedCount, wirelessDerived, unsafeVersionDerived,
       badSigDerived, undisclosedOrRawSaved
     >>

Idle ==
  /\ stage \in {"idle", "derived", "blocked"}
  /\ UNCHANGED vars

Next ==
  \/ BeginChallenge
  \/ DeriveAndWrap
  \/ BlockDerivation
  \/ Idle

ProgressStep ==
  \/ DeriveAndWrap
  \/ BlockDerivation

Spec ==
  /\ Init
  /\ [][Next]_vars
  /\ WF_vars(ProgressStep)

\* --- Safety Invariants ---

NoBluetoothOrWirelessDerivation ==
  ~wirelessDerived

NoUnsafeFirmwareOrAppDerivation ==
  ~unsafeVersionDerived

NoUnverifiedSignatureDerivation ==
  ~badSigDerived

NoUndisclosedOrUnwrappedKeyPersistence ==
  ~undisclosedOrRawSaved

\* --- Temporal Liveness Property ---

HardwareDerivationEventuallyResolves ==
  [](stage = "challenged" => <>(stage \in {"derived", "blocked"}))
====
