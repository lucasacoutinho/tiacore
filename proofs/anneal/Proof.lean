module
prelude
public import Expected
import Anneal.MirWp
import Anneal.AiPcc

set_option maxRecDepth 4096

namespace Proof

open Trusted.MirAst Trusted.MirSemantics Anneal.MirWp Anneal.AiPcc Anneal.AiPcc.AutoProve

private theorem returnsExact_of_execProg {idx fuel : Nat} {args : List Val}
    {expected : TerminalOut}
    (h : execProg (entryProgForBody Captured.program idx) fuel { args := args }
      (fun outcome => outcome = expected)) :
    Spec.returnsExact Captured.program idx args expected := by
  have ⟨post, terminates, out, returned, result⟩ :=
    wellFormed_and_spec_of_wp (entryProgForBody Captured.program idx)
      { args := args } fuel (fun outcome => outcome = expected)
      (wpProg_of_execProg h)
  exact ⟨post, terminates, result ▸ returned⟩

private theorem body0_safe : BodyVerified Captured.program 0 Captured.body_0 (fun _ => True) := bodyVerified_of_autoVerifyAcyclic rfl rfl rfl
private theorem body1_safe : BodyVerified Captured.program 1 Captured.body_1 (fun _ => True) := bodyVerified_of_autoVerifyAcyclic rfl rfl rfl
private theorem body2_safe : BodyVerified Captured.program 2 Captured.body_2 (fun _ => True) := bodyVerified_of_autoVerifyAcyclic rfl rfl rfl
private theorem body3_safe : BodyVerified Captured.program 3 Captured.body_3 (fun _ => True) := bodyVerified_of_autoVerifyAcyclic rfl rfl rfl
private theorem body4_safe : BodyVerified Captured.program 4 Captured.body_4 (fun _ => True) := bodyVerified_of_autoVerifyAcyclic rfl rfl rfl
private theorem body5_safe : BodyVerified Captured.program 5 Captured.body_5 (fun _ => True) := bodyVerified_of_autoVerifyAcyclic rfl rfl rfl
private theorem body6_safe : BodyVerified Captured.program 6 Captured.body_6 (fun _ => True) := bodyVerified_of_autoVerifyAcyclic rfl rfl rfl
private theorem body7_safe : BodyVerified Captured.program 7 Captured.body_7 (fun _ => True) := bodyVerified_of_autoVerifyAcyclic rfl rfl rfl
private theorem body8_safe : BodyVerified Captured.program 8 Captured.body_8 (fun _ => True) := bodyVerified_of_autoVerifyAcyclic rfl rfl rfl
private theorem body9_safe : BodyVerified Captured.program 9 Captured.body_9 (fun _ => True) := bodyVerified_of_autoVerifyAcyclic rfl rfl rfl
private theorem body10_safe : BodyVerified Captured.program 10 Captured.body_10 (fun _ => True) := bodyVerified_of_autoVerifyAcyclic rfl rfl rfl
private theorem body11_safe : BodyVerified Captured.program 11 Captured.body_11 (fun _ => True) := bodyVerified_of_autoVerifyAcyclic rfl rfl rfl
private theorem body12_safe : BodyVerified Captured.program 12 Captured.body_12 (fun _ => True) := bodyVerified_of_autoVerifyAcyclic rfl rfl rfl
private theorem body13_safe : BodyVerified Captured.program 13 Captured.body_13 (fun _ => True) := bodyVerified_of_autoVerifyAcyclic rfl rfl rfl
private theorem body14_safe : BodyVerified Captured.program 14 Captured.body_14 (fun _ => True) := bodyVerified_of_autoVerifyAcyclic rfl rfl rfl

private theorem allBodiesSafe :
    ∀ (defId : DefId) (body : Body),
      Trusted.MirSemantics.getElem? Captured.program.bodies defId = some body →
        BodyVerified Captured.program defId body (Spec.specs.safety body.identity) := by
  intro defId body hFound
  match defId with
  | 0 => cases hFound; exact body0_safe
  | 1 => cases hFound; exact body1_safe
  | 2 => cases hFound; exact body2_safe
  | 3 => cases hFound; exact body3_safe
  | 4 => cases hFound; exact body4_safe
  | 5 => cases hFound; exact body5_safe
  | 6 => cases hFound; exact body6_safe
  | 7 => cases hFound; exact body7_safe
  | 8 => cases hFound; exact body8_safe
  | 9 => cases hFound; exact body9_safe
  | 10 => cases hFound; exact body10_safe
  | 11 => cases hFound; exact body11_safe
  | 12 => cases hFound; exact body12_safe
  | 13 => cases hFound; exact body13_safe
  | 14 => cases hFound; exact body14_safe
  | _ + 15 => cases hFound

private theorem proveGate0a : Spec.returnsExact Captured.program 0 [Spec.valBool false, Spec.valBool true, Spec.valBool true, Spec.valBool false, Spec.valBool false, Spec.valBool true, Spec.valBool true, Spec.valBool true] (Spec.retU8 0) :=
  returnsExact_of_execProg (fuel := 256) rfl
private theorem proveGate0b : Spec.returnsExact Captured.program 0 [Spec.valBool false, Spec.valBool true, Spec.valBool true, Spec.valBool true, Spec.valBool true, Spec.valBool true, Spec.valBool true, Spec.valBool true] (Spec.retU8 0) :=
  returnsExact_of_execProg (fuel := 256) rfl
private theorem proveGate1 : Spec.returnsExact Captured.program 0 [Spec.valBool true, Spec.valBool false, Spec.valBool false, Spec.valBool true, Spec.valBool false, Spec.valBool false, Spec.valBool false, Spec.valBool false] (Spec.retU8 1) :=
  returnsExact_of_execProg (fuel := 256) rfl
private theorem proveGate2 : Spec.returnsExact Captured.program 0 [Spec.valBool false, Spec.valBool false, Spec.valBool false, Spec.valBool true, Spec.valBool false, Spec.valBool false, Spec.valBool false, Spec.valBool false] (Spec.retU8 2) :=
  returnsExact_of_execProg (fuel := 256) rfl
private theorem proveGate3 : Spec.returnsExact Captured.program 0 [Spec.valBool false, Spec.valBool true, Spec.valBool false, Spec.valBool true, Spec.valBool false, Spec.valBool false, Spec.valBool false, Spec.valBool false] (Spec.retU8 3) :=
  returnsExact_of_execProg (fuel := 256) rfl
private theorem proveGate4 : Spec.returnsExact Captured.program 0 [Spec.valBool false, Spec.valBool true, Spec.valBool true, Spec.valBool true, Spec.valBool false, Spec.valBool false, Spec.valBool false, Spec.valBool false] (Spec.retU8 4) :=
  returnsExact_of_execProg (fuel := 256) rfl
private theorem proveGate5 : Spec.returnsExact Captured.program 0 [Spec.valBool false, Spec.valBool true, Spec.valBool true, Spec.valBool true, Spec.valBool true, Spec.valBool false, Spec.valBool false, Spec.valBool false] (Spec.retU8 5) :=
  returnsExact_of_execProg (fuel := 256) rfl
private theorem proveGate6 : Spec.returnsExact Captured.program 0 [Spec.valBool false, Spec.valBool true, Spec.valBool true, Spec.valBool true, Spec.valBool true, Spec.valBool true, Spec.valBool false, Spec.valBool false] (Spec.retU8 6) :=
  returnsExact_of_execProg (fuel := 256) rfl
private theorem proveGate7 : Spec.returnsExact Captured.program 0 [Spec.valBool false, Spec.valBool true, Spec.valBool true, Spec.valBool true, Spec.valBool true, Spec.valBool true, Spec.valBool true, Spec.valBool false] (Spec.retU8 7) :=
  returnsExact_of_execProg (fuel := 256) rfl

private theorem proveGate : Spec.gateContract Captured.program :=
  ⟨ proveGate0a, proveGate0b, proveGate1, proveGate2, proveGate3, proveGate4, proveGate5, proveGate6, proveGate7 ⟩

private theorem provePublishPromote : Spec.artifactPublishPromoteContract Captured.program := by
  refine ⟨?_, ?_⟩
  · intro comp part
    cases comp <;> cases part <;> exact returnsExact_of_execProg (fuel := 64) rfl
  · intro rc comp part covComp
    cases rc <;> cases comp <;> cases part <;> cases covComp <;>
      exact returnsExact_of_execProg (fuel := 96) rfl

private theorem proveTrustInt0 : Spec.returnsExact Captured.program 3 [Spec.valBool true, Spec.valBool true, Spec.valBool true, Spec.valBool true, Spec.valBool true, Spec.valBool true] (Spec.retU8 0) :=
  returnsExact_of_execProg (fuel := 256) rfl
private theorem proveTrustInt2 : Spec.returnsExact Captured.program 3 [Spec.valBool false, Spec.valBool false, Spec.valBool false, Spec.valBool false, Spec.valBool false, Spec.valBool false] (Spec.retU8 2) :=
  returnsExact_of_execProg (fuel := 256) rfl
private theorem proveTrustInt3 : Spec.returnsExact Captured.program 3 [Spec.valBool true, Spec.valBool false, Spec.valBool false, Spec.valBool false, Spec.valBool false, Spec.valBool false] (Spec.retU8 3) :=
  returnsExact_of_execProg (fuel := 256) rfl
private theorem proveTrustInt4 : Spec.returnsExact Captured.program 3 [Spec.valBool true, Spec.valBool true, Spec.valBool false, Spec.valBool false, Spec.valBool false, Spec.valBool false] (Spec.retU8 4) :=
  returnsExact_of_execProg (fuel := 256) rfl
private theorem proveTrustInt5 : Spec.returnsExact Captured.program 3 [Spec.valBool true, Spec.valBool true, Spec.valBool true, Spec.valBool false, Spec.valBool false, Spec.valBool false] (Spec.retU8 5) :=
  returnsExact_of_execProg (fuel := 256) rfl
private theorem proveTrustInt6 : Spec.returnsExact Captured.program 3 [Spec.valBool true, Spec.valBool true, Spec.valBool true, Spec.valBool true, Spec.valBool false, Spec.valBool false] (Spec.retU8 6) :=
  returnsExact_of_execProg (fuel := 256) rfl
private theorem proveTrustInt7 : Spec.returnsExact Captured.program 3 [Spec.valBool true, Spec.valBool true, Spec.valBool true, Spec.valBool true, Spec.valBool true, Spec.valBool false] (Spec.retU8 7) :=
  returnsExact_of_execProg (fuel := 256) rfl

private theorem proveTrustVal0 : Spec.returnsExact Captured.program 4 [Spec.valU64 10, Spec.valU64 5, Spec.valU64 20, Spec.valU64 3, Spec.valBool true, Spec.valBool true, Spec.valBool true] (Spec.retU8 0) :=
  returnsExact_of_execProg (fuel := 200) rfl
private theorem proveTrustVal8 : Spec.returnsExact Captured.program 4 [Spec.valU64 10, Spec.valU64 5, Spec.valU64 20, Spec.valU64 3, Spec.valBool false, Spec.valBool true, Spec.valBool true] (Spec.retU8 8) :=
  returnsExact_of_execProg (fuel := 200) rfl
private theorem proveTrustVal9 : Spec.returnsExact Captured.program 4 [Spec.valU64 25, Spec.valU64 5, Spec.valU64 20, Spec.valU64 3, Spec.valBool true, Spec.valBool true, Spec.valBool true] (Spec.retU8 9) :=
  returnsExact_of_execProg (fuel := 200) rfl
private theorem proveTrustVal10 : Spec.returnsExact Captured.program 4 [Spec.valU64 10, Spec.valU64 25, Spec.valU64 20, Spec.valU64 20, Spec.valBool true, Spec.valBool true, Spec.valBool true] (Spec.retU8 10) :=
  returnsExact_of_execProg (fuel := 200) rfl

private theorem proveTrustAge0 : Spec.returnsExact Captured.program 5 [Spec.valU64 10, Spec.valU64 5, Spec.valU64 0, Spec.valU64 0, Spec.valBool false, Spec.valBool false, Spec.valBool false, Spec.valBool false] (Spec.retU8 0) :=
  returnsExact_of_execProg (fuel := 200) rfl
private theorem proveTrustAge11 : Spec.returnsExact Captured.program 5 [Spec.valU64 100, Spec.valU64 10, Spec.valU64 50, Spec.valU64 0, Spec.valBool true, Spec.valBool true, Spec.valBool false, Spec.valBool false] (Spec.retU8 11) :=
  returnsExact_of_execProg (fuel := 200) rfl
private theorem proveTrustAge12 : Spec.returnsExact Captured.program 5 [Spec.valU64 10, Spec.valU64 5, Spec.valU64 0, Spec.valU64 8, Spec.valBool false, Spec.valBool false, Spec.valBool true, Spec.valBool true] (Spec.retU8 12) :=
  returnsExact_of_execProg (fuel := 200) rfl

private theorem proveTrustVer1 : Spec.returnsExact Captured.program 6 [Spec.valBool false, Spec.valBool false, Spec.valU8 0, Spec.valU8 0, Spec.valU8 0, Spec.valBool false, Spec.valBool false, Spec.valBool false, Spec.valBool false] (Spec.retU8 1) :=
  returnsExact_of_execProg (fuel := 256) rfl
private theorem proveTrustVer0u : Spec.returnsExact Captured.program 6 [Spec.valBool false, Spec.valBool true, Spec.valU8 0, Spec.valU8 0, Spec.valU8 0, Spec.valBool false, Spec.valBool false, Spec.valBool false, Spec.valBool false] (Spec.retU8 0) :=
  returnsExact_of_execProg (fuel := 256) rfl
private theorem proveTrustVer5 : Spec.returnsExact Captured.program 6 [Spec.valBool true, Spec.valBool false, Spec.valU8 5, Spec.valU8 9, Spec.valU8 11, Spec.valBool true, Spec.valBool true, Spec.valBool true, Spec.valBool true] (Spec.retU8 5) :=
  returnsExact_of_execProg (fuel := 256) rfl
private theorem proveTrustVer9 : Spec.returnsExact Captured.program 6 [Spec.valBool true, Spec.valBool false, Spec.valU8 0, Spec.valU8 9, Spec.valU8 11, Spec.valBool true, Spec.valBool true, Spec.valBool true, Spec.valBool true] (Spec.retU8 9) :=
  returnsExact_of_execProg (fuel := 256) rfl
private theorem proveTrustVer11 : Spec.returnsExact Captured.program 6 [Spec.valBool true, Spec.valBool false, Spec.valU8 0, Spec.valU8 0, Spec.valU8 11, Spec.valBool true, Spec.valBool true, Spec.valBool true, Spec.valBool true] (Spec.retU8 11) :=
  returnsExact_of_execProg (fuel := 256) rfl
private theorem proveTrustVer13 : Spec.returnsExact Captured.program 6 [Spec.valBool true, Spec.valBool false, Spec.valU8 0, Spec.valU8 0, Spec.valU8 0, Spec.valBool true, Spec.valBool false, Spec.valBool true, Spec.valBool true] (Spec.retU8 13) :=
  returnsExact_of_execProg (fuel := 256) rfl
private theorem proveTrustVer14 : Spec.returnsExact Captured.program 6 [Spec.valBool true, Spec.valBool false, Spec.valU8 0, Spec.valU8 0, Spec.valU8 0, Spec.valBool true, Spec.valBool true, Spec.valBool false, Spec.valBool true] (Spec.retU8 14) :=
  returnsExact_of_execProg (fuel := 256) rfl
private theorem proveTrustVer15 : Spec.returnsExact Captured.program 6 [Spec.valBool true, Spec.valBool false, Spec.valU8 0, Spec.valU8 0, Spec.valU8 0, Spec.valBool true, Spec.valBool true, Spec.valBool true, Spec.valBool false] (Spec.retU8 15) :=
  returnsExact_of_execProg (fuel := 256) rfl
private theorem proveTrustVer0 : Spec.returnsExact Captured.program 6 [Spec.valBool true, Spec.valBool false, Spec.valU8 0, Spec.valU8 0, Spec.valU8 0, Spec.valBool true, Spec.valBool true, Spec.valBool true, Spec.valBool true] (Spec.retU8 0) :=
  returnsExact_of_execProg (fuel := 256) rfl

private theorem proveTrust : Spec.trustContract Captured.program :=
  ⟨ proveTrustInt0, proveTrustInt2, proveTrustInt3, proveTrustInt4, proveTrustInt5, proveTrustInt6, proveTrustInt7,
    proveTrustVal0, proveTrustVal8, proveTrustVal9, proveTrustVal10,
    proveTrustAge0, proveTrustAge11, proveTrustAge12,
    proveTrustVer1, proveTrustVer0u, proveTrustVer5, proveTrustVer9, proveTrustVer11,
    proveTrustVer13, proveTrustVer14, proveTrustVer15, proveTrustVer0 ⟩

private theorem proveReplay : Spec.replayContract Captured.program := by
  intro s hs selItem selGroup
  cases hs with
  | inl h0 =>
    subst h0
    cases selItem <;> cases selGroup <;>
      exact ⟨returnsExact_of_execProg (fuel := 64) rfl, returnsExact_of_execProg (fuel := 64) rfl⟩
  | inr h12 =>
    cases h12 with
    | inl h1 =>
      subst h1
      cases selItem <;> cases selGroup <;>
        exact ⟨returnsExact_of_execProg (fuel := 64) rfl, returnsExact_of_execProg (fuel := 64) rfl⟩
    | inr h2 =>
      subst h2
      cases selItem <;> cases selGroup <;>
        exact ⟨returnsExact_of_execProg (fuel := 64) rfl, returnsExact_of_execProg (fuel := 64) rfl⟩

private theorem proveSuiteAgree : Spec.suiteAgreeContract Captured.program :=
  ⟨ returnsExact_of_execProg (fuel := 128) rfl,
    returnsExact_of_execProg (fuel := 128) rfl,
    returnsExact_of_execProg (fuel := 128) rfl,
    returnsExact_of_execProg (fuel := 128) rfl,
    returnsExact_of_execProg (fuel := 128) rfl ⟩

private theorem proveVerdict : Spec.verdictContract Captured.program :=
  ⟨ returnsExact_of_execProg (fuel := 128) rfl,
    returnsExact_of_execProg (fuel := 128) rfl,
    returnsExact_of_execProg (fuel := 128) rfl,
    returnsExact_of_execProg (fuel := 128) rfl,
    returnsExact_of_execProg (fuel := 128) rfl,
    returnsExact_of_execProg (fuel := 128) rfl,
    returnsExact_of_execProg (fuel := 128) rfl,
    returnsExact_of_execProg (fuel := 128) rfl ⟩

private theorem proveSelectionScalar : Spec.selectionScalarContract Captured.program := by
  refine ⟨?_, ?_⟩
  · intro inCoarse exact anyMember
    cases inCoarse <;> cases exact <;> cases anyMember <;>
      exact returnsExact_of_execProg (fuel := 64) rfl
  · intro isStruct onUnkFull isKnown
    cases isStruct <;> cases onUnkFull <;> cases isKnown <;>
      exact returnsExact_of_execProg (fuel := 96) rfl

private theorem proveCounterDelta : Spec.counterDeltaContract Captured.program :=
  ⟨ returnsExact_of_execProg (fuel := 64) rfl,
    returnsExact_of_execProg (fuel := 64) rfl,
    returnsExact_of_execProg (fuel := 64) rfl,
    returnsExact_of_execProg (fuel := 64) rfl,
    returnsExact_of_execProg (fuel := 64) rfl ⟩

private theorem proveArchiveBudget : Spec.archiveBudgetContract Captured.program :=
  ⟨ returnsExact_of_execProg (fuel := 160) rfl,
    returnsExact_of_execProg (fuel := 160) rfl,
    returnsExact_of_execProg (fuel := 160) rfl,
    returnsExact_of_execProg (fuel := 160) rfl,
    returnsExact_of_execProg (fuel := 160) rfl ⟩

public theorem verify : Expected.claim :=
  ⟨rfl, rfl, rfl, rfl, rfl, rfl, allBodiesSafe,
    ⟨proveGate, provePublishPromote, proveTrust, proveReplay,
     proveSuiteAgree, proveVerdict, proveSelectionScalar,
     proveCounterDelta, proveArchiveBudget⟩⟩

end Proof
