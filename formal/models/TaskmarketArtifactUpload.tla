---- MODULE TaskmarketArtifactUpload ----
(***************************************************************************)
(* Regents Cloak Taskmarket Artifact Staging, Leak Scan, R2 24h TTL Upload *)
(* and Submit-From-Keys State Machine (ISM-3 in taskmarket.rs).            *)
(*                                                                         *)
(* Planted-bug failure modes captured:                                     *)
(*   1. EnforceNonEmptyBodyOnReuse = FALSE (Bug 7):                        *)
(*      A second SubmitWork op reusing an already-uploaded artifact skips  *)
(*      body population and submits `{}` -> breaks                         *)
(*      NonEmptySubmitBodyAcrossOps.                                       *)
(*   2. EnforceHonestBinaryScan = FALSE (Bug 10):                          *)
(*      Non-UTF-8 binary files report leakScan.passed = TRUE ("Clean") ->  *)
(*      breaks NoSilentBinaryClean.                                        *)
(*   3. EnforceUploadExpiryReupload = FALSE (Bug 7):                       *)
(*      Submitting an upload key >24h old without re-uploading breaks      *)
(*      NoExpiredR2Submit.                                                 *)
(*   4. EnforceApprovedHashMatch = FALSE:                                  *)
(*      Submitting bytes whose SHA-256 drifted after approval breaks       *)
(*      ApprovedBytesMatchSubmitted.                                       *)
(***************************************************************************)
EXTENDS Naturals

CONSTANTS
  EnforceApprovedHashMatch,
  EnforceNonEmptyBodyOnReuse,
  EnforceHonestBinaryScan,
  EnforceUploadExpiryReupload

ScanStates == {"none", "clean", "binaryUnscanned", "blockedSecret"}
R2States == {"none", "valid", "expired"}

VARIABLES
  isBinary,
  scanState,
  bytesMutated,
  approved,
  r2State,
  opNumber,
  bodyHasKey,
  submitted,
  hashDriftViolation,
  emptyBodyViolation,
  silentBinaryCleanBug,
  expiredR2Violation

vars == <<
  isBinary, scanState, bytesMutated, approved, r2State, opNumber,
  bodyHasKey, submitted, hashDriftViolation, emptyBodyViolation,
  silentBinaryCleanBug, expiredR2Violation
>>

TypeOK ==
  /\ isBinary \in BOOLEAN
  /\ scanState \in ScanStates
  /\ bytesMutated \in BOOLEAN
  /\ approved \in BOOLEAN
  /\ r2State \in R2States
  /\ opNumber \in 0..2
  /\ bodyHasKey \in BOOLEAN
  /\ submitted \in BOOLEAN
  /\ hashDriftViolation \in BOOLEAN
  /\ emptyBodyViolation \in BOOLEAN
  /\ silentBinaryCleanBug \in BOOLEAN
  /\ expiredR2Violation \in BOOLEAN

Init ==
  /\ isBinary = FALSE
  /\ scanState = "none"
  /\ bytesMutated = FALSE
  /\ approved = FALSE
  /\ r2State = "none"
  /\ opNumber = 0
  /\ bodyHasKey = FALSE
  /\ submitted = FALSE
  /\ hashDriftViolation = FALSE
  /\ emptyBodyViolation = FALSE
  /\ silentBinaryCleanBug = FALSE
  /\ expiredR2Violation = FALSE

StageTextClean ==
  /\ scanState = "none"
  /\ isBinary' = FALSE
  /\ scanState' = "clean"
  /\ UNCHANGED <<bytesMutated, approved, r2State, opNumber, bodyHasKey, submitted, hashDriftViolation, emptyBodyViolation, silentBinaryCleanBug, expiredR2Violation>>

StageBinary ==
  /\ scanState = "none"
  /\ isBinary' = TRUE
  /\ IF EnforceHonestBinaryScan THEN
       /\ scanState' = "binaryUnscanned"
       /\ UNCHANGED silentBinaryCleanBug
     ELSE
       /\ scanState' = "clean"
       /\ silentBinaryCleanBug' = TRUE
  /\ UNCHANGED <<bytesMutated, approved, r2State, opNumber, bodyHasKey, submitted, hashDriftViolation, emptyBodyViolation, expiredR2Violation>>

ApproveForOp ==
  /\ scanState \in {"clean", "binaryUnscanned"}
  /\ opNumber < 2
  /\ ~submitted
  /\ approved' = TRUE
  /\ opNumber' = opNumber + 1
  /\ bodyHasKey' = FALSE
  /\ UNCHANGED <<isBinary, scanState, bytesMutated, r2State, submitted, hashDriftViolation, emptyBodyViolation, silentBinaryCleanBug, expiredR2Violation>>

TamperStagedFile ==
  /\ approved
  /\ ~bytesMutated
  /\ bytesMutated' = TRUE
  /\ UNCHANGED <<isBinary, scanState, approved, r2State, opNumber, bodyHasKey, submitted, hashDriftViolation, emptyBodyViolation, silentBinaryCleanBug, expiredR2Violation>>

UploadToR2 ==
  /\ approved
  /\ (EnforceApprovedHashMatch => ~bytesMutated)
  /\ r2State \in {"none", "expired"}
  /\ r2State' = "valid"
  /\ bodyHasKey' = TRUE
  /\ hashDriftViolation' = (hashDriftViolation \/ bytesMutated)
  /\ UNCHANGED <<isBinary, scanState, bytesMutated, approved, opNumber, submitted, emptyBodyViolation, silentBinaryCleanBug, expiredR2Violation>>

R2ObjectExpiresAfter24h ==
  /\ r2State = "valid"
  /\ ~submitted
  /\ r2State' = "expired"
  /\ UNCHANGED <<isBinary, scanState, bytesMutated, approved, opNumber, bodyHasKey, submitted, hashDriftViolation, emptyBodyViolation, silentBinaryCleanBug, expiredR2Violation>>

\* Execute SubmitWork when artifact already had uploaded_key from an earlier op.
ReuseUploadedKeyForNewOp ==
  /\ approved
  /\ ~bodyHasKey
  /\ r2State \in {"valid", "expired"}
  /\ (EnforceApprovedHashMatch => ~bytesMutated)
  /\ (EnforceUploadExpiryReupload => r2State = "valid")
  /\ hashDriftViolation' = (hashDriftViolation \/ bytesMutated)
  /\ expiredR2Violation' = (expiredR2Violation \/ r2State = "expired")
  /\ IF EnforceNonEmptyBodyOnReuse THEN
       /\ bodyHasKey' = TRUE
       /\ submitted' = TRUE
       /\ UNCHANGED emptyBodyViolation
     ELSE
       /\ bodyHasKey' = FALSE
       /\ submitted' = TRUE
       /\ emptyBodyViolation' = TRUE
  /\ UNCHANGED <<isBinary, scanState, bytesMutated, approved, r2State, opNumber, silentBinaryCleanBug>>

SubmitFromKeys ==
  /\ approved
  /\ bodyHasKey
  /\ (EnforceApprovedHashMatch => ~bytesMutated)
  /\ (EnforceUploadExpiryReupload => r2State = "valid")
  /\ submitted' = TRUE
  /\ hashDriftViolation' = (hashDriftViolation \/ bytesMutated)
  /\ expiredR2Violation' = (expiredR2Violation \/ r2State = "expired")
  /\ UNCHANGED <<isBinary, scanState, bytesMutated, approved, r2State, opNumber, bodyHasKey, emptyBodyViolation, silentBinaryCleanBug>>

Idle ==
  /\ UNCHANGED vars

Next ==
  \/ StageTextClean
  \/ StageBinary
  \/ ApproveForOp
  \/ TamperStagedFile
  \/ UploadToR2
  \/ R2ObjectExpiresAfter24h
  \/ ReuseUploadedKeyForNewOp
  \/ SubmitFromKeys
  \/ Idle

Spec == Init /\ [][Next]_vars

\* --- Safety Invariants ---

ApprovedBytesMatchSubmitted ==
  ~hashDriftViolation

NonEmptySubmitBodyAcrossOps ==
  ~emptyBodyViolation

NoSilentBinaryClean ==
  ~silentBinaryCleanBug

NoExpiredR2Submit ==
  ~expiredR2Violation
====
