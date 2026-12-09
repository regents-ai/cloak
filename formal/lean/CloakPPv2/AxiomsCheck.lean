import CloakPPv2.ValueConservation
import CloakPPv2.SpentNullifierMonotonicity

/-
  Axiom transparency check (verified in CI by `formal/check.py`).
  None of the theorems below may depend on `sorryAx` or custom axioms.
-/

#print axioms CloakPPv2.ValueConservation.three_bound_lt_bn254
#print axioms CloakPPv2.ValueConservation.integer_value_conservation
#print axioms CloakPPv2.ValueConservation.output_label_inheritance
#print axioms CloakPPv2.ValueConservation.zero_value_output_cannot_forge_label
#print axioms CloakPPv2.ValueConservation.per_label_out_le_in
#print axioms CloakPPv2.ValueConservation.binary_field_xor_breaks_integer_addition
#print axioms CloakPPv2.ValueConservation.arithmetic_relation_correspondence

#print axioms CloakPPv2.SpentNullifierMonotonicity.step_spent_monotone
#print axioms CloakPPv2.SpentNullifierMonotonicity.spent_set_monotone
#print axioms CloakPPv2.SpentNullifierMonotonicity.cannot_accept_spent_note
#print axioms CloakPPv2.SpentNullifierMonotonicity.verifier_upgrade_cannot_revive_spent_note
#print axioms CloakPPv2.SpentNullifierMonotonicity.spend_then_upgrade_rejects_replay
#print axioms CloakPPv2.SpentNullifierMonotonicity.domain_changing_nullifier_allows_double_spend
