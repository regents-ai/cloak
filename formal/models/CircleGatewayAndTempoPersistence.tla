---- MODULE CircleGatewayAndTempoPersistence ----
\* Circle Gateway burn-attestation preservation before gatewayMint (guest/sender/src/arc.rs)
\* and corrupt tempo-deposit.json fail-closed + async-cancel write exclusion (cloud.rs).
EXTENDS Naturals

CONSTANTS EnforcePersistAttestation, EnforceCorruptFailClosed, EnforceCancelWriteExclusion

GwPhases == {"idle", "attested", "minting", "mintFailedRecoverable", "minted"}
DiskStates == {"clean", "corrupt"}

VARIABLES gwPhase, attestationSaved, depositDisk, tempoChannels, tempoLockHeld, writerActive, cancelled, attestationLostViol, dupChannelViol, cancelWriteViol

vars == <<gwPhase, attestationSaved, depositDisk, tempoChannels, tempoLockHeld, writerActive, cancelled, attestationLostViol, dupChannelViol, cancelWriteViol>>

TypeOK ==
  /\ gwPhase \in GwPhases /\ attestationSaved \in BOOLEAN /\ depositDisk \in DiskStates
  /\ tempoChannels \in 0..2 /\ tempoLockHeld \in BOOLEAN /\ writerActive \in BOOLEAN /\ cancelled \in BOOLEAN
  /\ attestationLostViol \in BOOLEAN /\ dupChannelViol \in BOOLEAN /\ cancelWriteViol \in BOOLEAN

Init ==
  /\ gwPhase = "idle" /\ attestationSaved = FALSE /\ depositDisk = "clean" /\ tempoChannels = 1
  /\ tempoLockHeld = FALSE /\ writerActive = FALSE /\ cancelled = FALSE
  /\ attestationLostViol = FALSE /\ dupChannelViol = FALSE /\ cancelWriteViol = FALSE

ReceiveGatewayAttestation ==
  /\ gwPhase = "idle"
  /\ gwPhase' = "attested" /\ attestationSaved' = EnforcePersistAttestation
  /\ UNCHANGED <<depositDisk, tempoChannels, tempoLockHeld, writerActive, cancelled, attestationLostViol, dupChannelViol, cancelWriteViol>>

AttemptGatewayMint ==
  /\ gwPhase = "attested"
  /\ gwPhase' = "minting"
  /\ UNCHANGED <<attestationSaved, depositDisk, tempoChannels, tempoLockHeld, writerActive, cancelled, attestationLostViol, dupChannelViol, cancelWriteViol>>

GatewayMintFails ==
  /\ gwPhase = "minting"
  /\ IF attestationSaved THEN /\ gwPhase' = "mintFailedRecoverable" /\ UNCHANGED attestationLostViol
     ELSE /\ gwPhase' = "idle" /\ attestationLostViol' = TRUE
  /\ UNCHANGED <<attestationSaved, depositDisk, tempoChannels, tempoLockHeld, writerActive, cancelled, dupChannelViol, cancelWriteViol>>

GatewayMintSucceeds ==
  /\ gwPhase \in {"minting", "mintFailedRecoverable"} /\ attestationSaved
  /\ gwPhase' = "minted"
  /\ UNCHANGED <<attestationSaved, depositDisk, tempoChannels, tempoLockHeld, writerActive, cancelled, attestationLostViol, dupChannelViol, cancelWriteViol>>

CorruptTempoDepositDisk ==
  /\ depositDisk = "clean" /\ ~writerActive /\ ~tempoLockHeld
  /\ depositDisk' = "corrupt"
  /\ UNCHANGED <<gwPhase, attestationSaved, tempoChannels, tempoLockHeld, writerActive, cancelled, attestationLostViol, dupChannelViol, cancelWriteViol>>

LoadTempoAndOpenChannel ==
  /\ depositDisk = "corrupt" /\ ~tempoLockHeld
  /\ IF EnforceCorruptFailClosed THEN UNCHANGED vars
     ELSE /\ tempoChannels' = 2 /\ dupChannelViol' = TRUE
          /\ UNCHANGED <<gwPhase, attestationSaved, depositDisk, tempoLockHeld, writerActive, cancelled, attestationLostViol, cancelWriteViol>>

StartTempoWrite ==
  /\ depositDisk = "clean" /\ ~tempoLockHeld /\ ~writerActive
  /\ tempoLockHeld' = TRUE /\ writerActive' = TRUE /\ cancelled' = FALSE
  /\ UNCHANGED <<gwPhase, attestationSaved, depositDisk, tempoChannels, attestationLostViol, dupChannelViol, cancelWriteViol>>

CancelTempoRequest ==
  /\ tempoLockHeld /\ writerActive /\ ~cancelled
  /\ IF EnforceCancelWriteExclusion THEN
       /\ tempoLockHeld' = FALSE /\ writerActive' = FALSE /\ cancelled' = FALSE
     ELSE
       /\ tempoLockHeld' = FALSE /\ writerActive' = TRUE /\ cancelled' = TRUE
  /\ UNCHANGED <<gwPhase, attestationSaved, depositDisk, tempoChannels, attestationLostViol, dupChannelViol, cancelWriteViol>>

CompleteTempoWrite ==
  /\ writerActive
  /\ writerActive' = FALSE /\ tempoLockHeld' = FALSE /\ cancelled' = FALSE
  /\ cancelWriteViol' = (cancelWriteViol \/ (cancelled /\ ~tempoLockHeld))
  /\ UNCHANGED <<gwPhase, attestationSaved, depositDisk, tempoChannels, attestationLostViol, dupChannelViol>>

Next ==
  \/ ReceiveGatewayAttestation \/ AttemptGatewayMint \/ GatewayMintFails \/ GatewayMintSucceeds
  \/ CorruptTempoDepositDisk \/ LoadTempoAndOpenChannel \/ StartTempoWrite \/ CancelTempoRequest \/ CompleteTempoWrite

Spec == Init /\ [][Next]_vars

AttestationPersistedBeforeMint == ~attestationLostViol /\ (gwPhase \in {"minting", "mintFailedRecoverable", "minted"} => attestationSaved)
CorruptDepositNeverOpensSecondChannel == ~dupChannelViol /\ tempoChannels <= 1
NoConcurrentDepositWriteAfterCancel == ~cancelWriteViol /\ ~(writerActive /\ cancelled /\ ~tempoLockHeld)
====
