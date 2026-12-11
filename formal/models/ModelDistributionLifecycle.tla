---- MODULE ModelDistributionLifecycle ----
\* Regents Cloak ModelTorrent-compatible distribution coordinator, verified-first receipt,
\* separate sharing grant, owner-identified lease GC, policy-epoch revocation, and single-writer
\* staging invariants (core/crates/cloak-model-share/src/coordinator.rs, PRD v0.2 §12).
\* Model assumptions: bounded single artifact/group with two policy epochs, two candidate writers,
\* and abstract OS confinement / verification outcomes; does NOT prove OS sandbox or wall-clock stop bounds.
EXTENDS Naturals

CONSTANTS
  EnforceSha256BeforeReceipt,
  EnforceSeedGrantAndCommit,
  EnforceLeaseBeforeGc,
  EnforceRevocationMonotonic,
  EnforceSingleStagingWriter

VARIABLES
  writers,          \* 0..2 active staging writers
  shaVerified,      \* BOOLEAN: complete SHA-256 verification finished with writers = 0
  receiptCommitted, \* BOOLEAN: authoritative CommittedInstallRecord persisted
  payloadExists,    \* BOOLEAN: committed payload bytes exist on disk
  pinLease,         \* BOOLEAN: persistent InstallPin lease
  runtimeLease,     \* BOOLEAN: active LoadedRuntime lease
  seedGrantActive,  \* BOOLEAN: separate user sharing grant valid for current policyEpoch
  seedingActive,    \* BOOLEAN: read-only seed worker active
  policyEpoch,      \* 1..2 monotonic policy epoch
  grantEpoch,       \* 0..2 policy epoch bound to the active grant
  revoked           \* BOOLEAN: Offline/LocalOnly revocation occurred at epoch 2

vars == <<writers, shaVerified, receiptCommitted, payloadExists, pinLease, runtimeLease, seedGrantActive, seedingActive, policyEpoch, grantEpoch, revoked>>

TypeOK ==
  /\ writers \in 0..2
  /\ shaVerified \in BOOLEAN
  /\ receiptCommitted \in BOOLEAN
  /\ payloadExists \in BOOLEAN
  /\ pinLease \in BOOLEAN
  /\ runtimeLease \in BOOLEAN
  /\ seedGrantActive \in BOOLEAN
  /\ seedingActive \in BOOLEAN
  /\ policyEpoch \in 1..2
  /\ grantEpoch \in 0..2
  /\ revoked \in BOOLEAN

Init ==
  /\ writers = 0
  /\ shaVerified = FALSE
  /\ receiptCommitted = FALSE
  /\ payloadExists = FALSE
  /\ pinLease = FALSE
  /\ runtimeLease = FALSE
  /\ seedGrantActive = FALSE
  /\ seedingActive = FALSE
  /\ policyEpoch = 1
  /\ grantEpoch = 0
  /\ revoked = FALSE

StartWriter ==
  /\ ~revoked
  /\ ~receiptCommitted
  /\ IF EnforceSingleStagingWriter THEN writers = 0 ELSE writers < 2
  /\ writers' = writers + 1
  /\ grantEpoch' = policyEpoch
  /\ UNCHANGED <<shaVerified, receiptCommitted, payloadExists, pinLease, runtimeLease, seedGrantActive, seedingActive, policyEpoch, revoked>>

StopWriterAndVerify ==
  /\ writers > 0
  /\ writers' = 0
  /\ shaVerified' = TRUE
  /\ UNCHANGED <<receiptCommitted, payloadExists, pinLease, runtimeLease, seedGrantActive, seedingActive, policyEpoch, grantEpoch, revoked>>

CommitReceipt ==
  /\ ~receiptCommitted
  /\ IF EnforceSha256BeforeReceipt THEN (shaVerified /\ writers = 0) ELSE TRUE
  /\ receiptCommitted' = TRUE
  /\ payloadExists' = TRUE
  /\ pinLease' = TRUE
  /\ UNCHANGED <<writers, shaVerified, runtimeLease, seedGrantActive, seedingActive, policyEpoch, grantEpoch, revoked>>

AcquireRuntime ==
  /\ receiptCommitted
  /\ payloadExists
  /\ ~runtimeLease
  /\ runtimeLease' = TRUE
  /\ UNCHANGED <<writers, shaVerified, receiptCommitted, payloadExists, pinLease, seedGrantActive, seedingActive, policyEpoch, grantEpoch, revoked>>

ReleaseRuntime ==
  /\ runtimeLease
  /\ runtimeLease' = FALSE
  /\ UNCHANGED <<writers, shaVerified, receiptCommitted, payloadExists, pinLease, seedGrantActive, seedingActive, policyEpoch, grantEpoch, revoked>>

GrantSeed ==
  /\ ~revoked
  /\ receiptCommitted
  /\ payloadExists
  /\ ~seedGrantActive
  /\ seedGrantActive' = TRUE
  /\ grantEpoch' = policyEpoch
  /\ UNCHANGED <<writers, shaVerified, receiptCommitted, payloadExists, pinLease, runtimeLease, seedingActive, policyEpoch, revoked>>

StartSeed ==
  /\ ~seedingActive
  /\ IF EnforceSeedGrantAndCommit
     THEN (receiptCommitted /\ payloadExists /\ seedGrantActive /\ grantEpoch = policyEpoch /\ ~revoked)
     ELSE TRUE
  /\ seedingActive' = TRUE
  /\ UNCHANGED <<writers, shaVerified, receiptCommitted, payloadExists, pinLease, runtimeLease, seedGrantActive, policyEpoch, grantEpoch, revoked>>

StopSeed ==
  /\ seedingActive
  /\ seedingActive' = FALSE
  /\ seedGrantActive' = FALSE
  /\ UNCHANGED <<writers, shaVerified, receiptCommitted, payloadExists, pinLease, runtimeLease, policyEpoch, grantEpoch, revoked>>

RevokePolicy ==
  /\ policyEpoch = 1
  /\ policyEpoch' = 2
  /\ revoked' = TRUE
  /\ writers' = 0
  /\ seedingActive' = FALSE
  /\ seedGrantActive' = FALSE
  /\ UNCHANGED <<shaVerified, receiptCommitted, payloadExists, pinLease, runtimeLease, grantEpoch>>

ResurrectRevokedGrant ==
  /\ revoked
  /\ ~EnforceRevocationMonotonic
  /\ grantEpoch < policyEpoch
  /\ seedingActive' = TRUE
  /\ seedGrantActive' = TRUE
  /\ UNCHANGED <<writers, shaVerified, receiptCommitted, payloadExists, pinLease, runtimeLease, policyEpoch, grantEpoch, revoked>>

RemoveInstallAndGc ==
  /\ payloadExists
  /\ pinLease' = FALSE
  /\ IF EnforceLeaseBeforeGc
     THEN (IF (~runtimeLease /\ ~seedingActive /\ writers = 0)
           THEN /\ payloadExists' = FALSE
                /\ receiptCommitted' = FALSE
           ELSE UNCHANGED <<payloadExists, receiptCommitted>>)
     ELSE /\ payloadExists' = FALSE
          /\ receiptCommitted' = FALSE
  /\ UNCHANGED <<writers, shaVerified, runtimeLease, seedGrantActive, seedingActive, policyEpoch, grantEpoch, revoked>>

Stutter == UNCHANGED vars

Next ==
  StartWriter \/ StopWriterAndVerify \/ CommitReceipt \/ AcquireRuntime \/ ReleaseRuntime
  \/ GrantSeed \/ StartSeed \/ StopSeed \/ RevokePolicy \/ ResurrectRevokedGrant
  \/ RemoveInstallAndGc \/ Stutter

Spec == Init /\ [][Next]_vars

NoReceiptWithoutCompleteSha256 ==
  receiptCommitted => shaVerified

NoSeedWithoutCommittedPayloadAndGrant ==
  seedingActive => (receiptCommitted /\ payloadExists /\ seedGrantActive)

NoGcOfLiveLease ==
  (runtimeLease \/ seedingActive \/ pinLease) => payloadExists

NoPermissionResurrectionAfterRevocation ==
  revoked => (~seedingActive /\ ~seedGrantActive /\ writers = 0)

SingleWriterPerStagingTarget ==
  writers <= 1
====
