/-
  CloakPPv2.ValueConservation
  ===========================
  Pinned upstream target:
    `0xbow-io/privacy-pools-v2-monorepo@61fac03acd1fc306164ddc234f7fac4147d04493`
    `packages/circuits/circuits/templates/helpers/ValueConservation.circom`
    specialized to `(nInputs := 1, mOutputs := 2)`.

  Scope & honesty boundary:
    - Proves that the 1x2 Circom range checks (`Num2Bits(128)`), finite-field
      conservation equation (`x ≡ y + z + u (mod BN254_FR)`), per-label
      `LessEqThan(128)` check, and AW-L-01 output-label inheritance imply exact
      integer conservation (`x = y + z + u` in `Nat`) and mandatory label
      inheritance on BOTH outputs (even when an output has zero value).
    - Proves a constructive `GF(2^128)` (XOR) counterexample demonstrating why a
      binary-field `leanPCS` replacement must constrain integer bits/carries
      explicitly rather than using native field addition.
    - Formalizes an abstract sub-relation correspondence `R_PPv2 ↔ R_new`
      between BN254-mod-p constraints and widened 130-bit `BitVec` addition
      (NOT an implemented binary-field carry-witness gate circuit).
    - Does NOT prove Circom-to-Lean extraction, binary-field gate soundness,
      Poseidon collision resistance, or Groth16 / WHIR cryptographic soundness.
-/

namespace CloakPPv2.ValueConservation

/-- Exact BN254 scalar field prime `r` used by Circom / Groth16 in PPv2. -/
def BN254_FR : Nat :=
  21888242871839275222246405745257275088548364400416034343698204186575808495617

/-- `Num2Bits(128)` upper bound (`2^128`) enforced on every input, output, and `amountOut`. -/
def AMOUNT_BOUND : Nat := 2 ^ 128

/--
  Abstract 1-input, 2-output spend assignment corresponding to
  `ValueConservation(1, 2)` in `ValueConservation.circom`.

  Contract convention: `amountOut` (`u`) is the TOTAL public outflow (inclusive
  of any relayer fee paid through that leg). Fees are NOT deducted a second time.
-/
structure Spend1x2 where
  inVal     : Nat
  inLabel   : Nat
  outVal0   : Nat
  outVal1   : Nat
  outLabel0 : Nat
  outLabel1 : Nat
  amountOut : Nat
  deriving DecidableEq, Repr

/-- Models Circom `IsEqual().out` constrained to `{0, 1}`. -/
def eqIndicator (a b : Nat) : Nat :=
  if a = b then 1 else 0

/--
  Direct mathematical encoding of all constraints in `ValueConservation(1, 2)`:
    1. `Num2Bits(128)` range checks on `inVal`, `outVal0`, `outVal1`, `amountOut`.
    2. Global conservation modulo `BN254_FR`: `inVal ≡ outVal0 + outVal1 + amountOut (mod p)`.
    3. Per-label `LessEqThan(128)` conservation for `outIdx = 0` and `outIdx = 1`.
    4. AW-L-01 output-label inheritance (`IsZero(matches).out === 0`) for both outputs.
-/
def ValueConservation1x2Satisfied (tx : Spend1x2) : Prop :=
  -- 1. Self-defending 128-bit range checks (`Num2Bits(128)`)
  tx.inVal < AMOUNT_BOUND ∧
  tx.outVal0 < AMOUNT_BOUND ∧
  tx.outVal1 < AMOUNT_BOUND ∧
  tx.amountOut < AMOUNT_BOUND ∧
  -- 2. Global field conservation (`totalIn === totalOut` in `F_p`)
  tx.inVal % BN254_FR = (tx.outVal0 + tx.outVal1 + tx.amountOut) % BN254_FR ∧
  -- 3. Per-label conservation (`outputAccum[o] <= inputAccum[o]`)
  (tx.outVal0 * eqIndicator tx.outLabel0 tx.outLabel0 +
    tx.outVal1 * eqIndicator tx.outLabel1 tx.outLabel0 ≤
    tx.inVal * eqIndicator tx.inLabel tx.outLabel0) ∧
  (tx.outVal0 * eqIndicator tx.outLabel0 tx.outLabel1 +
    tx.outVal1 * eqIndicator tx.outLabel1 tx.outLabel1 ≤
    tx.inVal * eqIndicator tx.inLabel tx.outLabel1) ∧
  -- 4. Output label inheritance (AW-L-01: `IsZero(matches).out === 0`)
  eqIndicator tx.inLabel tx.outLabel0 ≠ 0 ∧
  eqIndicator tx.inLabel tx.outLabel1 ≠ 0

/-- Helper arithmetic bound: `3 * 2^128 < BN254_FR`, so the RHS never wraps modulo `p`. -/
theorem three_bound_lt_bn254 : 3 * AMOUNT_BOUND < BN254_FR := by
  decide

/--
  Result 1A: Integer Value Conservation.
  For any satisfying 1x2 assignment under `ValueConservation(1, 2)`, the modular
  field equation implies exact integer equality `x = y + z + u` over `Nat`.
-/
theorem integer_value_conservation
    (tx : Spend1x2)
    (h : ValueConservation1x2Satisfied tx) :
    tx.inVal = tx.outVal0 + tx.outVal1 + tx.amountOut := by
  rcases h with ⟨hIn, hOut0, hOut1, hAmt, hMod, _, _, _, _⟩
  have hBound : 3 * AMOUNT_BOUND < BN254_FR := three_bound_lt_bn254
  have hLhsLt : tx.inVal < BN254_FR := by omega
  have hRhsLt : tx.outVal0 + tx.outVal1 + tx.amountOut < BN254_FR := by omega
  rw [Nat.mod_eq_of_lt hLhsLt, Nat.mod_eq_of_lt hRhsLt] at hMod
  exact hMod

/--
  Result 1B: Mandatory Output Label Inheritance (AW-L-01).
  With one input note, BOTH output labels must equal `inLabel`.
-/
theorem output_label_inheritance
    (tx : Spend1x2)
    (h : ValueConservation1x2Satisfied tx) :
    tx.outLabel0 = tx.inLabel ∧ tx.outLabel1 = tx.inLabel := by
  rcases h with ⟨_, _, _, _, _, _, _, hL0, hL1⟩
  unfold eqIndicator at hL0 hL1
  constructor
  · by_cases heq : tx.inLabel = tx.outLabel0
    · exact heq.symm
    · simp [heq] at hL0
  · by_cases heq : tx.inLabel = tx.outLabel1
    · exact heq.symm
    · simp [heq] at hL1

/--
  Result 1C (Negative Case): Zero-Value Output Carrying an Unauthorized Label.
  Even if `outVal1 = 0`, assigning `outLabel1 ≠ inLabel` violates
  `ValueConservation1x2Satisfied` (preventing unauthorized label minting).
-/
theorem zero_value_output_cannot_forge_label
    (tx : Spend1x2)
    (_hZero : tx.outVal1 = 0)
    (hBadLabel : tx.outLabel1 ≠ tx.inLabel) :
    ¬ ValueConservation1x2Satisfied tx := by
  intro hSat
  have ⟨_, hEq⟩ := output_label_inheritance tx hSat
  exact hBadLabel hEq

/-- Corollary: Combined shielded outputs never exceed input value over `Nat`. -/
theorem per_label_out_le_in
    (tx : Spend1x2)
    (h : ValueConservation1x2Satisfied tx) :
    tx.outVal0 + tx.outVal1 ≤ tx.inVal := by
  have hCons := integer_value_conservation tx h
  omega

/--
  Why Binary-Field `leanPCS` Cannot Reuse Raw Field Addition:
  In characteristic-2 fields (`GF(2^k)`), addition is bitwise XOR (`^^^`),
  where `1 + 1 = 0 ≠ 2`. Any binary-field replacement for PPv2 must therefore
  encode amounts using explicit bit/limb representations with carry constraints.
-/
theorem binary_field_xor_breaks_integer_addition :
    ∃ a b : BitVec 128, a.toNat = 1 ∧ b.toNat = 1 ∧ (a ^^^ b).toNat ≠ a.toNat + b.toNat := by
  refine ⟨BitVec.ofNat 128 1, BitVec.ofNat 128 1, ?_, ?_, ?_⟩ <;> decide

/-
  Arithmetic Sub-Relation Correspondence (`R_PPv2 ↔ R_new`):
  Demonstrates the relation-correspondence pattern `R_PPv2(x, w) ↔ R_new(E_x(x), E_w(w))`
  for the 1x2 accounting constraints, mapping canonical 128-bit amounts into 128-bit
  bitvectors evaluated via Lean's widened 130-bit `BitVec` addition (abstract bit-width
  specification, not an implemented binary-field carry-witness circuit).
-/

structure BitEncodedSpend1x2 where
  inValBits     : BitVec 128
  inLabel       : Nat
  outVal0Bits   : BitVec 128
  outVal1Bits   : BitVec 128
  outLabel0     : Nat
  outLabel1     : Nat
  amountOutBits : BitVec 128
  deriving DecidableEq, Repr

/-- Explicit witness encoding `E_w` from `Spend1x2` into 128-bit bitvector limbs. -/
def encodeSpend1x2 (tx : Spend1x2) : BitEncodedSpend1x2 :=
  { inValBits     := BitVec.ofNat 128 tx.inVal
    inLabel       := tx.inLabel
    outVal0Bits   := BitVec.ofNat 128 tx.outVal0
    outVal1Bits   := BitVec.ofNat 128 tx.outVal1
    outLabel0     := tx.outLabel0
    outLabel1     := tx.outLabel1
    amountOutBits := BitVec.ofNat 128 tx.amountOut }

/--
  Replacement abstract bitvector arithmetic relation `R_new` using Lean's widened 130-bit
  `BitVec` addition (no silent wraparound) + explicit label inheritance.
  Note: This is an abstract bitvector specification, NOT an implemented carry-witness gate circuit.
-/
def BitEncodedConservation1x2 (enc : BitEncodedSpend1x2) : Prop :=
  let lhs : BitVec 130 := enc.inValBits.setWidth 130
  let rhs : BitVec 130 :=
    enc.outVal0Bits.setWidth 130 +
    enc.outVal1Bits.setWidth 130 +
    enc.amountOutBits.setWidth 130
  lhs = rhs ∧
  enc.outLabel0 = enc.inLabel ∧
  enc.outLabel1 = enc.inLabel

/--
  Within the declared 128-bit value domain, the original BN254 `ValueConservation(1, 2)`
  relation is logically equivalent to the widened 130-bit `BitVec` specification `R_new`.
-/
theorem arithmetic_relation_correspondence
    (tx : Spend1x2)
    (hIn : tx.inVal < AMOUNT_BOUND)
    (hOut0 : tx.outVal0 < AMOUNT_BOUND)
    (hOut1 : tx.outVal1 < AMOUNT_BOUND)
    (hAmt : tx.amountOut < AMOUNT_BOUND) :
    ValueConservation1x2Satisfied tx ↔ BitEncodedConservation1x2 (encodeSpend1x2 tx) := by
  have hBound : AMOUNT_BOUND = 2 ^ 128 := rfl
  have hSet : ∀ v : Nat, v < 2 ^ 128 → ((BitVec.ofNat 128 v).setWidth 130).toNat = v := by
    intro v hv
    rw [BitVec.toNat_setWidth, BitVec.toNat_ofNat]
    rw [Nat.mod_eq_of_lt hv, Nat.mod_eq_of_lt (by omega : v < 2 ^ 130)]
  constructor
  · intro hSat
    have hEq := integer_value_conservation tx hSat
    have ⟨hL0, hL1⟩ := output_label_inheritance tx hSat
    refine ⟨?_, hL0, hL1⟩
    apply BitVec.eq_of_toNat_eq
    simp only [encodeSpend1x2, BitVec.toNat_add]
    rw [hSet tx.inVal (by omega), hSet tx.outVal0 (by omega),
        hSet tx.outVal1 (by omega), hSet tx.amountOut (by omega)]
    rw [Nat.mod_eq_of_lt (by omega : tx.outVal0 + tx.outVal1 < 2 ^ 130)]
    rw [Nat.mod_eq_of_lt (by omega : tx.outVal0 + tx.outVal1 + tx.amountOut < 2 ^ 130)]
    exact hEq
  · intro ⟨hBits, hL0, hL1⟩
    dsimp only [encodeSpend1x2] at hL0 hL1
    have hNat := congrArg BitVec.toNat hBits
    simp only [encodeSpend1x2, BitVec.toNat_add] at hNat
    rw [hSet tx.inVal (by omega), hSet tx.outVal0 (by omega),
        hSet tx.outVal1 (by omega), hSet tx.amountOut (by omega)] at hNat
    rw [Nat.mod_eq_of_lt (by omega : tx.outVal0 + tx.outVal1 < 2 ^ 130)] at hNat
    rw [Nat.mod_eq_of_lt (by omega : tx.outVal0 + tx.outVal1 + tx.amountOut < 2 ^ 130)] at hNat
    refine ⟨hIn, hOut0, hOut1, hAmt, ?_, ?_, ?_, ?_, ?_⟩
    · exact congrArg (· % BN254_FR) hNat
    · simp only [eqIndicator, hL0, hL1, ↓reduceIte, Nat.mul_one]
      omega
    · simp only [eqIndicator, hL0, hL1, ↓reduceIte, Nat.mul_one]
      omega
    · simp only [eqIndicator, hL0, ↓reduceIte]; decide
    · simp only [eqIndicator, hL1, ↓reduceIte]; decide

end CloakPPv2.ValueConservation
