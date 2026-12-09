---- MODULE ZcashWalletLifecycle ----
\* macOS/Windows Zcash SQLCipher single-worker ownership, SignAndPersist->Broadcast->outcomeUnknown,
\* lock() generation guard vs startSync(), and LocalOnly blocking.
EXTENDS Naturals

CONSTANTS EnforceSingleWorker, EnforceOutcomeUnknown, EnforceLockGenerationGuard

Profiles == {"privateCloud", "localOnly"}
Phases == {"closed", "ready", "syncing", "outcomeUnknown", "locked"}

VARIABLES profile, phase, workerCount, gen, syncStartGen, persistedTx, multiWorkerViol, outcomeLossViol, lockRevertViol

vars == <<profile, phase, workerCount, gen, syncStartGen, persistedTx, multiWorkerViol, outcomeLossViol, lockRevertViol>>

TypeOK ==
  /\ profile \in Profiles /\ phase \in Phases /\ workerCount \in 0..2
  /\ gen \in 0..2 /\ syncStartGen \in 0..2 /\ persistedTx \in BOOLEAN
  /\ multiWorkerViol \in BOOLEAN /\ outcomeLossViol \in BOOLEAN /\ lockRevertViol \in BOOLEAN

Init ==
  /\ profile = "privateCloud" /\ phase = "closed" /\ workerCount = 0
  /\ gen = 0 /\ syncStartGen = 0 /\ persistedTx = FALSE
  /\ multiWorkerViol = FALSE /\ outcomeLossViol = FALSE /\ lockRevertViol = FALSE

OpenWallet ==
  /\ profile = "privateCloud" /\ phase \in {"closed", "locked"} /\ workerCount = 0
  /\ workerCount' = 1 /\ phase' = "ready"
  /\ UNCHANGED <<profile, gen, syncStartGen, persistedTx, multiWorkerViol, outcomeLossViol, lockRevertViol>>

ConcurrentSpawnAttempt ==
  /\ workerCount = 1 /\ profile = "privateCloud"
  /\ IF EnforceSingleWorker THEN UNCHANGED vars
     ELSE /\ workerCount' = 2 /\ multiWorkerViol' = TRUE
          /\ UNCHANGED <<profile, phase, gen, syncStartGen, persistedTx, outcomeLossViol, lockRevertViol>>

StartSync ==
  /\ profile = "privateCloud" /\ phase = "ready" /\ workerCount = 1
  /\ phase' = "syncing" /\ syncStartGen' = gen
  /\ UNCHANGED <<profile, workerCount, gen, persistedTx, multiWorkerViol, outcomeLossViol, lockRevertViol>>

LockWallet ==
  /\ phase \in {"ready", "syncing"}
  /\ phase' = "locked" /\ workerCount' = 0 /\ gen' = IF gen < 2 THEN gen + 1 ELSE 2
  /\ UNCHANGED <<profile, syncStartGen, persistedTx, multiWorkerViol, outcomeLossViol, lockRevertViol>>

SyncResultArrives ==
  /\ phase \in {"syncing", "locked"}
  /\ IF phase = "syncing" /\ syncStartGen = gen /\ workerCount = 1 THEN
       /\ phase' = "ready"
       /\ UNCHANGED <<profile, workerCount, gen, syncStartGen, persistedTx, multiWorkerViol, outcomeLossViol, lockRevertViol>>
     ELSE /\ phase = "locked" /\ syncStartGen < gen
          /\ IF EnforceLockGenerationGuard THEN UNCHANGED vars
             ELSE /\ phase' = "ready" /\ lockRevertViol' = TRUE
                  /\ UNCHANGED <<profile, workerCount, gen, syncStartGen, persistedTx, multiWorkerViol, outcomeLossViol>>

SignAndPersist ==
  /\ profile = "privateCloud" /\ phase = "ready" /\ workerCount = 1 /\ ~persistedTx
  /\ persistedTx' = TRUE
  /\ UNCHANGED <<profile, phase, workerCount, gen, syncStartGen, multiWorkerViol, outcomeLossViol, lockRevertViol>>

BroadcastError ==
  /\ phase = "ready" /\ persistedTx
  /\ IF EnforceOutcomeUnknown THEN
       /\ phase' = "outcomeUnknown"
       /\ UNCHANGED <<profile, workerCount, gen, syncStartGen, persistedTx, multiWorkerViol, outcomeLossViol, lockRevertViol>>
     ELSE
       /\ phase' = "ready" /\ persistedTx' = FALSE /\ outcomeLossViol' = TRUE
       /\ UNCHANGED <<profile, workerCount, gen, syncStartGen, multiWorkerViol, lockRevertViol>>

EnforceLocalOnly ==
  /\ profile = "privateCloud"
  /\ profile' = "localOnly" /\ workerCount' = 0
  /\ phase' = IF phase = "outcomeUnknown" THEN "outcomeUnknown" ELSE "closed"
  /\ UNCHANGED <<gen, syncStartGen, persistedTx, multiWorkerViol, outcomeLossViol, lockRevertViol>>

Idle == profile = "localOnly" /\ UNCHANGED vars

Next ==
  \/ OpenWallet \/ ConcurrentSpawnAttempt \/ StartSync \/ LockWallet
  \/ SyncResultArrives \/ SignAndPersist \/ BroadcastError \/ EnforceLocalOnly \/ Idle

Spec == Init /\ [][Next]_vars

SingleSqlcipherWorker == ~multiWorkerViol /\ workerCount <= 1
BroadcastErrorPreservesOutcomeUnknown == ~outcomeLossViol /\ (phase = "outcomeUnknown" => persistedTx)
LockedNeverRevertsToReady == ~lockRevertViol
====
