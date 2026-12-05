import Lean

/-!
# Which theorem files a mutant can reach

`proofs/mutants.py` builds, for each mutant, only the theorem files that
depend on a definition the mutation changed. This script gives it the two
facts that decides, read from the `.olean` files under `<lib>`
(`.lake/build/lib/lean`):

* `lean --run Depends.lean fingerprint <lib>` prints one line per constant
  of the translation (`Extracted.*`): `F <hash> <name>`. The hash covers
  the constant's whole declaration (kind, shape, universe parameters, type,
  value, recursor rules), with binder names, binder kinds and metadata, so
  two translations give a constant the same line exactly when it elaborated
  to the same declaration. Source positions do not count.
* `lean --run Depends.lean reach <lib>` prints, for every theorem file
  (`Kernel.*`), one line per constant of the translation that a declaration
  of that file refers to, through any chain of declarations of the theorem
  files and of the translation: `R <module> <name>`.

A theorem file with no `R` line naming a changed constant keeps every proof
term the full build of the committed translation checked, over unchanged
definitions. (mutants.py adds what the `.olean` constants do not show:
attributes, the source's frame, added constants and `global_simps`.)
-/
open Lean

/-- The translation's modules. -/
def translated (module : Name) : Bool := (`Extracted).isPrefixOf module

/-- The theorem files. -/
def proved (module : Name) : Bool := (`Kernel).isPrefixOf module

/-- What a constant refers to: its type and value, an inductive type's
constructors, a constructor's type and a recursor's rules. -/
def references (info : ConstantInfo) : Array Name :=
  let used := info.type.getUsedConstants
  let used := match info.value? (allowOpaque := true) with
    | some value => used ++ value.getUsedConstants
    | none => used
  match info with
  | .inductInfo val => used ++ val.ctors.toArray
  | .ctorInfo val => used.push val.induct
  | .recInfo val => val.rules.foldl (fun used rule => used.push rule.ctor ++ rule.rhs.getUsedConstants) used
  | _ => used

/-- A structural hash of a term that misses nothing elaboration could see:
binder names and binder kinds, metadata, universe levels and literals all
count (`Expr.hash` ignores binder names and kinds). Shared subterms are
hashed once, by address: the terms live in the `.olean` regions, which stay
mapped while the script runs. -/
unsafe def exprHash (e : Expr) : StateM (Std.HashMap USize UInt64) UInt64 := do
  let key := ptrAddrUnsafe e
  if let some known := (← get)[key]? then return known
  let combine (tag : UInt64) (parts : List UInt64) : UInt64 := parts.foldl mixHash tag
  let digest ← match e with
    | .bvar i => pure (combine 1 [hash i])
    | .fvar id => pure (combine 2 [hash id.name])
    | .mvar id => pure (combine 3 [hash id.name])
    | .sort u => pure (combine 4 [hash u])
    | .const n us => pure (combine 5 [hash n, hash us])
    | .app f a => do pure (combine 6 [← exprHash f, ← exprHash a])
    | .lam n t b bi => do pure (combine 7 [hash n, hash (toString (repr bi)), ← exprHash t, ← exprHash b])
    | .forallE n t b bi => do pure (combine 8 [hash n, hash (toString (repr bi)), ← exprHash t, ← exprHash b])
    | .letE n t v b nondep => do pure (combine 9 [hash n, hash nondep, ← exprHash t, ← exprHash v, ← exprHash b])
    | .lit l => pure (combine 10 [hash l])
    | .mdata m b => do pure (combine 11 [hash (toString (repr m)), ← exprHash b])
    | .proj s i b => do pure (combine 12 [hash s, hash i, ← exprHash b])
  modify (·.insert key digest)
  return digest

def hints : ReducibilityHints → String
  | .opaque => "opaque"
  | .abbrev => "abbrev"
  | .regular height => s!"regular {height}"

/-- Everything a constant declares besides its terms. -/
def shape : ConstantInfo → String
  | .axiomInfo val => s!"axiom {val.isUnsafe}"
  | .defnInfo val => s!"def {hints val.hints} {repr val.safety} {val.all}"
  | .thmInfo val => s!"theorem {val.all}"
  | .opaqueInfo val => s!"opaque {val.isUnsafe} {val.all}"
  | .quotInfo val => s!"quot {val.kind.ctorIdx}"
  | .inductInfo val => s!"inductive {val.numParams} {val.numIndices} {val.all} {val.ctors} {val.numNested} {val.isRec} {val.isUnsafe} {val.isReflexive}"
  | .ctorInfo val => s!"constructor {val.induct} {val.cidx} {val.numParams} {val.numFields} {val.isUnsafe}"
  | .recInfo val => s!"recursor {val.all} {val.numParams} {val.numIndices} {val.numMotives} {val.numMinors} {val.k} {val.isUnsafe} {val.rules.map fun rule => (rule.ctor, rule.nfields)}"

/-- The constant's whole declaration: its shape, universe parameters, type,
value and, for a recursor, the right-hand sides of its rules. -/
unsafe def fingerprintM (info : ConstantInfo) : StateM (Std.HashMap USize UInt64) UInt64 := do
  let mut digest := mixHash (hash (shape info)) (hash info.levelParams)
  digest := mixHash digest (← exprHash info.type)
  if let some value := info.value? (allowOpaque := true) then
    digest := mixHash digest (← exprHash value)
  if let .recInfo val := info then
    for rule in val.rules do
      digest := mixHash digest (← exprHash rule.rhs)
  return digest

/-- Every constant the `.olean` files of the modules `keep` admits declare,
with its module. The files are read as data: nothing is imported. A module
of the module system has up to three files; all are read. -/
partial def declared (lib : System.FilePath) (keep : Name → Bool) :
    IO (Array (Name × Name × ConstantInfo)) := do
  let rec walk (dir : System.FilePath) (module : Name) (acc : Array (Name × Name × ConstantInfo)) :
      IO (Array (Name × Name × ConstantInfo)) := do
    let mut acc := acc
    for entry in (← dir.readDir).qsort (fun a b => a.fileName < b.fileName) do
      if ← entry.path.isDir then
        acc ← walk entry.path (module.str entry.fileName) acc
      else
        let stem := (entry.fileName.splitOn ".").head!
        let olean := entry.fileName == stem ++ ".olean" || entry.fileName == stem ++ ".olean.server"
          || entry.fileName == stem ++ ".olean.private"
        if olean && keep (module.str stem) then
          let (data, _) ← readModuleData entry.path
          for info in data.constants do
            acc := acc.push (module.str stem, info.name, info)
    return acc
  walk lib .anonymous #[]

unsafe def printFingerprints (lib : System.FilePath) : IO Unit := do
  let mut prints : Std.HashMap Name (Array UInt64) := {}
  let mut seen : Std.HashMap USize UInt64 := {}
  for (_, decl, info) in ← declared lib translated do
    let (digest, seen') := (fingerprintM info).run seen
    seen := seen'
    prints := prints.insert decl ((prints.getD decl #[]).push digest)
  if prints.isEmpty then
    throw <| IO.userError "no constant of the translation was found"
  let lines := prints.toArray.map fun (decl, hashes) =>
    s!"F {(hashes.qsort (· < ·)).foldl mixHash 7} {decl}"
  for line in lines.qsort (· < ·) do
    IO.println line

/-- The translation's constants reachable from `start`. Only declarations of
the theorem files and of the translation are followed: nothing else can refer
to the translation. A name declared in neither (a constant of a dependency, or
one Lean realizes on demand, such as `f.eq_1`) also reaches the name it
extends, so an auxiliary constant stored elsewhere still leads to `f`. -/
def reach (refers : Std.HashMap Name (Array Name)) (inTranslation : NameSet) (start : Array Name) :
    NameSet := Id.run do
  let mut seen : NameSet := {}
  let mut found : NameSet := {}
  let mut todo := start
  while !todo.isEmpty do
    let decl := todo.back!
    todo := todo.pop
    if seen.contains decl then continue
    seen := seen.insert decl
    if inTranslation.contains decl then found := found.insert decl
    match refers[decl]? with
    | some next => todo := todo ++ next
    | none => if !decl.getPrefix.isAnonymous then todo := todo.push decl.getPrefix
  return found

def printReach (lib : System.FilePath) : IO Unit := do
  let mut refers : Std.HashMap Name (Array Name) := {}
  let mut inTranslation : NameSet := {}
  let mut own : Std.HashMap Name (Array Name) := {}
  for (module, decl, info) in ← declared lib (fun module => translated module || proved module) do
    refers := refers.insert decl (refers.getD decl #[] ++ references info)
    if translated module then inTranslation := inTranslation.insert decl
    else own := own.insert module ((own.getD module #[]).push decl)
  if own.isEmpty || inTranslation.isEmpty then
    throw <| IO.userError "the theorem files or the translation were not found"
  let mut lines : Array String := #[]
  for (module, decls) in own.toList do
    lines := lines.push s!"M {module}"
    for decl in (reach refers inTranslation decls).toList do
      lines := lines.push s!"R {module} {decl}"
  for line in lines.qsort (· < ·) do
    IO.println line

unsafe def main : List String → IO UInt32
  | ["fingerprint", lib] => do printFingerprints lib; return 0
  | ["reach", lib] => do printReach lib; return 0
  | _ => do IO.eprintln "usage: Depends.lean (fingerprint | reach) <.lake/build/lib/lean>"; return 2
