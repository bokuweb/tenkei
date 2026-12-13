-- Copyright 2026 The Fuchsia Authors
-- Adapted from cargo-anneal 0.2.0-alpha.18 assets/scalar under LICENSE-MIT.

module
prelude
public import Expected
import Anneal.MirWp

namespace Proof

open Trusted.MirAst Trusted.MirSemantics Anneal.MirWp

theorem execution (inStock reserved : Bool) :
    execProg (entryProgForBody Captured.program 0) 16
      { args := [.bool inStock, .bool reserved] }
      (fun outcome => outcome = Spec.expectedReturn inStock reserved) := by
  cases inStock <;> cases reserved <;> rfl

theorem totalCorrectness (inStock reserved : Bool) :
    Spec.reservation Captured.program inStock reserved := by
  have ⟨post, terminates, out, returned, result⟩ :=
    wellFormed_and_spec_of_wp (entryProgForBody Captured.program 0)
      { args := [.bool inStock, .bool reserved] } 16
      (fun outcome => outcome = Spec.expectedReturn inStock reserved)
      (wpProg_of_execProg (execution inStock reserved))
  exact ⟨post, terminates, result ▸ returned⟩

public theorem verify : Expected.claim := by
  refine ⟨rfl, rfl, rfl, rfl, rfl, rfl, ?_, totalCorrectness⟩
  intro id body found
  cases id with
  | zero =>
      have same : Captured.program.bodies[0] = body := Option.some.inj found
      subst body
      refine ⟨found, rfl, ?_⟩
      intro args valid _
      change checkArgsMatch args [.bool, .bool] = true at valid
      let ⟨v, tail, hArgs, hv, rest⟩ := checkArgsMatch_cons_iff.mp valid
      let ⟨w, endArgs, hTail, hw, empty⟩ := checkArgsMatch_cons_iff.mp rest
      have hEnd := checkArgsMatch_nil_iff.mp empty
      let ⟨inStock, hStock⟩ := checkVal_bool_iff.mp hv
      let ⟨reserved, hReserved⟩ := checkVal_bool_iff.mp hw
      subst hArgs; subst hTail; subst hEnd; subst hStock; subst hReserved
      exact (totalCorrectness inStock reserved).1.1
  | succ id => cases found

end Proof
