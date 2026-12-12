module
prelude
public import Trusted.MirSemantics

@[expose] public section

namespace Spec

open Trusted.MirAst Trusted.MirSemantics

def valBool (b : Bool) : Val := .bool b
def valU8 (n : Nat) : Val := .scalar ⟨.i8, false, BitVec.ofNat 128 n⟩
def valU64 (n : Nat) : Val := .scalar ⟨.i64, false, BitVec.ofNat 128 n⟩

def retBool (b : Bool) : TerminalOut := .returned ⟨valBool b, ⟨[]⟩⟩
def retU8 (n : Nat) : TerminalOut := .returned ⟨valU8 n, ⟨[]⟩⟩
def retU64 (n : Nat) : TerminalOut := .returned ⟨valU64 n, ⟨[]⟩⟩

/-- Total correctness judgment for a single body invocation returning `expected`. -/
noncomputable def returnsExact (program : Program) (bodyIdx : Nat)
    (args : List Val) (expected : TerminalOut) : Prop :=
  let entry := entryProgForBody program bodyIdx
  let call : Query := { args := args }
  SatisfiesPost entry call (fun outcome => outcome = expected) ∧
    (¬ Diverges entry call) ∧ Behavior entry call expected

/-- Body 0 (`gate_denial`): priority ordering and anti-vacuity matching `proofs/Tia/Gate.lean`. -/
noncomputable def gateContract (program : Program) : Prop :=
  returnsExact program 0 [valBool false, valBool true, valBool true, valBool false, valBool false, valBool true, valBool true, valBool true] (retU8 0) ∧
  returnsExact program 0 [valBool false, valBool true, valBool true, valBool true, valBool true, valBool true, valBool true, valBool true] (retU8 0) ∧
  returnsExact program 0 [valBool true, valBool false, valBool false, valBool true, valBool false, valBool false, valBool false, valBool false] (retU8 1) ∧
  returnsExact program 0 [valBool false, valBool false, valBool false, valBool true, valBool false, valBool false, valBool false, valBool false] (retU8 2) ∧
  returnsExact program 0 [valBool false, valBool true, valBool false, valBool true, valBool false, valBool false, valBool false, valBool false] (retU8 3) ∧
  returnsExact program 0 [valBool false, valBool true, valBool true, valBool true, valBool false, valBool false, valBool false, valBool false] (retU8 4) ∧
  returnsExact program 0 [valBool false, valBool true, valBool true, valBool true, valBool true, valBool false, valBool false, valBool false] (retU8 5) ∧
  returnsExact program 0 [valBool false, valBool true, valBool true, valBool true, valBool true, valBool true, valBool false, valBool false] (retU8 6) ∧
  returnsExact program 0 [valBool false, valBool true, valBool true, valBool true, valBool true, valBool true, valBool true, valBool false] (retU8 7)

/-- Bodies 1 & 2 (`artifact_publishable`, `artifact_promotable`):
complete characterization over all 16 boolean inputs, proving
`promotable → publishable` and `partition → !promotable`. -/
noncomputable def artifactPublishPromoteContract (program : Program) : Prop :=
  (∀ (comp part : Bool),
    returnsExact program 1 [valBool comp, valBool part] (retBool (comp || part))) ∧
  (∀ (rc comp part covComp : Bool),
    let prom := comp && !part && (!rc || covComp)
    returnsExact program 2 [valBool rc, valBool comp, valBool part, valBool covComp]
      (retBool prom))

/-- Bodies 3..=6 (`artifact_trust_integrity`, `artifact_trust_validity`,
`artifact_trust_age`, `artifact_trust_verdict`):
non-echo security laws matching `proofs/Tia/Artifact.lean`:
- unsigned artifacts are denied by default (`1`) and accepted only when `allowUnsigned` (`0`);
- key/signature/digest/identity/runner priority order (`2..=7`);
- integrity (`TRUST_DIGEST_MISMATCH = 5`) outranks expiration (`TRUST_EXPIRED = 9`);
- expiration (`9`) outranks policy age (`11`);
- invalid timestamps fail closed (`TRUST_NOT_YET_VALID = 8`);
- expired (`9`), bad window (`10`), too old (`11`), predates policy (`12`), unpromoted (`13`),
  untrusted producer (`14`), and untrusted source (`15`) are denied;
- a fully valid attestation is accepted (`0`, anti-vacuity). -/
noncomputable def trustContract (program : Program) : Prop :=
  -- Integrity priority checks (body 3)
  returnsExact program 3 [valBool true, valBool true, valBool true, valBool true, valBool true, valBool true] (retU8 0) ∧
  returnsExact program 3 [valBool false, valBool false, valBool false, valBool false, valBool false, valBool false] (retU8 2) ∧
  returnsExact program 3 [valBool true, valBool false, valBool false, valBool false, valBool false, valBool false] (retU8 3) ∧
  returnsExact program 3 [valBool true, valBool true, valBool false, valBool false, valBool false, valBool false] (retU8 4) ∧
  returnsExact program 3 [valBool true, valBool true, valBool true, valBool false, valBool false, valBool false] (retU8 5) ∧
  returnsExact program 3 [valBool true, valBool true, valBool true, valBool true, valBool false, valBool false] (retU8 6) ∧
  returnsExact program 3 [valBool true, valBool true, valBool true, valBool true, valBool true, valBool false] (retU8 7) ∧
  -- Primary validity checks (body 4)
  returnsExact program 4 [valU64 10, valU64 5, valU64 20, valU64 3, valBool true, valBool true, valBool true] (retU8 0) ∧
  returnsExact program 4 [valU64 10, valU64 5, valU64 20, valU64 3, valBool false, valBool true, valBool true] (retU8 8) ∧
  returnsExact program 4 [valU64 25, valU64 5, valU64 20, valU64 3, valBool true, valBool true, valBool true] (retU8 9) ∧
  returnsExact program 4 [valU64 10, valU64 25, valU64 20, valU64 20, valBool true, valBool true, valBool true] (retU8 10) ∧
  -- Policy age and not-before checks (body 5)
  returnsExact program 5 [valU64 10, valU64 5, valU64 0, valU64 0, valBool false, valBool false, valBool false, valBool false] (retU8 0) ∧
  returnsExact program 5 [valU64 100, valU64 10, valU64 50, valU64 0, valBool true, valBool true, valBool false, valBool false] (retU8 11) ∧
  returnsExact program 5 [valU64 10, valU64 5, valU64 0, valU64 8, valBool false, valBool false, valBool true, valBool true] (retU8 12) ∧
  -- Policy verdict composition checks (body 6)
  returnsExact program 6 [valBool false, valBool false, valU8 0, valU8 0, valU8 0, valBool false, valBool false, valBool false, valBool false] (retU8 1) ∧
  returnsExact program 6 [valBool false, valBool true, valU8 0, valU8 0, valU8 0, valBool false, valBool false, valBool false, valBool false] (retU8 0) ∧
  returnsExact program 6 [valBool true, valBool false, valU8 5, valU8 9, valU8 11, valBool true, valBool true, valBool true, valBool true] (retU8 5) ∧
  returnsExact program 6 [valBool true, valBool false, valU8 0, valU8 9, valU8 11, valBool true, valBool true, valBool true, valBool true] (retU8 9) ∧
  returnsExact program 6 [valBool true, valBool false, valU8 0, valU8 0, valU8 11, valBool true, valBool true, valBool true, valBool true] (retU8 11) ∧
  returnsExact program 6 [valBool true, valBool false, valU8 0, valU8 0, valU8 0, valBool true, valBool false, valBool true, valBool true] (retU8 13) ∧
  returnsExact program 6 [valBool true, valBool false, valU8 0, valU8 0, valU8 0, valBool true, valBool true, valBool false, valBool true] (retU8 14) ∧
  returnsExact program 6 [valBool true, valBool false, valU8 0, valU8 0, valU8 0, valBool true, valBool true, valBool true, valBool false] (retU8 15) ∧
  returnsExact program 6 [valBool true, valBool false, valU8 0, valU8 0, valU8 0, valBool true, valBool true, valBool true, valBool true] (retU8 0)

/-- Bodies 7 & 8 (`replayable`, `must_run`):
complete characterization over all cached states `{0, 1, 2}` and selection flags:
failed tests are never replayed, and `replayable` is the exact negation of `must_run`. -/
noncomputable def replayContract (program : Program) : Prop :=
  ∀ (s : Nat), s = 0 ∨ s = 1 ∨ s = 2 →
    ∀ (selItem selGroup : Bool),
      let canReplay := (s != 1) && !selItem && !selGroup
      returnsExact program 7 [valU8 s, valBool selItem, valBool selGroup] (retBool canReplay) ∧
      returnsExact program 8 [valU8 s, valBool selItem, valBool selGroup] (retBool (!canReplay))

/-- Body 9 (`suite_outcome_agree`):
unknown never agrees, unselected failure in full phase is caught, clean carry-over agrees,
out-of-scope suites never agree. -/
noncomputable def suiteAgreeContract (program : Program) : Prop :=
  returnsExact program 9 [valBool false, valU8 0, valBool true, valBool true, valU8 0, valBool true] (retBool true) ∧
  returnsExact program 9 [valBool false, valU8 0, valBool true, valBool true, valU8 1, valBool true] (retBool false) ∧
  returnsExact program 9 [valBool true, valU8 2, valBool true, valBool true, valU8 2, valBool true] (retBool false) ∧
  returnsExact program 9 [valBool true, valU8 1, valBool true, valBool true, valU8 1, valBool true] (retBool true) ∧
  returnsExact program 9 [valBool false, valU8 0, valBool false, valBool true, valU8 0, valBool true] (retBool false)

/-- Body 10 (`verdict_verified`):
verified iff zero missed tests and every active comparison guard holds. -/
noncomputable def verdictContract (program : Program) : Prop :=
  returnsExact program 10 [valU64 0, valBool true, valBool true, valBool true, valBool true, valBool false, valBool false] (retBool true) ∧
  returnsExact program 10 [valU64 0, valBool true, valBool true, valBool true, valBool true, valBool true, valBool true] (retBool true) ∧
  returnsExact program 10 [valU64 1, valBool true, valBool true, valBool true, valBool true, valBool false, valBool true] (retBool false) ∧
  returnsExact program 10 [valU64 0, valBool false, valBool true, valBool true, valBool true, valBool false, valBool true] (retBool false) ∧
  returnsExact program 10 [valU64 0, valBool true, valBool false, valBool true, valBool true, valBool false, valBool true] (retBool false) ∧
  returnsExact program 10 [valU64 0, valBool true, valBool true, valBool false, valBool true, valBool false, valBool true] (retBool false) ∧
  returnsExact program 10 [valU64 0, valBool true, valBool true, valBool true, valBool false, valBool false, valBool true] (retBool false) ∧
  returnsExact program 10 [valU64 0, valBool true, valBool true, valBool true, valBool true, valBool true, valBool false] (retBool false)

/-- Body 11 (`is_residue`) and Body 12 (`change_trip_kind`):
complete characterization over all 8 boolean inputs each. -/
noncomputable def selectionScalarContract (program : Program) : Prop :=
  (∀ (inCoarse exact anyMember : Bool),
    returnsExact program 11 [valBool inCoarse, valBool exact, valBool anyMember]
      (retBool (inCoarse && (!exact || !anyMember)))) ∧
  (∀ (isStruct onUnkFull isKnown : Bool),
    let kind : Nat :=
      if isStruct then 1 else if onUnkFull && !isKnown then 2 else 0
    returnsExact program 12 [valBool isStruct, valBool onUnkFull, valBool isKnown]
      (retU8 kind))

/-- Body 13 (`counter_delta`):
conservation and monotonicity witnesses including 64-bit upper boundary. -/
noncomputable def counterDeltaContract (program : Program) : Prop :=
  returnsExact program 13 [valU64 0, valU64 0] (retU64 0) ∧
  returnsExact program 13 [valU64 10, valU64 42] (retU64 32) ∧
  returnsExact program 13 [valU64 42, valU64 10] (retU64 0) ∧
  returnsExact program 13 [valU64 18446744073709551610, valU64 18446744073709551615] (retU64 5) ∧
  returnsExact program 13 [valU64 18446744073709551615, valU64 0] (retU64 0)

/-- Body 14 (`archive_entry_allowed`):
forged zero-declared oversized entry rejected, ratio bomb rejected, exact ratio
boundary accepted, u64::MAX budget wrap rejected, and clean entry accepted. -/
noncomputable def archiveBudgetContract (program : Program) : Prop :=
  let mib := 1048576
  returnsExact program 14
    [valU64 1, valU64 10000, valU64 (25 * mib), valU64 0, valU64 (20 * mib),
     valU64 0, valU64 (64 * mib), valU64 mib, valU64 500]
    (retBool false) ∧
  returnsExact program 14
    [valU64 1, valU64 10000, valU64 4096, valU64 (4096 * 500 + 1), valU64 (20 * mib),
     valU64 0, valU64 (64 * mib), valU64 mib, valU64 500]
    (retBool false) ∧
  returnsExact program 14
    [valU64 1, valU64 10000, valU64 4096, valU64 (4096 * 500), valU64 (20 * mib),
     valU64 0, valU64 (64 * mib), valU64 mib, valU64 500]
    (retBool true) ∧
  returnsExact program 14
    [valU64 1, valU64 18446744073709551615, valU64 18446744073709551615,
     valU64 18446744073709551615, valU64 18446744073709551615,
     valU64 1, valU64 18446744073709551615, valU64 0, valU64 500]
    (retBool false) ∧
  returnsExact program 14
    [valU64 1, valU64 10000, valU64 2048, valU64 16384, valU64 (20 * mib),
     valU64 0, valU64 (64 * mib), valU64 mib, valU64 500]
    (retBool true)

noncomputable def crateProperty (program : Program) : Prop :=
  gateContract program ∧
  artifactPublishPromoteContract program ∧
  trustContract program ∧
  replayContract program ∧
  suiteAgreeContract program ∧
  verdictContract program ∧
  selectionScalarContract program ∧
  counterDeltaContract program ∧
  archiveBudgetContract program

/-- Whole-crate Anneal specification for `tiacore-scalar`.
`safety` is unconditionally `True`: every function must be safe for all valid scalar inputs. -/
noncomputable def specs : Specs where
  safety := fun _ _ => True
  property := crateProperty

end Spec

end
