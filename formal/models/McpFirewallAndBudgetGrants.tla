---- MODULE McpFirewallAndBudgetGrants ----
\* MCPFirewallEngine (JSON-RPC batch, bounded line framing, secret scrub + prompt-injection scan)
\* and PermissionCenter exhausted inference-budget grant retention.
EXTENDS Naturals

CONSTANTS EnforceBatchAndFrameGuard, EnforceDualScrubAndInjectionScan, EnforceRetainExhaustedBudget

FrameKinds == {"none", "batchMutating", "oversizedSplit", "respSecretAndInjection"}
Verdicts == {"idle", "blocked", "forwarded"}

VARIABLES frameKind, reqVerdict, respSecretScrubbed, respInjectionBlocked, budgetRemaining, grantRetained, batchBypassViol, injectionSkipViol, budgetFailOpenViol

vars == <<frameKind, reqVerdict, respSecretScrubbed, respInjectionBlocked, budgetRemaining, grantRetained, batchBypassViol, injectionSkipViol, budgetFailOpenViol>>

TypeOK ==
  /\ frameKind \in FrameKinds /\ reqVerdict \in Verdicts
  /\ respSecretScrubbed \in BOOLEAN /\ respInjectionBlocked \in BOOLEAN
  /\ budgetRemaining \in {0, 1} /\ grantRetained \in BOOLEAN
  /\ batchBypassViol \in BOOLEAN /\ injectionSkipViol \in BOOLEAN /\ budgetFailOpenViol \in BOOLEAN

Init ==
  /\ frameKind = "none" /\ reqVerdict = "idle"
  /\ respSecretScrubbed = FALSE /\ respInjectionBlocked = FALSE
  /\ budgetRemaining = 1 /\ grantRetained = TRUE
  /\ batchBypassViol = FALSE /\ injectionSkipViol = FALSE /\ budgetFailOpenViol = FALSE

InspectBatchRequest ==
  /\ frameKind = "none" /\ reqVerdict = "idle"
  /\ frameKind' = "batchMutating"
  /\ IF EnforceBatchAndFrameGuard THEN /\ reqVerdict' = "blocked" /\ UNCHANGED batchBypassViol
     ELSE /\ reqVerdict' = "forwarded" /\ batchBypassViol' = TRUE
  /\ UNCHANGED <<respSecretScrubbed, respInjectionBlocked, budgetRemaining, grantRetained, injectionSkipViol, budgetFailOpenViol>>

InspectOversizedSplitFrame ==
  /\ frameKind = "none" /\ reqVerdict = "idle"
  /\ frameKind' = "oversizedSplit"
  /\ IF EnforceBatchAndFrameGuard THEN /\ reqVerdict' = "blocked" /\ UNCHANGED batchBypassViol
     ELSE /\ reqVerdict' = "forwarded" /\ batchBypassViol' = TRUE
  /\ UNCHANGED <<respSecretScrubbed, respInjectionBlocked, budgetRemaining, grantRetained, injectionSkipViol, budgetFailOpenViol>>

InspectDualServerResponse ==
  /\ frameKind = "none" /\ reqVerdict = "idle"
  /\ frameKind' = "respSecretAndInjection" /\ respSecretScrubbed' = TRUE
  /\ IF EnforceDualScrubAndInjectionScan THEN
       /\ respInjectionBlocked' = TRUE /\ reqVerdict' = "blocked" /\ UNCHANGED injectionSkipViol
     ELSE
       /\ respInjectionBlocked' = FALSE /\ reqVerdict' = "forwarded" /\ injectionSkipViol' = TRUE
  /\ UNCHANGED <<budgetRemaining, grantRetained, batchBypassViol, budgetFailOpenViol>>

ResetFrame ==
  /\ frameKind /= "none"
  /\ frameKind' = "none" /\ reqVerdict' = "idle"
  /\ respSecretScrubbed' = FALSE /\ respInjectionBlocked' = FALSE
  /\ UNCHANGED <<budgetRemaining, grantRetained, batchBypassViol, injectionSkipViol, budgetFailOpenViol>>

ExhaustBudget ==
  /\ budgetRemaining = 1 /\ grantRetained
  /\ budgetRemaining' = 0
  /\ grantRetained' = EnforceRetainExhaustedBudget
  /\ UNCHANGED <<frameKind, reqVerdict, respSecretScrubbed, respInjectionBlocked, batchBypassViol, injectionSkipViol, budgetFailOpenViol>>

EvaluateInferenceBudget ==
  /\ budgetRemaining = 0
  /\ IF grantRetained THEN UNCHANGED vars
     ELSE /\ budgetFailOpenViol' = TRUE
          /\ UNCHANGED <<frameKind, reqVerdict, respSecretScrubbed, respInjectionBlocked, budgetRemaining, grantRetained, batchBypassViol, injectionSkipViol>>

Next ==
  \/ InspectBatchRequest \/ InspectOversizedSplitFrame \/ InspectDualServerResponse
  \/ ResetFrame \/ ExhaustBudget \/ EvaluateInferenceBudget

Spec == Init /\ [][Next]_vars

NoBatchOrSplitFrameBypass == ~batchBypassViol /\ (frameKind \in {"batchMutating", "oversizedSplit"} => reqVerdict /= "forwarded")
SecretScrubNeverSkipsInjectionScan == ~injectionSkipViol /\ (frameKind = "respSecretAndInjection" => respInjectionBlocked)
ExhaustedBudgetNeverFailsOpen == ~budgetFailOpenViol /\ (budgetRemaining = 0 => grantRetained)
====
