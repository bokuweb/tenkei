-- Copyright 2026 The Fuchsia Authors
-- Adapted from cargo-anneal 0.2.0-alpha.18 assets/scalar under LICENSE-MIT.

module
prelude
public import Trusted.MirSemantics

@[expose] public section

namespace Spec

open Trusted.MirAst Trusted.MirSemantics

def expectedReturn (inStock reserved : Bool) : TerminalOut :=
  .returned ⟨.bool (inStock && !reserved), ⟨[]⟩⟩

noncomputable def reservation (program : Program) (inStock reserved : Bool) : Prop :=
  let entry := entryProgForBody program 0
  let call : Query := { args := [.bool inStock, .bool reserved] }
  let expected := expectedReturn inStock reserved
  SatisfiesPost entry call (fun outcome => outcome = expected) ∧
    (¬ Diverges entry call) ∧ Behavior entry call expected

noncomputable def specs : Specs :=
  ⟨fun _ _ => True, fun program => ∀ inStock reserved, reservation program inStock reserved⟩

end Spec

end
