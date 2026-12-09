---- MODULE ParallelDownloadLifecycle ----
\* Regents Cloak parallel Range download, pause/cancel, manifest progress, and SHA-256 commit machine
\* (core/crates/cloak-core/src/models.rs, windows/src-tauri/src/{lib,supertonic}.rs).
EXTENDS Naturals

CONSTANTS EnforceManifestProgress, EnforceAbortOnStop, EnforceSha256BeforeCommit

Phases == {"idle", "downloading", "paused", "cancelled", "verifying", "complete"}

VARIABLES phase, completedSegs, reportedPct, rangeTasksAlive, shaVerified, preallocBugViol, taskLeakViol, unverifiedCommitViol

vars == <<phase, completedSegs, reportedPct, rangeTasksAlive, shaVerified, preallocBugViol, taskLeakViol, unverifiedCommitViol>>

TypeOK ==
  /\ phase \in Phases
  /\ completedSegs \in 0..2
  /\ reportedPct \in {0, 50, 100}
  /\ rangeTasksAlive \in BOOLEAN
  /\ shaVerified \in BOOLEAN
  /\ preallocBugViol \in BOOLEAN
  /\ taskLeakViol \in BOOLEAN
  /\ unverifiedCommitViol \in BOOLEAN

Init ==
  /\ phase = "idle"
  /\ completedSegs = 0
  /\ reportedPct = 0
  /\ rangeTasksAlive = FALSE
  /\ shaVerified = FALSE
  /\ preallocBugViol = FALSE
  /\ taskLeakViol = FALSE
  /\ unverifiedCommitViol = FALSE

StartDownload ==
  /\ phase \in {"idle", "paused", "cancelled"}
  /\ phase' = "downloading"
  /\ rangeTasksAlive' = TRUE
  /\ UNCHANGED <<completedSegs, reportedPct, shaVerified, preallocBugViol, taskLeakViol, unverifiedCommitViol>>

CompleteSegment ==
  /\ phase = "downloading"
  /\ completedSegs < 2
  /\ completedSegs' = completedSegs + 1
  /\ reportedPct' = IF completedSegs' = 1 THEN 50 ELSE 100
  /\ UNCHANGED <<phase, rangeTasksAlive, shaVerified, preallocBugViol, taskLeakViol, unverifiedCommitViol>>

PauseDownload ==
  /\ phase = "downloading"
  /\ completedSegs < 2
  /\ phase' = "paused"
  /\ IF EnforceAbortOnStop THEN
       /\ rangeTasksAlive' = FALSE
       /\ UNCHANGED taskLeakViol
     ELSE
       /\ rangeTasksAlive' = TRUE
       /\ taskLeakViol' = TRUE
  /\ IF EnforceManifestProgress THEN
       /\ reportedPct' = IF completedSegs = 1 THEN 50 ELSE 0
       /\ UNCHANGED preallocBugViol
     ELSE
       /\ reportedPct' = 100
       /\ preallocBugViol' = TRUE
  /\ UNCHANGED <<completedSegs, shaVerified, unverifiedCommitViol>>

CancelDownload ==
  /\ phase = "downloading"
  /\ phase' = "cancelled"
  /\ completedSegs' = 0
  /\ reportedPct' = 0
  /\ IF EnforceAbortOnStop THEN
       /\ rangeTasksAlive' = FALSE
       /\ UNCHANGED taskLeakViol
     ELSE
       /\ rangeTasksAlive' = TRUE
       /\ taskLeakViol' = TRUE
  /\ UNCHANGED <<shaVerified, preallocBugViol, unverifiedCommitViol>>

BeginVerify ==
  /\ phase = "downloading"
  /\ completedSegs = 2
  /\ phase' = "verifying"
  /\ rangeTasksAlive' = FALSE
  /\ UNCHANGED <<completedSegs, reportedPct, shaVerified, preallocBugViol, taskLeakViol, unverifiedCommitViol>>

VerifySha256 ==
  /\ phase = "verifying"
  /\ ~shaVerified
  /\ shaVerified' = TRUE
  /\ UNCHANGED <<phase, completedSegs, reportedPct, rangeTasksAlive, preallocBugViol, taskLeakViol, unverifiedCommitViol>>

CommitFinal ==
  /\ phase = "verifying"
  /\ IF shaVerified THEN
       /\ phase' = "complete"
       /\ UNCHANGED unverifiedCommitViol
     ELSE
       /\ ~EnforceSha256BeforeCommit
       /\ phase' = "complete"
       /\ unverifiedCommitViol' = TRUE
  /\ UNCHANGED <<completedSegs, reportedPct, rangeTasksAlive, shaVerified, preallocBugViol, taskLeakViol>>

Idle == phase = "complete" /\ UNCHANGED vars

Next ==
  StartDownload \/ CompleteSegment \/ PauseDownload \/ CancelDownload \/ BeginVerify \/ VerifySha256 \/ CommitFinal \/ Idle

Spec == Init /\ [][Next]_vars

PausedProgressReflectsCompletedSegments == ~preallocBugViol /\ (phase = "paused" /\ completedSegs < 2 => reportedPct < 100)
NoLeakedRangeTasksAfterStop == ~taskLeakViol /\ (phase \in {"paused", "cancelled"} => ~rangeTasksAlive)
NoCommitWithoutSha256 == ~unverifiedCommitViol /\ (phase = "complete" => shaVerified)
====
