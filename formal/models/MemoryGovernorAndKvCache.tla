---- MODULE MemoryGovernorAndKvCache ----
\* Regents Cloak MemoryGovernor heavy-slot eviction and EncryptedKvCache shred state machine
\* (core/crates/cloak-core/src/memory_governor.rs, encrypted_kv_cache.rs, windows/src-tauri/src/{lib,rewording}.rs).
EXTENDS Naturals

CONSTANTS EnforceSingleAcquireAndEvict, EnforceSweepAll, EnforceNonZeroSealedKey

KvKeys == {"init", "rotated", "zero"}

VARIABLES chatProc, rewriterProc, chatIdle, rewriterIdle, kvKey, overBudgetViol, orphanEvictViol, zeroKeyViol

vars == <<chatProc, rewriterProc, chatIdle, rewriterIdle, kvKey, overBudgetViol, orphanEvictViol, zeroKeyViol>>

TypeOK ==
  /\ chatProc \in BOOLEAN
  /\ rewriterProc \in BOOLEAN
  /\ chatIdle \in BOOLEAN
  /\ rewriterIdle \in BOOLEAN
  /\ kvKey \in KvKeys
  /\ overBudgetViol \in BOOLEAN
  /\ orphanEvictViol \in BOOLEAN
  /\ zeroKeyViol \in BOOLEAN

Init ==
  /\ chatProc = FALSE
  /\ rewriterProc = FALSE
  /\ chatIdle = FALSE
  /\ rewriterIdle = FALSE
  /\ kvKey = "init"
  /\ overBudgetViol = FALSE
  /\ orphanEvictViol = FALSE
  /\ zeroKeyViol = FALSE

StartChat ==
  /\ ~chatProc
  /\ ~rewriterProc
  /\ chatProc' = TRUE
  /\ chatIdle' = FALSE
  /\ UNCHANGED <<rewriterProc, rewriterIdle, kvKey, overBudgetViol, orphanEvictViol, zeroKeyViol>>

AcquireRewriter ==
  /\ ~rewriterProc
  /\ rewriterProc' = TRUE
  /\ rewriterIdle' = FALSE
  /\ IF chatProc THEN
       IF EnforceSingleAcquireAndEvict THEN
         /\ chatProc' = FALSE
         /\ chatIdle' = FALSE
         /\ UNCHANGED overBudgetViol
       ELSE
         /\ overBudgetViol' = TRUE
         /\ UNCHANGED <<chatProc, chatIdle>>
     ELSE UNCHANGED <<chatProc, chatIdle, overBudgetViol>>
  /\ UNCHANGED <<kvKey, orphanEvictViol, zeroKeyViol>>

MarkIdle ==
  /\ (chatProc /\ ~chatIdle) \/ (rewriterProc /\ ~rewriterIdle)
  /\ chatIdle' = IF chatProc THEN TRUE ELSE FALSE
  /\ rewriterIdle' = IF rewriterProc THEN TRUE ELSE FALSE
  /\ UNCHANGED <<chatProc, rewriterProc, kvKey, overBudgetViol, orphanEvictViol, zeroKeyViol>>

SweepIdle ==
  /\ (chatProc /\ chatIdle) \/ (rewriterProc /\ rewriterIdle)
  /\ IF EnforceSweepAll THEN
       /\ chatProc' = IF chatIdle THEN FALSE ELSE chatProc
       /\ rewriterProc' = IF rewriterIdle THEN FALSE ELSE rewriterProc
       /\ chatIdle' = FALSE
       /\ rewriterIdle' = FALSE
       /\ UNCHANGED orphanEvictViol
     ELSE
       /\ IF chatProc /\ chatIdle THEN
            /\ chatProc' = FALSE
            /\ chatIdle' = FALSE
            /\ orphanEvictViol' = rewriterIdle
            /\ UNCHANGED <<rewriterProc, rewriterIdle>>
          ELSE
            /\ rewriterProc' = FALSE
            /\ rewriterIdle' = FALSE
            /\ orphanEvictViol' = TRUE
            /\ UNCHANGED <<chatProc, chatIdle>>
  /\ UNCHANGED <<kvKey, overBudgetViol, zeroKeyViol>>

ShredKvCache ==
  /\ IF EnforceNonZeroSealedKey THEN
       /\ kvKey' = "rotated"
       /\ UNCHANGED zeroKeyViol
     ELSE
       /\ kvKey' = "zero"
       /\ zeroKeyViol' = TRUE
  /\ UNCHANGED <<chatProc, rewriterProc, chatIdle, rewriterIdle, overBudgetViol, orphanEvictViol>>

Next == StartChat \/ AcquireRewriter \/ MarkIdle \/ SweepIdle \/ ShredKvCache

Spec == Init /\ [][Next]_vars

NoDualHeavyOverBudget == ~overBudgetViol /\ ~(chatProc /\ rewriterProc)
NoOrphanedHeavyProcess == ~orphanEvictViol
NoAllZeroSealedKvKey == ~zeroKeyViol /\ kvKey /= "zero"
====
