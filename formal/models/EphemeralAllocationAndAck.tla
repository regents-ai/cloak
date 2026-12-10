---- MODULE EphemeralAllocationAndAck ----
\* Ephemeral vault allocation-vs-funding lifecycle, input-bound privacy risk acknowledgment,
\* and fail-closed ceremony / async-generation fencing for PPv2 Cloud & Work funding.
EXTENDS Naturals

CONSTANTS EnforceUnfundedAllocationState, EnforceInputBoundAck, EnforceFailClosedCeremonyAndGen

VaultStates == {"none", "allocated_unfunded", "funded", "swept"}
Nets == {"base", "eth"}
OptNets == {"none", "base", "eth"}

VARIABLES vaultStatus, onChainFunded, inputVer, ackVer, highRisk, net, ceremonyVerified, curGen, inflightGen, inflightNet, preparedNet, phantomViol, staleAckViol, ceremonyGenViol
vars == <<vaultStatus, onChainFunded, inputVer, ackVer, highRisk, net, ceremonyVerified, curGen, inflightGen, inflightNet, preparedNet, phantomViol, staleAckViol, ceremonyGenViol>>

TypeOK ==
  /\ vaultStatus \in VaultStates /\ onChainFunded \in BOOLEAN
  /\ inputVer \in 1..2 /\ ackVer \in 0..2 /\ highRisk \in BOOLEAN
  /\ net \in Nets /\ ceremonyVerified \in BOOLEAN
  /\ curGen \in 1..2 /\ inflightGen \in 0..2 /\ inflightNet \in OptNets /\ preparedNet \in OptNets
  /\ phantomViol \in BOOLEAN /\ staleAckViol \in BOOLEAN /\ ceremonyGenViol \in BOOLEAN

Init ==
  /\ vaultStatus = "none" /\ onChainFunded = FALSE
  /\ inputVer = 1 /\ ackVer = 0 /\ highRisk = TRUE
  /\ net = "base" /\ ceremonyVerified = FALSE
  /\ curGen = 1 /\ inflightGen = 0 /\ inflightNet = "none" /\ preparedNet = "none"
  /\ phantomViol = FALSE /\ staleAckViol = FALSE /\ ceremonyGenViol = FALSE

AllocateEphemeral ==
  /\ vaultStatus = "none"
  /\ IF EnforceUnfundedAllocationState THEN
       /\ vaultStatus' = "allocated_unfunded" /\ UNCHANGED phantomViol
     ELSE
       /\ vaultStatus' = "funded" /\ phantomViol' = TRUE
  /\ UNCHANGED <<onChainFunded, inputVer, ackVer, highRisk, net, ceremonyVerified, curGen, inflightGen, inflightNet, preparedNet, staleAckViol, ceremonyGenViol>>

ExecuteFundingTx ==
  /\ vaultStatus = "allocated_unfunded" /\ ~onChainFunded
  /\ onChainFunded' = TRUE /\ vaultStatus' = "funded"
  /\ UNCHANGED <<inputVer, ackVer, highRisk, net, ceremonyVerified, curGen, inflightGen, inflightNet, preparedNet, phantomViol, staleAckViol, ceremonyGenViol>>

AckRisk ==
  /\ highRisk /\ ackVer /= inputVer
  /\ ackVer' = inputVer
  /\ UNCHANGED <<vaultStatus, onChainFunded, inputVer, highRisk, net, ceremonyVerified, curGen, inflightGen, inflightNet, preparedNet, phantomViol, staleAckViol, ceremonyGenViol>>

EditAmountOrRecipient ==
  /\ inputVer = 1
  /\ inputVer' = 2
  /\ ackVer' = IF EnforceInputBoundAck THEN 0 ELSE ackVer
  /\ UNCHANGED <<vaultStatus, onChainFunded, highRisk, net, ceremonyVerified, curGen, inflightGen, inflightNet, preparedNet, phantomViol, staleAckViol, ceremonyGenViol>>

SubmitWithRiskCheck ==
  /\ highRisk /\ ackVer > 0
  /\ IF ackVer = inputVer THEN UNCHANGED vars
     ELSE /\ staleAckViol' = TRUE
          /\ UNCHANGED <<vaultStatus, onChainFunded, inputVer, ackVer, highRisk, net, ceremonyVerified, curGen, inflightGen, inflightNet, preparedNet, phantomViol, ceremonyGenViol>>

VerifyCeremony ==
  /\ ~ceremonyVerified /\ ceremonyVerified' = TRUE
  /\ UNCHANGED <<vaultStatus, onChainFunded, inputVer, ackVer, highRisk, net, curGen, inflightGen, inflightNet, preparedNet, phantomViol, staleAckViol, ceremonyGenViol>>

StartPrepare ==
  /\ inflightGen = 0
  /\ IF ceremonyVerified THEN
       /\ inflightGen' = curGen /\ inflightNet' = net /\ UNCHANGED ceremonyGenViol
     ELSE IF ~EnforceFailClosedCeremonyAndGen THEN
       /\ inflightGen' = curGen /\ inflightNet' = net /\ ceremonyGenViol' = TRUE
     ELSE UNCHANGED vars
  /\ UNCHANGED <<vaultStatus, onChainFunded, inputVer, ackVer, highRisk, net, ceremonyVerified, curGen, preparedNet, phantomViol, staleAckViol>>

SwitchNetwork ==
  /\ curGen = 1 /\ net = "base"
  /\ net' = "eth" /\ curGen' = 2 /\ preparedNet' = "none"
  /\ UNCHANGED <<vaultStatus, onChainFunded, inputVer, ackVer, highRisk, ceremonyVerified, inflightGen, inflightNet, phantomViol, staleAckViol, ceremonyGenViol>>

FinishPrepare ==
  /\ inflightGen > 0
  /\ IF EnforceFailClosedCeremonyAndGen THEN
       IF inflightGen = curGen /\ inflightNet = net /\ ceremonyVerified THEN
         /\ preparedNet' = inflightNet /\ inflightGen' = 0 /\ inflightNet' = "none" /\ UNCHANGED ceremonyGenViol
       ELSE /\ inflightGen' = 0 /\ inflightNet' = "none" /\ UNCHANGED <<preparedNet, ceremonyGenViol>>
     ELSE
       /\ preparedNet' = inflightNet /\ inflightGen' = 0 /\ inflightNet' = "none"
       /\ ceremonyGenViol' = (ceremonyGenViol \/ inflightNet /= net \/ ~ceremonyVerified)
  /\ UNCHANGED <<vaultStatus, onChainFunded, inputVer, ackVer, highRisk, net, ceremonyVerified, curGen, phantomViol, staleAckViol>>

Next ==
  \/ AllocateEphemeral \/ ExecuteFundingTx
  \/ AckRisk \/ EditAmountOrRecipient \/ SubmitWithRiskCheck
  \/ VerifyCeremony \/ StartPrepare \/ SwitchNetwork \/ FinishPrepare

Spec == Init /\ [][Next]_vars

NoPhantomFundedVault == ~phantomViol /\ (vaultStatus = "funded" => onChainFunded)
NoSubmitWithStaleRiskAck == ~staleAckViol
CeremonyFailClosedAndGenMatch == ~ceremonyGenViol /\ (preparedNet /= "none" => preparedNet = net /\ ceremonyVerified)
====
