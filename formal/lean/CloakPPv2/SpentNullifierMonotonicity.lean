/-
  CloakPPv2.SpentNullifierMonotonicity
  ====================================
  Pinned upstream target:
    `0xbow-io/privacy-pools-v2-monorepo@61fac03acd1fc306164ddc234f7fac4147d04493`
    `packages/contracts/src/contracts/PoolVault.sol`
    (`deposit`, `transact`, `ragequit`, `spentNullifiers`, ERC-7201 storage).

  Scope & honesty boundary:
    - Models EVERY value-authorizing entry point (`transact` and `ragequit`),
      root updates (state, keystore, ASP), and `upgradeVerifier` transitions
      over a shared authoritative spent-nullifier set `spent : Nullifier → Prop`.
    - Proves by structural induction that once `NF(n) ∈ S_t` (whether via
      `transact` or `ragequit` under any verifier version), NO reachable future
      state—even after arbitrary root rotations and verifier upgrades—can accept
      another spend or exit of note `n`, PROVIDED `NF(n)` is canonical across
      proof versions.
    - Proves a constructive counterexample showing that changing the nullifier
      domain for an old note across a verifier upgrade allows double-spending
      even when the historical spent set `S_t` is preserved intact.
    - Does NOT prove Solidity-to-Lean extraction, ERC-7201 storage-slot layout
      correctness, or cryptographic collision resistance of Poseidon nullifiers.
-/

namespace CloakPPv2.SpentNullifierMonotonicity

/-- Abstract `PoolVault` state over arbitrary note, nullifier, verifier, and root types. -/
structure VaultState (Note Nullifier VerifierVersion Root : Type) where
  commitments        : Note → Prop
  spent              : Nullifier → Prop
  activeVerifier     : VerifierVersion
  knownStateRoots    : Root → Prop
  knownKeystoreRoots : Root → Prop
  latestAspRoot      : Root

/-- Complete entry-point inventory for `PoolVault` including public `ragequit` and upgrades. -/
inductive VaultAction (Note VerifierVersion Root : Type) where
  | deposit            (n : Note)
  | transact           (n : Note) (stateRoot keystoreRoot aspRoot : Root)
  | ragequit           (n : Note) (keystoreRoot : Root)
  | updateStateRoot    (r : Root)
  | updateKeystoreRoot (r : Root)
  | updateAspRoot      (r : Root)
  | upgradeVerifier    (vNew : VerifierVersion)

/-- Predicate identifying any value-authorizing spend/exit action targeting note `n`. -/
def IsSpendOf {Note VerifierVersion Root : Type} (n : Note) :
    VaultAction Note VerifierVersion Root → Prop
  | .transact m _ _ _ => m = n
  | .ragequit m _     => m = n
  | _                 => False

/--
  Single-step transition relation of `PoolVault` parameterized by a canonical,
  verifier-independent nullifier function `nf : Note → Nullifier`.
  Every spend (`transact`) and public exit (`ragequit`) checks `¬ s.spent (nf n)`
  and atomically inserts `nf n` into `s.spent`; no transition ever removes entries.
-/
inductive Step {Note Nullifier VerifierVersion Root : Type}
    (nf : Note → Nullifier) :
    VaultState Note Nullifier VerifierVersion Root →
    VaultAction Note VerifierVersion Root →
    VaultState Note Nullifier VerifierVersion Root → Prop where
  | deposit {s n} :
      ¬ s.commitments n →
      Step nf s (.deposit n) { s with commitments := fun m => m = n ∨ s.commitments m }
  | transact {s n sr kr ar} :
      s.commitments n →
      s.knownStateRoots sr →
      s.knownKeystoreRoots kr →
      ar = s.latestAspRoot →
      ¬ s.spent (nf n) →
      Step nf s (.transact n sr kr ar) { s with spent := fun x => x = nf n ∨ s.spent x }
  | ragequit {s n kr} :
      s.commitments n →
      s.knownKeystoreRoots kr →
      ¬ s.spent (nf n) →
      Step nf s (.ragequit n kr) { s with spent := fun x => x = nf n ∨ s.spent x }
  | updateStateRoot {s r} :
      Step nf s (.updateStateRoot r) { s with knownStateRoots := fun x => x = r ∨ s.knownStateRoots x }
  | updateKeystoreRoot {s r} :
      Step nf s (.updateKeystoreRoot r) { s with knownKeystoreRoots := fun x => x = r ∨ s.knownKeystoreRoots x }
  | updateAspRoot {s r} :
      Step nf s (.updateAspRoot r) { s with latestAspRoot := r }
  | upgradeVerifier {s vNew} :
      Step nf s (.upgradeVerifier vNew) { s with activeVerifier := vNew }

/-- Reflexive-transitive closure (arbitrary multi-step ledger histories). -/
inductive Reachable {Note Nullifier VerifierVersion Root : Type}
    (nf : Note → Nullifier) :
    VaultState Note Nullifier VerifierVersion Root →
    VaultState Note Nullifier VerifierVersion Root → Prop where
  | refl (s) : Reachable nf s s
  | step {s1 s2 s3 a} :
      Step nf s1 a s2 →
      Reachable nf s2 s3 →
      Reachable nf s1 s3

/-- Single-step monotonicity of `spentNullifiers`. -/
theorem step_spent_monotone {Note Nullifier VerifierVersion Root : Type}
    {nf : Note → Nullifier}
    {s s' : VaultState Note Nullifier VerifierVersion Root}
    {a : VaultAction Note VerifierVersion Root}
    (hStep : Step nf s a s') :
    ∀ x, s.spent x → s'.spent x := by
  cases hStep with
  | deposit _ => intro x hx; exact hx
  | transact _ _ _ _ _ => intro x hx; exact Or.inr hx
  | ragequit _ _ _ => intro x hx; exact Or.inr hx
  | updateStateRoot => intro x hx; exact hx
  | updateKeystoreRoot => intro x hx; exact hx
  | updateAspRoot => intro x hx; exact hx
  | upgradeVerifier => intro x hx; exact hx

/-- Inductive monotonicity of `spentNullifiers` over arbitrary reachable histories. -/
theorem spent_set_monotone {Note Nullifier VerifierVersion Root : Type}
    {nf : Note → Nullifier}
    {s s' : VaultState Note Nullifier VerifierVersion Root}
    (hReach : Reachable nf s s') :
    ∀ x, s.spent x → s'.spent x := by
  induction hReach with
  | refl _ =>
      intro x hx
      exact hx
  | step hStep _ ih =>
      intro x hx
      exact ih x (step_spent_monotone hStep x hx)

/-- No state in which `nf n` is already spent can accept any `transact` or `ragequit` of `n`. -/
theorem cannot_accept_spent_note {Note Nullifier VerifierVersion Root : Type}
    {nf : Note → Nullifier}
    {s : VaultState Note Nullifier VerifierVersion Root}
    {n : Note} {a : VaultAction Note VerifierVersion Root}
    (hSpent : s.spent (nf n))
    (hSpendAction : IsSpendOf n a) :
    ¬ ∃ s', Step nf s a s' := by
  rintro ⟨s', hStep⟩
  cases hStep with
  | transact _ _ _ _ hNotSpent =>
      simp [IsSpendOf] at hSpendAction
      subst hSpendAction
      exact hNotSpent hSpent
  | ragequit _ _ hNotSpent =>
      simp [IsSpendOf] at hSpendAction
      subst hSpendAction
      exact hNotSpent hSpent
  | deposit _ => simp [IsSpendOf] at hSpendAction
  | updateStateRoot => simp [IsSpendOf] at hSpendAction
  | updateKeystoreRoot => simp [IsSpendOf] at hSpendAction
  | updateAspRoot => simp [IsSpendOf] at hSpendAction
  | upgradeVerifier => simp [IsSpendOf] at hSpendAction

/--
  Result 2: Changing the Verifier Cannot Revive a Spent Note.
  If `nf n ∈ s.spent` at time `t`, then in EVERY later reachable state `s'`
  (after arbitrary deposits, root updates, other spends, and `upgradeVerifier`
  transitions), no spend (`transact`) or public exit (`ragequit`) of `n` can succeed.
-/
theorem verifier_upgrade_cannot_revive_spent_note
    {Note Nullifier VerifierVersion Root : Type}
    {nf : Note → Nullifier}
    {s s' : VaultState Note Nullifier VerifierVersion Root}
    {n : Note} {a : VaultAction Note VerifierVersion Root}
    (hSpent : s.spent (nf n))
    (hReach : Reachable nf s s')
    (hSpendAction : IsSpendOf n a) :
    ¬ ∃ s'', Step nf s' a s'' := by
  have hStillSpent : s'.spent (nf n) := spent_set_monotone hReach (nf n) hSpent
  exact cannot_accept_spent_note hStillSpent hSpendAction

/--
  Corollary: Starting from an initial spend (`transact` OR `ragequit`) of note `n`,
  any subsequent verifier upgrade followed by any reachable history still rejects
  spending `n` again.
-/
theorem spend_then_upgrade_rejects_replay
    {Note Nullifier VerifierVersion Root : Type}
    {nf : Note → Nullifier}
    {s0 s1 s2 s3 : VaultState Note Nullifier VerifierVersion Root}
    {n : Note} {aFirst aReplay : VaultAction Note VerifierVersion Root}
    {vNew : VerifierVersion}
    (hFirst : Step nf s0 aFirst s1)
    (hFirstIsSpend : IsSpendOf n aFirst)
    (hUpgrade : Step nf s1 (.upgradeVerifier vNew) s2)
    (hAfter : Reachable nf s2 s3)
    (hReplayIsSpend : IsSpendOf n aReplay) :
    ¬ ∃ s4, Step nf s3 aReplay s4 := by
  have hSpent1 : s1.spent (nf n) := by
    cases hFirst with
    | transact _ _ _ _ _ =>
        simp [IsSpendOf] at hFirstIsSpend
        subst hFirstIsSpend
        exact Or.inl rfl
    | ragequit _ _ _ =>
        simp [IsSpendOf] at hFirstIsSpend
        subst hFirstIsSpend
        exact Or.inl rfl
    | deposit _ => simp [IsSpendOf] at hFirstIsSpend
    | updateStateRoot => simp [IsSpendOf] at hFirstIsSpend
    | updateKeystoreRoot => simp [IsSpendOf] at hFirstIsSpend
    | updateAspRoot => simp [IsSpendOf] at hFirstIsSpend
    | upgradeVerifier => simp [IsSpendOf] at hFirstIsSpend
  have hReach13 : Reachable nf s1 s3 := Reachable.step hUpgrade hAfter
  exact verifier_upgrade_cannot_revive_spent_note hSpent1 hReach13 hReplayIsSpend

/-
  Negative Counterexample: Why Canonical Nullifier Preservation Is Mandatory.
  If a migration mistakenly defines a version-dependent nullifier `nfByVer v n`
  such that `nfByVer v1 n ≠ nfByVer v2 n`, then preserving `s.spent` intact across
  `upgradeVerifier` does NOT stop an attacker from spending the exact same note `n`
  twice (once under `v1` and once under `v2`).
-/

inductive VersionedStep {Note Nullifier VerifierVersion Root : Type}
    (nfByVer : VerifierVersion → Note → Nullifier) :
    VaultState Note Nullifier VerifierVersion Root →
    VaultAction Note VerifierVersion Root →
    VaultState Note Nullifier VerifierVersion Root → Prop where
  | transact {s n sr kr ar} :
      s.commitments n →
      s.knownStateRoots sr →
      s.knownKeystoreRoots kr →
      ar = s.latestAspRoot →
      ¬ s.spent (nfByVer s.activeVerifier n) →
      VersionedStep nfByVer s (.transact n sr kr ar)
        { s with spent := fun x => x = nfByVer s.activeVerifier n ∨ s.spent x }
  | upgradeVerifier {s vNew} :
      VersionedStep nfByVer s (.upgradeVerifier vNew) { s with activeVerifier := vNew }

theorem domain_changing_nullifier_allows_double_spend :
    ∃ (nfByVer : Bool → Unit → Nat)
      (s0 s1 s2 s3 : VaultState Unit Nat Bool Unit),
      nfByVer false () ≠ nfByVer true () ∧
      VersionedStep nfByVer s0 (.transact () () () ()) s1 ∧
      VersionedStep nfByVer s1 (.upgradeVerifier true) s2 ∧
      VersionedStep nfByVer s2 (.transact () () () ()) s3 := by
  let nfByVer : Bool → Unit → Nat := fun v _ => if v then 2 else 1
  let s0 : VaultState Unit Nat Bool Unit :=
    { commitments := fun _ => True
      spent := fun _ => False
      activeVerifier := false
      knownStateRoots := fun _ => True
      knownKeystoreRoots := fun _ => True
      latestAspRoot := () }
  let s1 : VaultState Unit Nat Bool Unit :=
    { s0 with spent := fun x => x = 1 ∨ False }
  let s2 : VaultState Unit Nat Bool Unit :=
    { s1 with activeVerifier := true }
  let s3 : VaultState Unit Nat Bool Unit :=
    { s2 with spent := fun x => x = 2 ∨ (x = 1 ∨ False) }
  refine ⟨nfByVer, s0, s1, s2, s3, ?_, ?_, ?_, ?_⟩
  · decide
  · exact VersionedStep.transact trivial trivial trivial rfl (by simp [s0])
  · exact VersionedStep.upgradeVerifier
  · exact VersionedStep.transact trivial trivial trivial rfl (by simp [s2, s1, nfByVer])

end CloakPPv2.SpentNullifierMonotonicity
