---- MODULE CloakDoorFailClosed ----
(***************************************************************************)
(* Regents Cloak CloakDoor Privacy Shield & Local Rewriter fail-closed     *)
(* pipeline (CloakDoor/Door.swift, PrivacyShield.swift, spec REF04).       *)
(*                                                                         *)
(* Every outbound remote request must pass:                                *)
(*   1. Secret Tripwire (hard-blocks PEM/API/JWT/wallet/.env secrets       *)
(*      before any remote transmission or spend reservation).              *)
(*   2. Private-Terms & optional Neural PII masking (`block` default:      *)
(*      neural detector failure MUST fail closed, never treated as clean). *)
(*   3. Local Rewriter (fail-closed: error stops request; NEVER falls back *)
(*      to sending the raw prompt).                                        *)
(*   4. Reply handling: masked aliases may restore in human-facing reply   *)
(*      text ONLY, NEVER inside tool-call arguments.                       *)
(*                                                                         *)
(* Toggle guard constants to reproduce planted failure modes:              *)
(*   FailClosedRewriter = FALSE -> raw fallback sent on rewriter error     *)
(*   FailClosedNeural   = FALSE -> neural error treated as "no PII found"  *)
(*   SafeToolArgs       = FALSE -> aliases restored into tool-call args    *)
(***************************************************************************)
EXTENDS Naturals

CONSTANTS
  FailClosedRewriter,
  FailClosedNeural,
  SafeToolArgs

Stages == {"ingress", "tripwire_ok", "masked", "rewritten", "sent", "replied", "stopped"}

VARIABLES
  stage,               \* current stage of the request
  hasSecret,           \* whether user prompt contains a secret credential
  neuralFailed,        \* whether neural PII detector errored
  rewriterFailed,      \* whether local rewriter errored
  rawSentOnError,      \* ghost bit: TRUE if remote call ran after rewriter failure
  sentAfterNeuralFail, \* ghost bit: TRUE if remote call ran after neural PII failure
  secretEscaped,       \* ghost bit: TRUE if secret reached remote send or spend
  paid,                \* whether remote spend/escrow occurred
  aliasInToolArgs      \* ghost bit: TRUE if reversible alias restored inside tool args

vars == <<
  stage, hasSecret, neuralFailed, rewriterFailed,
  rawSentOnError, sentAfterNeuralFail, secretEscaped, paid, aliasInToolArgs
>>

TypeOK ==
  /\ stage \in Stages
  /\ hasSecret \in BOOLEAN
  /\ neuralFailed \in BOOLEAN
  /\ rewriterFailed \in BOOLEAN
  /\ rawSentOnError \in BOOLEAN
  /\ sentAfterNeuralFail \in BOOLEAN
  /\ secretEscaped \in BOOLEAN
  /\ paid \in BOOLEAN
  /\ aliasInToolArgs \in BOOLEAN

Init ==
  /\ stage = "ingress"
  /\ hasSecret \in BOOLEAN
  /\ neuralFailed = FALSE
  /\ rewriterFailed = FALSE
  /\ rawSentOnError = FALSE
  /\ sentAfterNeuralFail = FALSE
  /\ secretEscaped = FALSE
  /\ paid = FALSE
  /\ aliasInToolArgs = FALSE

\* Step 1: Deterministic Secret Tripwire before masking, rewriting, or payment.
RunTripwire ==
  /\ stage = "ingress"
  /\ IF hasSecret
     THEN stage' = "stopped"
     ELSE stage' = "tripwire_ok"
  /\ UNCHANGED <<hasSecret, neuralFailed, rewriterFailed, rawSentOnError,
                 sentAfterNeuralFail, secretEscaped, paid, aliasInToolArgs>>

\* Step 2a: Privacy Shield masking succeeds cleanly.
MaskClean ==
  /\ stage = "tripwire_ok"
  /\ stage' = "masked"
  /\ UNCHANGED <<hasSecret, neuralFailed, rewriterFailed, rawSentOnError,
                 sentAfterNeuralFail, secretEscaped, paid, aliasInToolArgs>>

\* Step 2b: Neural PII detector errors under `.block` failure policy.
MaskNeuralError ==
  /\ stage = "tripwire_ok"
  /\ neuralFailed' = TRUE
  /\ IF FailClosedNeural
     THEN stage' = "stopped"
     ELSE stage' = "masked"
  /\ UNCHANGED <<hasSecret, rewriterFailed, rawSentOnError, sentAfterNeuralFail,
                 secretEscaped, paid, aliasInToolArgs>>

\* Step 3a: Local Rewriter succeeds cleanly.
RewriteOk ==
  /\ stage = "masked"
  /\ stage' = "rewritten"
  /\ UNCHANGED <<hasSecret, neuralFailed, rewriterFailed, rawSentOnError,
                 sentAfterNeuralFail, secretEscaped, paid, aliasInToolArgs>>

\* Step 3b: Local Rewriter fails (timeout, refusal, malformed JSON).
RewriteError ==
  /\ stage = "masked"
  /\ rewriterFailed' = TRUE
  /\ IF FailClosedRewriter
     THEN stage' = "stopped"
     ELSE stage' = "rewritten"
  /\ UNCHANGED <<hasSecret, neuralFailed, rawSentOnError, sentAfterNeuralFail,
                 secretEscaped, paid, aliasInToolArgs>>

\* Step 4: Reserve payment and transmit over Tor to remote provider.
SendRemote ==
  /\ stage = "rewritten"
  /\ stage' = "sent"
  /\ paid' = TRUE
  /\ rawSentOnError' = (rawSentOnError \/ rewriterFailed)
  /\ sentAfterNeuralFail' = (sentAfterNeuralFail \/ neuralFailed)
  /\ secretEscaped' = (secretEscaped \/ hasSecret)
  /\ UNCHANGED <<hasSecret, neuralFailed, rewriterFailed, aliasInToolArgs>>

\* Step 5: Receive reply containing assistant prose and/or tool calls.
HandleReply(hasToolCalls) ==
  /\ stage = "sent"
  /\ hasToolCalls \in BOOLEAN
  /\ stage' = "replied"
  /\ aliasInToolArgs' = IF (~SafeToolArgs /\ hasToolCalls) THEN TRUE ELSE aliasInToolArgs
  /\ UNCHANGED <<hasSecret, neuralFailed, rewriterFailed, rawSentOnError,
                 sentAfterNeuralFail, secretEscaped, paid>>

Done ==
  /\ stage \in {"stopped", "replied"}
  /\ UNCHANGED vars

Next ==
  \/ RunTripwire
  \/ MaskClean
  \/ MaskNeuralError
  \/ RewriteOk
  \/ RewriteError
  \/ SendRemote
  \/ \E tc \in BOOLEAN : HandleReply(tc)
  \/ Done

Spec == Init /\ [][Next]_vars

\* --- Safety Invariants ---

NoSecretLeakOrSpend ==
  /\ ~secretEscaped
  /\ (hasSecret => ~paid)

NoRawFallbackOnRewriterError ==
  ~rawSentOnError

NeuralPiiFailClosed ==
  ~sentAfterNeuralFail

NoAliasRestoreInToolArgs ==
  ~aliasInToolArgs
====
