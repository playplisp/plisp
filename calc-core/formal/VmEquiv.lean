/-!
# CalcCore Register-VM Operational Semantics, Equivalence & CADR-0065 Liveness Model

Standalone Lean 4 (Init-only) formalization of the core register-VM in
`calc-core/src/vm.rs` (lines 1322-1570).

Key properties formalized:
1. Runtime values (`Val`) with `Val.heap id` reference-aliasing and register
   liveness counting (`refCount`), modeling CADR-0065 unique-ownership
   preservation (`take` keeps `refCount = 1`; `move` aliases to `refCount = 2`).
2. Exact register-clearing and tick-charging operational semantics for the core
   register, branch, integer fast-path, `recur`, and `ret` instructions.
3. Fuel-bounded total execution (`runSteps`), fuel monotonicity (`runSteps_mono`),
   and existential-fuel terminating program equivalence (`ProgEquiv`,
   `ProgEquivUnder`) that cleanly accommodates length-changing peephole fusions
   and Phase 2 superinstructions.
4. A reusable multi-step window bisimulation (`WindowBisim`) and PC-remapped
   local peephole replacement soundness theorem template
   (`peephole_window_progEquivUnder`, `peephole_window_progEquiv`).
5. Proven baseline peephole and CADR-0065 liveness theorems verified with
   `#print axioms`.
-/

namespace CalcCore.VmEquiv

/-! ## 1. Runtime Values, Registers, and CADR-0065 Reference Liveness -/

abbrev Reg := Nat
abbrev Pc := Nat

inductive Val where
  | nil
  | bool (b : Bool)
  | int (n : Int)
  | heap (id : Nat)
  deriving DecidableEq, Repr, BEq

/-- Matches `vm.rs::truthy`: falsy iff `nil` or `bool false`. -/
def Val.truthy : Val → Bool
  | .nil => false
  | .bool false => false
  | _ => true

abbrev Regs := Nat → Val

def Regs.set (regs : Regs) (r : Nat) (v : Val) : Regs :=
  fun x => if x = r then v else regs x

def Regs.clearRange (regs : Regs) (lo hi : Nat) : Regs :=
  fun x => if lo ≤ x ∧ x < hi then Val.nil else regs x

@[simp]
theorem Regs.set_same (regs : Regs) (r : Nat) (v : Val) :
    (regs.set r v) r = v := by
  simp [Regs.set]

@[simp]
theorem Regs.set_ne (regs : Regs) {r x : Nat} (v : Val) (h : x ≠ r) :
    (regs.set r v) x = regs x := by
  simp [Regs.set, h]

theorem Regs.set_set_same (regs : Regs) (r : Nat) (v1 v2 : Val) :
    (regs.set r v1).set r v2 = regs.set r v2 := by
  funext x
  by_cases h : x = r <;> simp [Regs.set, h]

theorem Regs.set_self_eq (regs : Regs) (r : Nat) :
    regs.set r (regs r) = regs := by
  funext x
  by_cases h : x = r <;> simp [Regs.set, h]

theorem Regs.set_eq_of_eq (regs : Regs) {r : Nat} {v : Val} (h : regs r = v) :
    regs.set r v = regs := by
  subst h
  exact regs.set_self_eq r

theorem Regs.clearRange_in (regs : Regs) {lo hi x : Nat} (h : lo ≤ x ∧ x < hi) :
    (regs.clearRange lo hi) x = Val.nil := by
  simp [Regs.clearRange, h]

theorem Regs.clearRange_out (regs : Regs) {lo hi x : Nat} (h : ¬(lo ≤ x ∧ x < hi)) :
    (regs.clearRange lo hi) x = regs x := by
  simp [Regs.clearRange, h]

/-- Indicator returning `1` when `v = Val.heap id` and `0` otherwise. -/
def isHeapId (id : Nat) : Val → Nat
  | .heap h => if h = id then 1 else 0
  | _ => 0

@[simp]
theorem isHeapId_nil (id : Nat) : isHeapId id .nil = 0 := rfl

@[simp]
theorem isHeapId_bool (id : Nat) (b : Bool) : isHeapId id (.bool b) = 0 := rfl

@[simp]
theorem isHeapId_int (id : Nat) (n : Int) : isHeapId id (.int n) = 0 := rfl

@[simp]
theorem isHeapId_heap_self (id : Nat) : isHeapId id (.heap id) = 1 := by
  simp [isHeapId]

/-- Number of register slots in `0 .. numRegs` holding `Val.heap id`.
    `refCount numRegs regs id = 1` models CADR-0065 unique ownership;
    `refCount numRegs regs id ≥ 2` models aliasing that prevents in-place update. -/
def refCount : Nat → Regs → Nat → Nat
  | 0, _, _ => 0
  | n + 1, regs, id => refCount n regs id + isHeapId id (regs n)

theorem refCount_set_of_ge {numRegs r id : Nat} {regs : Regs} {v : Val}
    (hge : numRegs ≤ r) :
    refCount numRegs (regs.set r v) id = refCount numRegs regs id := by
  induction numRegs with
  | zero => rfl
  | succ n ih =>
    have hne : n ≠ r := by omega
    have hle : n ≤ r := by omega
    simp only [refCount, ih hle, Regs.set_ne regs v hne]

theorem refCount_set_lt {numRegs r id : Nat} {regs : Regs} {v : Val}
    (hlt : r < numRegs) :
    refCount numRegs (regs.set r v) id + isHeapId id (regs r) =
      refCount numRegs regs id + isHeapId id v := by
  induction numRegs with
  | zero => omega
  | succ n ih =>
    by_cases heq : r = n
    · subst heq
      simp only [refCount, Regs.set_same, refCount_set_of_ge (Nat.le_refl r)]
      omega
    · have hlt' : r < n := by omega
      have hne : n ≠ r := fun h => heq h.symm
      simp only [refCount, Regs.set_ne regs v hne]
      have hih := ih hlt'
      omega

theorem isHeapId_le_refCount {numRegs r id : Nat} {regs : Regs} (hlt : r < numRegs) :
    isHeapId id (regs r) ≤ refCount numRegs regs id := by
  induction numRegs with
  | zero => omega
  | succ n ih =>
    by_cases heq : r = n
    · subst heq
      simp only [refCount]
      omega
    · have hlt' : r < n := by omega
      simp only [refCount]
      have hih := ih hlt'
      omega

theorem isHeapId_pair_le_refCount {numRegs r1 r2 id : Nat} {regs : Regs}
    (h1 : r1 < numRegs) (h2 : r2 < numRegs) (hne : r1 ≠ r2) :
    isHeapId id (regs r1) + isHeapId id (regs r2) ≤ refCount numRegs regs id := by
  induction numRegs with
  | zero => omega
  | succ n ih =>
    by_cases hr1 : r1 = n
    · subst hr1
      have h2lt : r2 < r1 := by omega
      have hle := isHeapId_le_refCount (regs := regs) (id := id) h2lt
      simp only [refCount]
      omega
    · by_cases hr2 : r2 = n
      · subst hr2
        have h1lt : r1 < r2 := by omega
        have hle := isHeapId_le_refCount (regs := regs) (id := id) h1lt
        simp only [refCount]
        omega
      · have h1lt : r1 < n := by omega
        have h2lt : r2 < n := by omega
        have hih := ih h1lt h2lt
        simp only [refCount]
        omega

theorem unique_heap_other_zero {numRegs src dst id : Nat} {regs : Regs}
    (huniq : refCount numRegs regs id = 1)
    (hsrc : src < numRegs) (hdst : dst < numRegs) (hne : dst ≠ src)
    (hval : regs src = .heap id) :
    isHeapId id (regs dst) = 0 := by
  have hpair := isHeapId_pair_le_refCount (regs := regs) (id := id) hsrc hdst (Ne.symm hne)
  rw [hval, isHeapId_heap_self, huniq] at hpair
  omega

/-! ## 2. Bytecode Instructions, Fast-Path Arithmetic, Context, and State -/

/-- Integer fast-path operations matching `F_ADD .. F_NEG` in `vm.rs:1323-1339`. -/
inductive FastKind where
  | add
  | sub
  | mul
  | lt
  | gt
  | le
  | ge
  | eq
  | quot
  | rem
  | mod
  | inc
  | dec
  | zero
  | pos
  | neg
  deriving DecidableEq, Repr, BEq

/-- Matches `vm.rs::fast_arity`. -/
def fastArity : FastKind → Nat
  | .inc | .dec | .zero | .pos | .neg => 1
  | _ => 2

def i64Min : Int := -(2 ^ 63 : Int)
def i64Max : Int := (2 ^ 63 : Int) - 1

def checkedI64 (n : Int) : Option Val :=
  if i64Min ≤ n ∧ n ≤ i64Max then some (.int n) else none

/-- Matches `vm.rs::fast` (`1373-1401`), returning `none` on non-integers,
    i64 overflow, or division by zero so the VM falls back to the core row. -/
def evalFast (fk : FastKind) (args : List Val) : Option Val :=
  match fk, args with
  | .inc, [.int x] => checkedI64 (x + 1)
  | .dec, [.int x] => checkedI64 (x - 1)
  | .zero, [.int x] => some (.bool (x == 0))
  | .pos, [.int x] => some (.bool (x > 0))
  | .neg, [.int x] => some (.bool (x < 0))
  | .add, [.int x, .int y] => checkedI64 (x + y)
  | .sub, [.int x, .int y] => checkedI64 (x - y)
  | .mul, [.int x, .int y] => checkedI64 (x * y)
  | .lt, [.int x, .int y] => some (.bool (x < y))
  | .gt, [.int x, .int y] => some (.bool (x > y))
  | .le, [.int x, .int y] => some (.bool (x ≤ y))
  | .ge, [.int x, .int y] => some (.bool (x ≥ y))
  | .eq, [.int x, .int y] => some (.bool (x == y))
  | .quot, [.int x, .int y] =>
    if y == 0 || (x == i64Min && y == -1) then none
    else checkedI64 (Int.tdiv x y)
  | .rem, [.int x, .int y] =>
    if y == 0 || (x == i64Min && y == -1) then none
    else checkedI64 (Int.tmod x y)
  | .mod, [.int x, .int y] =>
    if y == 0 || (x == i64Min && y == -1) then none
    else
      let r := Int.tmod x y
      if r != 0 && ((r < 0) != (y < 0)) then checkedI64 (r + y)
      else checkedI64 r
  | _, _ => none

/-- Core register-VM bytecode instruction subset matching `vm.rs:143-179`. -/
inductive Op where
  | small (d : Nat) (n : Int)
  | const_ (d : Nat) (k : Nat)
  | move (d s : Nat)
  | take (d s : Nat)
  | drop (a b : Nat)
  | jump (t : Nat)
  | test (r : Nat) (flag : Bool) (t : Nat)
  | jumpF (r : Nat) (t : Nat)
  | jumpT (r : Nat) (t : Nat)
  | fast (d : Nat) (fk : FastKind) (b : Nat) (row : Nat)
  | recur (to from_ n : Nat) (t : Nat)
  | ret (r : Nat)
  deriving DecidableEq, Repr, BEq

inductive Err where
  | stepLimit
  | pcOutOfBounds
  | runtime (code : Nat)
  deriving DecidableEq, Repr, BEq

/-- Execution environment context: constant pool, epoch-match flag, core-row
    fallback handler, and optional VM tick limit. -/
structure Ctx where
  consts : Nat → Val
  epochMatches : Bool
  rowFallback : Nat → List Val → Except Err Val
  tickLimit : Option Nat

/-- Machine state: register file, program counter, and accumulated VM ticks. -/
structure State where
  regs : Regs
  pc : Nat
  ticks : Nat

inductive StepResult where
  | cont (st : State)
  | ret (val : Val) (regs : Regs) (ticks : Nat)
  | error (err : Err) (regs : Regs) (ticks : Nat)

/-! ## 3. Single-Step Operational Semantics (`vm.rs:1470-1570`) -/

def readArgs (regs : Regs) (b : Reg) : Nat → List Val
  | 0 => []
  | n + 1 => regs b :: readArgs regs (b + 1) n

/-- Charges 1 VM tick (matching `eval::tick` called in `Op::Recur`). -/
def chargeTick (ctx : Ctx) (ticks : Nat) : Except Err Nat :=
  let next := ticks + 1
  match ctx.tickLimit with
  | some lim => if lim < next then .error .stepLimit else .ok next
  | none => .ok next

/-- Sequential take-then-set move for `Op.recur` (`vm.rs:1561-1564`):
    for `i` in `0 .. n`, clears `from_ + i` to `Val.nil` and writes to `to + i`. -/
def recurMoveLoop (regs : Regs) (to from_ i : Nat) : Nat → Regs
  | 0 => regs
  | k + 1 =>
    let v := regs (from_ + i)
    let r1 := regs.set (from_ + i) .nil
    let r2 := r1.set (to + i) v
    recurMoveLoop r2 to from_ (i + 1) k

def recurMove (regs : Regs) (to from_ n : Nat) : Regs :=
  recurMoveLoop regs to from_ 0 n

/-- Single-instruction transition matching `calc-core/src/vm.rs:1475-1568`. -/
def stepOp (ctx : Ctx) (st : State) : Op → StepResult
  | .small d n =>
    .cont { regs := st.regs.set d (.int n), pc := st.pc + 1, ticks := st.ticks }
  | .const_ d k =>
    .cont { regs := st.regs.set d (ctx.consts k), pc := st.pc + 1, ticks := st.ticks }
  | .move d s =>
    .cont { regs := st.regs.set d (st.regs s), pc := st.pc + 1, ticks := st.ticks }
  | .take d s =>
    let v := st.regs s
    let r1 := st.regs.set s .nil
    let r2 := r1.set d v
    .cont { regs := r2, pc := st.pc + 1, ticks := st.ticks }
  | .drop a b =>
    .cont { regs := st.regs.clearRange a b, pc := st.pc + 1, ticks := st.ticks }
  | .jump t =>
    .cont { regs := st.regs, pc := t, ticks := st.ticks }
  | .test r flag t =>
    let pc' := if (st.regs r).truthy == flag then t else st.pc + 1
    .cont { regs := st.regs.set r .nil, pc := pc', ticks := st.ticks }
  | .jumpF r t =>
    if (st.regs r).truthy then
      .cont { regs := st.regs.set r .nil, pc := st.pc + 1, ticks := st.ticks }
    else
      .cont { regs := st.regs, pc := t, ticks := st.ticks }
  | .jumpT r t =>
    if (st.regs r).truthy then
      .cont { regs := st.regs, pc := t, ticks := st.ticks }
    else
      .cont { regs := st.regs.set r .nil, pc := st.pc + 1, ticks := st.ticks }
  | .fast d fk b row =>
    let n := fastArity fk
    let args := readArgs st.regs b n
    if ctx.epochMatches then
      match evalFast fk args with
      | some v =>
        -- Fast hit: does NOT clear `b .. b + n`, 0 ticks (`vm.rs:1538`)
        .cont { regs := st.regs.set d v, pc := st.pc + 1, ticks := st.ticks }
      | none =>
        match ctx.rowFallback row args with
        | .ok v =>
          -- Fallback ok: clears `b .. b + n` then writes `d := v` (`vm.rs:1823-1824`)
          let r1 := st.regs.clearRange b (b + n)
          .cont { regs := r1.set d v, pc := st.pc + 1, ticks := st.ticks }
        | .error e =>
          -- Fallback error: returns error without clearing arg registers (`vm.rs:1822`)
          .error e st.regs st.ticks
    else
      match ctx.rowFallback row args with
      | .ok v =>
        let r1 := st.regs.clearRange b (b + n)
        .cont { regs := r1.set d v, pc := st.pc + 1, ticks := st.ticks }
      | .error e =>
        .error e st.regs st.ticks
  | .recur to from_ n t =>
    match chargeTick ctx st.ticks with
    | .error e =>
      -- Tick check fails BEFORE mutating any registers (`vm.rs:1560`)
      .error e st.regs (st.ticks + 1)
    | .ok ticks' =>
      .cont { regs := recurMove st.regs to from_ n, pc := t, ticks := ticks' }
  | .ret r =>
    let v := st.regs r
    let regs' := st.regs.set r .nil
    .ret v regs' st.ticks

def step (ctx : Ctx) (prog : Array Op) (st : State) : StepResult :=
  match prog[st.pc]? with
  | none => .error .pcOutOfBounds st.regs st.ticks
  | some op => stepOp ctx st op

/-! ## 4. Fuel-Bounded Execution, Monotonicity, and `ProgEquiv` -/

inductive Outcome where
  | ret (val : Val) (regs : Regs) (ticks : Nat)
  | error (err : Err) (regs : Regs) (ticks : Nat)
  | outOfFuel

/-- Fuel-bounded total VM interpreter. -/
def runSteps : Nat → Ctx → Array Op → State → Outcome
  | 0, _, _, _ => .outOfFuel
  | fuel + 1, ctx, prog, st =>
    match step ctx prog st with
    | .cont st' => runSteps fuel ctx prog st'
    | .ret v regs' ticks' => .ret v regs' ticks'
    | .error e regs' ticks' => .error e regs' ticks'

/-- Fuel monotonicity: once execution reaches a non-`outOfFuel` outcome in `f`
    steps, any larger step budget `f' ≥ f` yields the exact same outcome. -/
theorem runSteps_mono {f f' : Nat} {ctx : Ctx} {prog : Array Op} {st : State}
    (hdone : runSteps f ctx prog st ≠ .outOfFuel) (hle : f ≤ f') :
    runSteps f' ctx prog st = runSteps f ctx prog st := by
  induction f generalizing f' st with
  | zero =>
    simp [runSteps] at hdone
  | succ k ih =>
    cases f' with
    | zero => omega
    | succ k' =>
      simp only [runSteps] at hdone ⊢
      cases hstep : step ctx prog st with
      | cont st' =>
        rw [hstep] at hdone
        exact ih hdone (Nat.le_of_succ_le_succ hle)
      | ret v regs' ticks' => rfl
      | error e regs' ticks' => rfl

/-- Determinism of terminating `runSteps` across distinct fuel budgets. -/
theorem runSteps_det {f1 f2 : Nat} {ctx : Ctx} {prog : Array Op} {st : State}
    {o1 o2 : Outcome}
    (h1 : runSteps f1 ctx prog st = o1) (h1ne : o1 ≠ .outOfFuel)
    (h2 : runSteps f2 ctx prog st = o2) (h2ne : o2 ≠ .outOfFuel) :
    o1 = o2 := by
  by_cases hle : f1 ≤ f2
  · have hm := runSteps_mono (f := f1) (f' := f2) (by rw [h1]; exact h1ne) hle
    rw [h1, h2] at hm
    exact hm.symm
  · have hle' : f2 ≤ f1 := Nat.le_of_not_ge hle
    have hm := runSteps_mono (f := f2) (f' := f1) (by rw [h2]; exact h2ne) hle'
    rw [h1, h2] at hm
    exact hm

/-- Existential-fuel terminating equivalence between two bytecode programs:
    matching return value or error, exact VM `ticks`, and exact final register
    file (including CADR-0065 dead-slot `Val.nil` state), while allowing
    length-changing peephole fusions and superinstructions to take fewer steps. -/
def ProgEquiv (p1 p2 : Array Op) : Prop :=
  ∀ (ctx : Ctx) (st : State), st.pc = 0 →
    ∀ (o : Outcome), o ≠ .outOfFuel →
      ((∃ f, runSteps f ctx p1 st = o) ↔ (∃ f, runSteps f ctx p2 st = o))

/-- Precondition-guarded existential-fuel equivalence (e.g. dead-temporary slots
    initialized to `Val.nil` at function entry as in `vm.rs::enter`). -/
def ProgEquivUnder (P : Ctx → State → Prop) (p1 p2 : Array Op) : Prop :=
  ∀ (ctx : Ctx) (st : State), st.pc = 0 → P ctx st →
    ∀ (o : Outcome), o ≠ .outOfFuel →
      ((∃ f, runSteps f ctx p1 st = o) ↔ (∃ f, runSteps f ctx p2 st = o))

theorem progEquiv_refl (p : Array Op) : ProgEquiv p p :=
  fun _ _ _ _ _ => Iff.rfl

theorem progEquiv_symm {p1 p2 : Array Op} (h : ProgEquiv p1 p2) : ProgEquiv p2 p1 :=
  fun ctx st hpc o hne => (h ctx st hpc o hne).symm

theorem progEquiv_trans {p1 p2 p3 : Array Op}
    (h12 : ProgEquiv p1 p2) (h23 : ProgEquiv p2 p3) : ProgEquiv p1 p3 :=
  fun ctx st hpc o hne => (h12 ctx st hpc o hne).trans (h23 ctx st hpc o hne)

theorem progEquivUnder_refl (P : Ctx → State → Prop) (p : Array Op) :
    ProgEquivUnder P p p :=
  fun _ _ _ _ _ _ => Iff.rfl

theorem progEquivUnder_symm {P : Ctx → State → Prop} {p1 p2 : Array Op}
    (h : ProgEquivUnder P p1 p2) : ProgEquivUnder P p2 p1 :=
  fun ctx st hpc hp o hne => (h ctx st hpc hp o hne).symm

theorem progEquivUnder_trans {P : Ctx → State → Prop} {p1 p2 p3 : Array Op}
    (h12 : ProgEquivUnder P p1 p2) (h23 : ProgEquivUnder P p2 p3) :
    ProgEquivUnder P p1 p3 :=
  fun ctx st hpc hp o hne => (h12 ctx st hpc hp o hne).trans (h23 ctx st hpc hp o hne)

/-! ## 5. Multi-Step Execution & Reusable Local Peephole Soundness Template -/

/-- Exact `k`-step (`k ≥ 1`) execution trace starting from `st` and ending in `r`. -/
inductive ExecN (ctx : Ctx) (prog : Array Op) (r : StepResult) : Nat → State → Prop where
  | one {st} : step ctx prog st = r → ExecN ctx prog r 1 st
  | step {k st st'} :
      step ctx prog st = .cont st' →
      ExecN ctx prog r k st' →
      ExecN ctx prog r (k + 1) st

theorem execN_pos {ctx : Ctx} {prog : Array Op} {k : Nat} {st : State} {r : StepResult}
    (h : ExecN ctx prog r k st) : 0 < k := by
  cases h with
  | one _ => exact Nat.zero_lt_one
  | step _ _ => exact Nat.succ_pos _

theorem runSteps_of_execN_cont {ctx : Ctx} {prog : Array Op} {k f : Nat}
    {st st' : State} {o : Outcome}
    (he : ExecN ctx prog (.cont st') k st) (hr : runSteps f ctx prog st' = o) :
    runSteps (k + f) ctx prog st = o := by
  induction he with
  | one hstep =>
    have hadd : 1 + f = f + 1 := Nat.add_comm 1 f
    rw [hadd]
    simp [runSteps, hstep, hr]
  | @step k' _ _ hstep _ ih =>
    have hadd : k' + 1 + f = (k' + f) + 1 := by omega
    rw [hadd]
    simp [runSteps, hstep, ih]

theorem runSteps_of_execN_ret {ctx : Ctx} {prog : Array Op} {k : Nat}
    {st : State} {v : Val} {regs : Regs} {ticks : Nat}
    (he : ExecN ctx prog (.ret v regs ticks) k st) :
    runSteps k ctx prog st = .ret v regs ticks := by
  induction he with
  | one hstep =>
    simp [runSteps, hstep]
  | step hstep _ ih =>
    simp [runSteps, hstep, ih]

theorem runSteps_of_execN_error {ctx : Ctx} {prog : Array Op} {k : Nat}
    {st : State} {e : Err} {regs : Regs} {ticks : Nat}
    (he : ExecN ctx prog (.error e regs ticks) k st) :
    runSteps k ctx prog st = .error e regs ticks := by
  induction he with
  | one hstep =>
    simp [runSteps, hstep]
  | step hstep _ ih =>
    simp [runSteps, hstep, ih]

theorem execN_cont_split {ctx : Ctx} {prog : Array Op} {k f : Nat}
    {st st' : State} {o : Outcome}
    (he : ExecN ctx prog (.cont st') k st)
    (hrun : runSteps f ctx prog st = o) (hne : o ≠ .outOfFuel) :
    k ≤ f ∧ runSteps (f - k) ctx prog st' = o := by
  induction he generalizing f with
  | one hstep =>
    cases f with
    | zero =>
      simp [runSteps] at hrun
      exact absurd hrun.symm hne
    | succ f' =>
      simp only [runSteps, hstep] at hrun
      exact ⟨Nat.succ_le_succ (Nat.zero_le f'), by simpa using hrun⟩
  | @step k' _ _ hstep _ ih =>
    cases f with
    | zero =>
      simp [runSteps] at hrun
      exact absurd hrun.symm hne
    | succ f' =>
      simp only [runSteps, hstep] at hrun
      obtain ⟨hle, hrem⟩ := ih hrun
      refine ⟨Nat.succ_le_succ hle, ?_⟩
      have hsub : f' + 1 - (k' + 1) = f' - k' := by omega
      rw [hsub]
      exact hrem

theorem execN_ret_eq {ctx : Ctx} {prog : Array Op} {k f : Nat}
    {st : State} {v : Val} {regs : Regs} {ticks : Nat} {o : Outcome}
    (he : ExecN ctx prog (.ret v regs ticks) k st)
    (hrun : runSteps f ctx prog st = o) (hne : o ≠ .outOfFuel) :
    o = .ret v regs ticks := by
  have hk := runSteps_of_execN_ret he
  exact runSteps_det hrun hne hk (by intro hc; cases hc)

theorem execN_error_eq {ctx : Ctx} {prog : Array Op} {k f : Nat}
    {st : State} {e : Err} {regs : Regs} {ticks : Nat} {o : Outcome}
    (he : ExecN ctx prog (.error e regs ticks) k st)
    (hrun : runSteps f ctx prog st = o) (hne : o ≠ .outOfFuel) :
    o = .error e regs ticks := by
  have hk := runSteps_of_execN_error he
  exact runSteps_det hrun hne hk (by intro hc; cases hc)

/-- A single lockstep window simulation match between `(p1, s1)` and `(p2, s2)`
    in `k1 ≥ 1` and `k2 ≥ 1` steps. -/
inductive WindowMatch (ctx : Ctx) (p1 p2 : Array Op)
    (R : State → State → Prop) (s1 s2 : State) : Prop where
  | cont (k1 k2 : Nat) (s1' s2' : State) :
      ExecN ctx p1 (.cont s1') k1 s1 →
      ExecN ctx p2 (.cont s2') k2 s2 →
      R s1' s2' →
      WindowMatch ctx p1 p2 R s1 s2
  | ret (k1 k2 : Nat) (v : Val) (regs : Regs) (ticks : Nat) :
      ExecN ctx p1 (.ret v regs ticks) k1 s1 →
      ExecN ctx p2 (.ret v regs ticks) k2 s2 →
      WindowMatch ctx p1 p2 R s1 s2
  | error (k1 k2 : Nat) (e : Err) (regs : Regs) (ticks : Nat) :
      ExecN ctx p1 (.error e regs ticks) k1 s1 →
      ExecN ctx p2 (.error e regs ticks) k2 s2 →
      WindowMatch ctx p1 p2 R s1 s2

/-- Symmetric multi-step window bisimulation relation over `p1` and `p2`. -/
def WindowBisim (ctx : Ctx) (p1 p2 : Array Op) (R : State → State → Prop) : Prop :=
  ∀ s1 s2, R s1 s2 → WindowMatch ctx p1 p2 R s1 s2

theorem windowBisim_symm {ctx : Ctx} {p1 p2 : Array Op} {R : State → State → Prop}
    (h : WindowBisim ctx p1 p2 R) :
    WindowBisim ctx p2 p1 (fun s2 s1 => R s1 s2) := by
  intro s2 s1 hR
  cases h s1 s2 hR with
  | cont k1 k2 s1' s2' h1 h2 hR' => exact .cont k2 k1 s2' s1' h2 h1 hR'
  | ret k1 k2 v regs ticks h1 h2 => exact .ret k2 k1 v regs ticks h2 h1
  | error k1 k2 e regs ticks h1 h2 => exact .error k2 k1 e regs ticks h2 h1

/-- Core soundness theorem for multi-step window bisimulation (forward direction):
    any terminating execution of `p1` from `s1` implies a terminating execution of
    `p2` from `s2` with the exact same `Outcome` (including `regs` and `ticks`). -/
theorem windowBisim_forward {ctx : Ctx} {p1 p2 : Array Op} {R : State → State → Prop}
    (hbisim : WindowBisim ctx p1 p2 R) :
    ∀ (f1 : Nat) (s1 s2 : State) (o : Outcome),
      R s1 s2 → o ≠ .outOfFuel → runSteps f1 ctx p1 s1 = o →
      ∃ f2, runSteps f2 ctx p2 s2 = o := by
  intro f1
  induction f1 using Nat.strongRecOn with
  | ind f1 ih =>
    intro s1 s2 o hR hne hrun
    cases hbisim s1 s2 hR with
    | ret k1 k2 v regs ticks h1 h2 =>
      have ho := execN_ret_eq h1 hrun hne
      subst ho
      exact ⟨k2, runSteps_of_execN_ret h2⟩
    | error k1 k2 e regs ticks h1 h2 =>
      have ho := execN_error_eq h1 hrun hne
      subst ho
      exact ⟨k2, runSteps_of_execN_error h2⟩
    | cont k1 k2 s1' s2' h1 h2 hR' =>
      obtain ⟨hle, hrem⟩ := execN_cont_split h1 hrun hne
      have hk1pos : 0 < k1 := execN_pos h1
      have hlt : f1 - k1 < f1 := by omega
      obtain ⟨f2', hf2'⟩ := ih (f1 - k1) hlt s1' s2' o hR' hne hrem
      exact ⟨k2 + f2', runSteps_of_execN_cont h2 hf2'⟩

/-- Bidirectional existential-fuel equivalence from `WindowBisim`. -/
theorem windowBisim_iff {ctx : Ctx} {p1 p2 : Array Op} {R : State → State → Prop}
    (hbisim : WindowBisim ctx p1 p2 R) {s1 s2 : State} (hR : R s1 s2)
    (o : Outcome) (hne : o ≠ .outOfFuel) :
    (∃ f1, runSteps f1 ctx p1 s1 = o) ↔ (∃ f2, runSteps f2 ctx p2 s2 = o) := by
  constructor
  · rintro ⟨f1, hf1⟩
    exact windowBisim_forward hbisim f1 s1 s2 o hR hne hf1
  · rintro ⟨f2, hf2⟩
    exact windowBisim_forward (windowBisim_symm hbisim) f2 s2 s1 o hR hne hf2

/-! ### Reusable PC-Remapped Local Peephole / Superinstruction Window Template -/

/-- PC remapping when replacing a window `[wStart, wStart + len1)` of length `len1`
    with a window `[wStart, wStart + len2)` of length `len2`. -/
def remapPc (wStart len1 len2 : Nat) (pc : Nat) : Nat :=
  if pc ≤ wStart then pc else pc - len1 + len2

/-- PCs that are NOT interior to the replaced window `(wStart, wStart + len1)`. -/
def outsideWindow (wStart len1 : Nat) (pc : Nat) : Prop :=
  pc ≤ wStart ∨ wStart + len1 ≤ pc

/-- Remap all branch/recur PC targets in an instruction using `f`. -/
def remapOp (f : Nat → Nat) : Op → Op
  | .jump t => .jump (f t)
  | .test r flag t => .test r flag (f t)
  | .jumpF r t => .jumpF r (f t)
  | .jumpT r t => .jumpT r (f t)
  | .recur to from_ n t => .recur to from_ n (f t)
  | op => op

/-- Asserts that any jump target of an instruction satisfies `valid`. -/
@[simp]
def opTargetsValid (valid : Nat → Prop) : Op → Prop
  | .jump t => valid t
  | .test _ _ t => valid t
  | .jumpF _ t => valid t
  | .jumpT _ t => valid t
  | .recur _ _ _ t => valid t
  | _ => True

theorem remapPc_zero (wStart len1 len2 : Nat) :
    remapPc wStart len1 len2 0 = 0 := by
  simp [remapPc]

theorem remapPc_wStart (wStart len1 len2 : Nat) :
    remapPc wStart len1 len2 wStart = wStart := by
  simp [remapPc]

theorem remapPc_exit {wStart len1 len2 : Nat} (h1 : 1 ≤ len1) :
    remapPc wStart len1 len2 (wStart + len1) = wStart + len2 := by
  unfold remapPc
  have hnot : ¬(wStart + len1 ≤ wStart) := by omega
  simp [hnot]

theorem remapPc_succ_outside {wStart len1 len2 pc : Nat}
    (h1 : 1 ≤ len1) (hout : pc < wStart ∨ wStart + len1 ≤ pc) :
    remapPc wStart len1 len2 (pc + 1) = remapPc wStart len1 len2 pc + 1 := by
  unfold remapPc
  cases hout with
  | inl hlt =>
    have hle1 : pc ≤ wStart := by omega
    have hle2 : pc + 1 ≤ wStart := by omega
    simp [hle1, hle2]
  | inr hge =>
    have hnot1 : ¬(pc ≤ wStart) := by omega
    have hnot2 : ¬(pc + 1 ≤ wStart) := by omega
    simp [hnot1, hnot2]
    omega

theorem outsideWindow_succ {wStart len1 pc : Nat}
    (hout : pc < wStart ∨ wStart + len1 ≤ pc) :
    outsideWindow wStart len1 (pc + 1) := by
  cases hout with
  | inl hlt => exact Or.inl (by omega)
  | inr hge => exact Or.inr (by omega)

/-- Stepping a remapped instruction outside the replaced window preserves
    `(regs, ticks)`, maps exit `pc` via `remapPc`, and stays in `outsideWindow`. -/
theorem stepOp_remap_outside {ctx : Ctx} {wStart len1 len2 : Nat}
    (h1 : 1 ≤ len1) {st : State} {op : Op}
    (hout : st.pc < wStart ∨ wStart + len1 ≤ st.pc)
    (htargets : opTargetsValid (outsideWindow wStart len1) op) :
    let f := remapPc wStart len1 len2
    match stepOp ctx st op with
    | .cont st' =>
      outsideWindow wStart len1 st'.pc ∧
      stepOp ctx { st with pc := f st.pc } (remapOp f op) =
        .cont { st' with pc := f st'.pc }
    | .ret v regs ticks =>
      stepOp ctx { st with pc := f st.pc } (remapOp f op) = .ret v regs ticks
    | .error e regs ticks =>
      stepOp ctx { st with pc := f st.pc } (remapOp f op) = .error e regs ticks := by
  intro f
  have hsucc : f (st.pc + 1) = f st.pc + 1 := remapPc_succ_outside h1 hout
  have hsuccOut : outsideWindow wStart len1 (st.pc + 1) := outsideWindow_succ hout
  cases op with
  | small d n =>
    simp [stepOp, remapOp, hsucc, hsuccOut]
  | const_ d k =>
    simp [stepOp, remapOp, hsucc, hsuccOut]
  | move d s =>
    simp [stepOp, remapOp, hsucc, hsuccOut]
  | take d s =>
    simp [stepOp, remapOp, hsucc, hsuccOut]
  | drop a b =>
    simp [stepOp, remapOp, hsucc, hsuccOut]
  | jump t =>
    simp only [opTargetsValid] at htargets
    simp [stepOp, remapOp, htargets]
  | test r flag t =>
    simp only [opTargetsValid] at htargets
    simp only [stepOp, remapOp]
    by_cases hcond : (st.regs r).truthy == flag
    · simp [hcond, htargets]
    · simp [hcond, hsucc, hsuccOut]
  | jumpF r t =>
    simp only [opTargetsValid] at htargets
    simp only [stepOp, remapOp]
    by_cases hcond : (st.regs r).truthy = true
    · simp [hcond, hsucc, hsuccOut]
    · simp [hcond, htargets]
  | jumpT r t =>
    simp only [opTargetsValid] at htargets
    simp only [stepOp, remapOp]
    by_cases hcond : (st.regs r).truthy = true
    · simp [hcond, htargets]
    · simp [hcond, hsucc, hsuccOut]
  | fast d fk b row =>
    simp only [stepOp, remapOp]
    by_cases hepoch : ctx.epochMatches = true
    · simp only [hepoch, ite_true]
      cases hfast : evalFast fk (readArgs st.regs b (fastArity fk)) with
      | some v =>
        simp [hsucc, hsuccOut]
      | none =>
        cases hfb : ctx.rowFallback row (readArgs st.regs b (fastArity fk)) with
        | ok v => simp [hsucc, hsuccOut]
        | error e => simp
    · simp only [hepoch, Bool.false_eq_true, ite_false]
      cases hfb : ctx.rowFallback row (readArgs st.regs b (fastArity fk)) with
      | ok v => simp [hsucc, hsuccOut]
      | error e => simp
  | recur to from_ n t =>
    simp only [opTargetsValid] at htargets
    simp only [stepOp, remapOp]
    cases htick : chargeTick ctx st.ticks with
    | error e => simp
    | ok ticks' => simp [htargets]
  | ret r =>
    simp [stepOp, remapOp]

/-- Reusable specification for a local, potentially length-changing peephole or
    superinstruction rewrite replacing `[wStart, wStart + len1)` in `p1` with
    `[wStart, wStart + len2)` in `p2`, guarded by an optional state invariant `Inv`. -/
structure PeepholeWindowSpec (ctx : Ctx) (p1 p2 : Array Op)
    (wStart len1 len2 : Nat) (Inv : State → Prop) : Prop where
  hlen1 : 1 ≤ len1
  hlen2 : 1 ≤ len2
  houtside_ops :
    ∀ pc, (pc < wStart ∨ wStart + len1 ≤ pc) →
      p2[remapPc wStart len1 len2 pc]? = (p1[pc]?).map (remapOp (remapPc wStart len1 len2))
  hno_interior_jump :
    ∀ pc op, (pc < wStart ∨ wStart + len1 ≤ pc) →
      p1[pc]? = some op → opTargetsValid (outsideWindow wStart len1) op
  hinv_outside :
    ∀ st st', (st.pc < wStart ∨ wStart + len1 ≤ st.pc) →
      Inv st → step ctx p1 st = .cont st' → Inv st'
  hwindow :
    ∀ st, st.pc = wStart → Inv st →
      WindowMatch ctx p1 p2
        (fun s1 s2 =>
          outsideWindow wStart len1 s1.pc ∧
          s2 = { s1 with pc := remapPc wStart len1 len2 s1.pc } ∧
          Inv s1)
        st { st with pc := remapPc wStart len1 len2 st.pc }

/-- Every valid `PeepholeWindowSpec` induces a `WindowBisim`. -/
theorem peephole_window_bisim {ctx : Ctx} {p1 p2 : Array Op}
    {wStart len1 len2 : Nat} {Inv : State → Prop}
    (spec : PeepholeWindowSpec ctx p1 p2 wStart len1 len2 Inv) :
    WindowBisim ctx p1 p2
      (fun s1 s2 =>
        outsideWindow wStart len1 s1.pc ∧
        s2 = { s1 with pc := remapPc wStart len1 len2 s1.pc } ∧
        Inv s1) := by
  intro s1 s2 ⟨hout, hs2, hinv⟩
  subst hs2
  by_cases hat : s1.pc = wStart
  · exact spec.hwindow s1 hat hinv
  · have hstrict : s1.pc < wStart ∨ wStart + len1 ≤ s1.pc := by
      cases hout with
      | inl hle => exact Or.inl (by omega)
      | inr hge => exact Or.inr hge
    have hop2 := spec.houtside_ops s1.pc hstrict
    cases hop1 : p1[s1.pc]? with
    | none =>
      have hstep1 : step ctx p1 s1 = .error .pcOutOfBounds s1.regs s1.ticks := by
        simp [step, hop1]
      have hstep2 : step ctx p2 { s1 with pc := remapPc wStart len1 len2 s1.pc } =
          .error .pcOutOfBounds s1.regs s1.ticks := by
        simp [step, hop2, hop1]
      exact .error 1 1 .pcOutOfBounds s1.regs s1.ticks (.one hstep1) (.one hstep2)
    | some op =>
      have hvalid := spec.hno_interior_jump s1.pc op hstrict hop1
      have hrem := stepOp_remap_outside (ctx := ctx) (wStart := wStart)
        (len1 := len1) (len2 := len2) spec.hlen1 hstrict hvalid
      cases hso : stepOp ctx s1 op with
      | cont st' =>
        rw [hso] at hrem
        obtain ⟨hout', hso2⟩ := hrem
        have hstep1 : step ctx p1 s1 = .cont st' := by simp [step, hop1, hso]
        have hstep2 : step ctx p2 { s1 with pc := remapPc wStart len1 len2 s1.pc } =
            .cont { st' with pc := remapPc wStart len1 len2 st'.pc } := by
          simp [step, hop2, hop1, hso2]
        have hinv' := spec.hinv_outside s1 st' hstrict hinv hstep1
        exact .cont 1 1 st' { st' with pc := remapPc wStart len1 len2 st'.pc }
          (.one hstep1) (.one hstep2) ⟨hout', rfl, hinv'⟩
      | ret v regs ticks =>
        rw [hso] at hrem
        have hstep1 : step ctx p1 s1 = .ret v regs ticks := by simp [step, hop1, hso]
        have hstep2 : step ctx p2 { s1 with pc := remapPc wStart len1 len2 s1.pc } =
            .ret v regs ticks := by
          simp [step, hop2, hop1, hrem]
        exact .ret 1 1 v regs ticks (.one hstep1) (.one hstep2)
      | error e regs ticks =>
        rw [hso] at hrem
        have hstep1 : step ctx p1 s1 = .error e regs ticks := by simp [step, hop1, hso]
        have hstep2 : step ctx p2 { s1 with pc := remapPc wStart len1 len2 s1.pc } =
            .error e regs ticks := by
          simp [step, hop2, hop1, hrem]
        exact .error 1 1 e regs ticks (.one hstep1) (.one hstep2)

/-- Soundness theorem template for precondition-guarded local peephole /
    superinstruction rewrites (`ProgEquivUnder`). -/
theorem peephole_window_progEquivUnder {p1 p2 : Array Op}
    {wStart len1 len2 : Nat} {Inv : Ctx → State → Prop}
    (hspec : ∀ ctx, PeepholeWindowSpec ctx p1 p2 wStart len1 len2 (Inv ctx)) :
    ProgEquivUnder Inv p1 p2 := by
  intro ctx st hpc hinv o hne
  have hbisim := peephole_window_bisim (hspec ctx)
  have hR : outsideWindow wStart len1 st.pc ∧
      st = { st with pc := remapPc wStart len1 len2 st.pc } ∧ Inv ctx st := by
    refine ⟨Or.inl (by omega), ?_, hinv⟩
    cases st with
    | mk regs pc ticks =>
      simp at hpc
      subst hpc
      simp [remapPc_zero]
  exact windowBisim_iff hbisim hR o hne

/-- Unconditional soundness theorem template for local peephole /
    superinstruction rewrites (`ProgEquiv`). -/
theorem peephole_window_progEquiv {p1 p2 : Array Op}
    {wStart len1 len2 : Nat}
    (hspec : ∀ ctx, PeepholeWindowSpec ctx p1 p2 wStart len1 len2 (fun _ => True)) :
    ProgEquiv p1 p2 := by
  have h := peephole_window_progEquivUnder (Inv := fun _ _ => True) hspec
  intro ctx st hpc o hne
  exact h ctx st hpc trivial o hne

/-! ## 6. Proven Baseline Peephole, Semantics & CADR-0065 Liveness Theorems -/

/-- Baseline Theorem 1a (`small_take_fusion`):
    In any context, executing `[Op.small tmp n, Op.take dst tmp]` from a state
    where `regs tmp = Val.nil` and `dst ≠ tmp` produces the exact same `(regs, ticks)`
    as `[Op.small dst n]`. -/
theorem small_take_fusion {ctx : Ctx} {p1 p2 : Array Op} {pc1 pc2 : Nat}
    {tmp dst : Nat} {n : Int} {st : State}
    (_hne : dst ≠ tmp)
    (htmp : st.regs tmp = .nil)
    (hp1_0 : p1[pc1]? = some (.small tmp n))
    (hp1_1 : p1[pc1 + 1]? = some (.take dst tmp))
    (hp2_0 : p2[pc2]? = some (.small dst n)) :
    ExecN ctx p1 (.cont { regs := st.regs.set dst (.int n), pc := pc1 + 2, ticks := st.ticks })
      2 { st with pc := pc1 } ∧
    ExecN ctx p2 (.cont { regs := st.regs.set dst (.int n), pc := pc2 + 1, ticks := st.ticks })
      1 { st with pc := pc2 } := by
  have hregs : ((st.regs.set tmp (.int n)).set tmp .nil).set dst (.int n) =
      st.regs.set dst (.int n) := by
    rw [Regs.set_set_same, Regs.set_eq_of_eq st.regs htmp]
  have hs1a : step ctx p1 { st with pc := pc1 } =
      .cont { regs := st.regs.set tmp (.int n), pc := pc1 + 1, ticks := st.ticks } := by
    simp [step, hp1_0, stepOp]
  have hs1b : step ctx p1 { regs := st.regs.set tmp (.int n), pc := pc1 + 1, ticks := st.ticks } =
      .cont { regs := st.regs.set dst (.int n), pc := pc1 + 2, ticks := st.ticks } := by
    simp [step, hp1_1, stepOp, hregs]
  have hs2 : step ctx p2 { st with pc := pc2 } =
      .cont { regs := st.regs.set dst (.int n), pc := pc2 + 1, ticks := st.ticks } := by
    simp [step, hp2_0, stepOp]
  exact ⟨.step hs1a (.one hs1b), .one hs2⟩

/-- Baseline Theorem 1b (`small_take_fusion_progEquiv`):
    Full length-changing program equivalence (`3` ops → `2` ops) instantiated via
    the reusable `peephole_window_progEquivUnder` template:
    `#[Op.small 1 n, Op.take 0 1, Op.ret 0]` vs `#[Op.small 0 n, Op.ret 0]`
    from `st.regs 1 = Val.nil`. -/
theorem small_take_fusion_progEquiv (n : Int) :
    ProgEquivUnder (fun _ st => st.regs 1 = .nil)
      #[Op.small 1 n, Op.take 0 1, Op.ret 0]
      #[Op.small 0 n, Op.ret 0] := by
  have hsub := peephole_window_progEquivUnder
    (p1 := #[Op.small 1 n, Op.take 0 1, Op.ret 0])
    (p2 := #[Op.small 0 n, Op.ret 0])
    (wStart := 0) (len1 := 2) (len2 := 1)
    (Inv := fun _ st => st.pc = 0 → st.regs 1 = .nil)
    (by
      intro ctx
      refine
        { hlen1 := by omega
          hlen2 := by omega
          houtside_ops := ?_
          hno_interior_jump := ?_
          hinv_outside := ?_
          hwindow := ?_ }
      · intro pc hout
        have hrem : remapPc 0 2 1 pc = pc - 1 := by
          unfold remapPc
          have hnot : ¬(pc ≤ 0) := by omega
          simp [hnot]
          omega
        rw [hrem]
        cases pc with
        | zero => omega
        | succ k =>
          cases k with
          | zero => omega
          | succ m =>
            cases m with
            | zero => simp [remapOp]
            | succ j =>
              have hb1 : ¬(j + 3 < 3) := by omega
              have hb2 : ¬(j + 2 < 2) := by omega
              simp [hb1, hb2]
      · intro pc op hout hop
        cases pc with
        | zero => omega
        | succ k =>
          cases k with
          | zero => omega
          | succ m =>
            cases m with
            | zero =>
              simp at hop
              subst hop
              trivial
            | succ j =>
              have hb1 : ¬(j + 3 < 3) := by omega
              simp [hb1] at hop
      · intro st st' hout _ hstep
        cases hpc : st.pc with
        | zero => omega
        | succ k =>
          cases k with
          | zero => omega
          | succ m =>
            cases m with
            | zero =>
              simp [step, hpc, stepOp] at hstep
            | succ j =>
              have hb1 : ¬(j + 3 < 3) := by omega
              simp [step, hpc, hb1] at hstep
      · intro st hpc hinv
        have htmp : st.regs 1 = .nil := hinv hpc
        have hwin := small_take_fusion (ctx := ctx)
          (p1 := #[Op.small 1 n, Op.take 0 1, Op.ret 0])
          (p2 := #[Op.small 0 n, Op.ret 0])
          (pc1 := 0) (pc2 := 0) (tmp := 1) (dst := 0) (n := n) (st := st)
          (by decide) htmp (by simp) (by simp) (by simp)
        have hst0 : { st with pc := 0 } = st := by
          cases st; simp at hpc; subst hpc; rfl
        have hrem0 : remapPc 0 2 1 st.pc = 0 := by rw [hpc]; exact remapPc_zero 0 2 1
        rw [hst0] at hwin
        rw [hrem0, hst0]
        refine .cont 2 1
          { regs := st.regs.set 0 (.int n), pc := 2, ticks := st.ticks }
          { regs := st.regs.set 0 (.int n), pc := 1, ticks := st.ticks }
          hwin.1 hwin.2 ?_
        refine ⟨Or.inr (by dsimp only; omega), ?_, ?_⟩
        · simp [remapPc]
        · intro hc; dsimp only at hc; omega)
  intro ctx st hpc hnil o hne
  exact hsub ctx st hpc (fun _ => hnil) o hne

/-- Baseline Theorem 2a (`take_drop_elim`):
    Executing `[Op.take dst src, Op.drop src (src + 1)]` with `dst ≠ src`
    produces the exact same `(regs, ticks)` as `[Op.take dst src]`, because
    `Op.take` already cleared `src` to `Val.nil`. -/
theorem take_drop_elim {ctx : Ctx} {p1 p2 : Array Op} {pc1 pc2 : Nat}
    {dst src : Nat} {st : State}
    (hne : dst ≠ src)
    (hp1_0 : p1[pc1]? = some (.take dst src))
    (hp1_1 : p1[pc1 + 1]? = some (.drop src (src + 1)))
    (hp2_0 : p2[pc2]? = some (.take dst src)) :
    let regs' := (st.regs.set src .nil).set dst (st.regs src)
    ExecN ctx p1 (.cont { regs := regs', pc := pc1 + 2, ticks := st.ticks })
      2 { st with pc := pc1 } ∧
    ExecN ctx p2 (.cont { regs := regs', pc := pc2 + 1, ticks := st.ticks })
      1 { st with pc := pc2 } := by
  intro regs'
  have hdrop : regs'.clearRange src (src + 1) = regs' := by
    funext x
    by_cases hin : src ≤ x ∧ x < src + 1
    · have hx : x = src := by omega
      subst hx
      simp [Regs.clearRange, regs', Regs.set_ne _ _ (Ne.symm hne)]
    · simp [Regs.clearRange, hin]
  have hs1a : step ctx p1 { st with pc := pc1 } =
      .cont { regs := regs', pc := pc1 + 1, ticks := st.ticks } := by
    simp [step, hp1_0, stepOp, regs']
  have hs1b : step ctx p1 { regs := regs', pc := pc1 + 1, ticks := st.ticks } =
      .cont { regs := regs', pc := pc1 + 2, ticks := st.ticks } := by
    simp [step, hp1_1, stepOp, hdrop]
  have hs2 : step ctx p2 { st with pc := pc2 } =
      .cont { regs := regs', pc := pc2 + 1, ticks := st.ticks } := by
    simp [step, hp2_0, stepOp, regs']
  exact ⟨.step hs1a (.one hs1b), .one hs2⟩

/-- Baseline Theorem 2b (`take_drop_elim_progEquiv`):
    Full unconditional `ProgEquiv` eliminating a redundant single-slot `drop`
    after `take`, instantiated via `peephole_window_progEquiv`. -/
theorem take_drop_elim_progEquiv {dst src : Nat} (hne : dst ≠ src) :
    ProgEquiv
      #[Op.take dst src, Op.drop src (src + 1), Op.ret dst]
      #[Op.take dst src, Op.ret dst] := by
  apply peephole_window_progEquiv (wStart := 0) (len1 := 2) (len2 := 1)
  intro ctx
  refine
    { hlen1 := by omega
      hlen2 := by omega
      houtside_ops := ?_
      hno_interior_jump := ?_
      hinv_outside := fun _ _ _ _ _ => trivial
      hwindow := ?_ }
  · intro pc hout
    have hrem : remapPc 0 2 1 pc = pc - 1 := by
      unfold remapPc
      have hnot : ¬(pc ≤ 0) := by omega
      simp [hnot]
      omega
    rw [hrem]
    cases pc with
    | zero => omega
    | succ k =>
      cases k with
      | zero => omega
      | succ m =>
        cases m with
        | zero => simp [remapOp]
        | succ j =>
          have hb1 : ¬(j + 3 < 3) := by omega
          have hb2 : ¬(j + 2 < 2) := by omega
          simp [hb1, hb2]
  · intro pc op hout hop
    cases pc with
    | zero => omega
    | succ k =>
      cases k with
      | zero => omega
      | succ m =>
        cases m with
        | zero =>
          simp at hop
          subst hop
          trivial
        | succ j =>
          have hb1 : ¬(j + 3 < 3) := by omega
          simp [hb1] at hop
  · intro st hpc _
    have hwin := take_drop_elim (ctx := ctx)
      (p1 := #[Op.take dst src, Op.drop src (src + 1), Op.ret dst])
      (p2 := #[Op.take dst src, Op.ret dst])
      (pc1 := 0) (pc2 := 0) (st := st) hne (by simp) (by simp) (by simp)
    have hst0 : { st with pc := 0 } = st := by
      cases st; simp at hpc; subst hpc; rfl
    have hrem0 : remapPc 0 2 1 st.pc = 0 := by rw [hpc]; exact remapPc_zero 0 2 1
    rw [hst0] at hwin
    rw [hrem0, hst0]
    refine .cont 2 1
      { regs := (st.regs.set src .nil).set dst (st.regs src), pc := 2, ticks := st.ticks }
      { regs := (st.regs.set src .nil).set dst (st.regs src), pc := 1, ticks := st.ticks }
      hwin.1 hwin.2 ?_
    refine ⟨Or.inr (by dsimp only; omega), ?_, trivial⟩
    simp [remapPc]

/-- Baseline Theorem 3a (`take_preserves_unique_heap_ref`, CADR-0065):
    When `Val.heap id` is uniquely owned (`refCount numRegs regs id = 1`) at
    `src < numRegs`, `Op.take dst src` (with `dst < numRegs`, `dst ≠ src`)
    preserves unique ownership (`refCount numRegs regs' id = 1`), clears `src`
    to `Val.nil`, and places `Val.heap id` in `dst`. -/
theorem take_preserves_unique_heap_ref {ctx : Ctx} {st : State}
    {numRegs src dst id : Nat}
    (huniq : refCount numRegs st.regs id = 1)
    (hsrc : src < numRegs) (hdst : dst < numRegs) (hne : dst ≠ src)
    (hval : st.regs src = .heap id) :
    ∃ st', stepOp ctx st (.take dst src) = .cont st' ∧
      refCount numRegs st'.regs id = 1 ∧
      st'.regs src = .nil ∧
      st'.regs dst = .heap id := by
  let r1 := st.regs.set src .nil
  let r2 := r1.set dst (st.regs src)
  refine ⟨{ regs := r2, pc := st.pc + 1, ticks := st.ticks }, rfl, ?_, ?_, ?_⟩
  · have hdst0 : isHeapId id (st.regs dst) = 0 :=
      unique_heap_other_zero huniq hsrc hdst hne hval
    have hc1 : refCount numRegs r1 id + isHeapId id (st.regs src) =
        refCount numRegs st.regs id + isHeapId id .nil :=
      refCount_set_lt (numRegs := numRegs) (r := src) (id := id)
        (regs := st.regs) (v := .nil) hsrc
    rw [hval, isHeapId_heap_self, isHeapId_nil, huniq] at hc1
    have hr1_cnt : refCount numRegs r1 id = 0 := by omega
    have hr1_dst : r1 dst = st.regs dst := Regs.set_ne st.regs .nil hne
    have hc2 : refCount numRegs r2 id + isHeapId id (r1 dst) =
        refCount numRegs r1 id + isHeapId id (st.regs src) :=
      refCount_set_lt (numRegs := numRegs) (r := dst) (id := id)
        (regs := r1) (v := st.regs src) hdst
    rw [hr1_cnt, hr1_dst, hdst0, hval, isHeapId_heap_self] at hc2
    dsimp only
    omega
  · simp [r2, r1, Regs.set_ne _ _ (Ne.symm hne)]
  · simp [r2, hval]

/-- Baseline Theorem 3b (`move_aliases_unique_heap_ref`, CADR-0065 contrast):
    Under the exact same hypotheses as `take_preserves_unique_heap_ref`,
    `Op.move dst src` aliases the heap object, raising `refCount` from `1` to `2`
    and breaking unique ownership. -/
theorem move_aliases_unique_heap_ref {ctx : Ctx} {st : State}
    {numRegs src dst id : Nat}
    (huniq : refCount numRegs st.regs id = 1)
    (hsrc : src < numRegs) (hdst : dst < numRegs) (hne : dst ≠ src)
    (hval : st.regs src = .heap id) :
    ∃ st', stepOp ctx st (.move dst src) = .cont st' ∧
      refCount numRegs st'.regs id = 2 ∧
      st'.regs src = .heap id ∧
      st'.regs dst = .heap id := by
  let r1 := st.regs.set dst (st.regs src)
  refine ⟨{ regs := r1, pc := st.pc + 1, ticks := st.ticks }, rfl, ?_, ?_, ?_⟩
  · have hdst0 : isHeapId id (st.regs dst) = 0 :=
      unique_heap_other_zero huniq hsrc hdst hne hval
    have hc1 : refCount numRegs r1 id + isHeapId id (st.regs dst) =
        refCount numRegs st.regs id + isHeapId id (st.regs src) :=
      refCount_set_lt (numRegs := numRegs) (r := dst) (id := id)
        (regs := st.regs) (v := st.regs src) hdst
    rw [hdst0, hval, isHeapId_heap_self, huniq] at hc1
    dsimp only
    omega
  · simp [r1, Regs.set_ne _ _ (Ne.symm hne), hval]
  · simp [r1, hval]

/-! ### Additional Operational Invariants (`vm.rs:1475-1568`) -/

/-- `Op.move r r` leaves `(regs, ticks)` completely unchanged. -/
theorem move_self_noop (ctx : Ctx) (st : State) (r : Reg) :
    stepOp ctx st (.move r r) = .cont { st with pc := st.pc + 1 } := by
  simp [stepOp, Regs.set_self_eq]

/-- `Op.fast` hit does not clear argument registers `b .. b + fastArity fk`
    and charges 0 ticks (`vm.rs:1538`). -/
theorem fast_hit_preserves_args {ctx : Ctx} {st : State} {d b row : Nat}
    {fk : FastKind} {v : Val}
    (hepoch : ctx.epochMatches = true)
    (hfast : evalFast fk (readArgs st.regs b (fastArity fk)) = some v) :
    stepOp ctx st (.fast d fk b row) =
      .cont { regs := st.regs.set d v, pc := st.pc + 1, ticks := st.ticks } := by
  simp [stepOp, hepoch, hfast]

/-- `Op.fast` fallback `Except.ok` clears `b .. b + fastArity fk` first, then
    writes `d := v` with 0 VM-loop ticks (`vm.rs:1823-1824`). -/
theorem fast_fallback_ok_clears_args {ctx : Ctx} {st : State} {d b row : Nat}
    {fk : FastKind} {v : Val}
    (hfb_trigger : ctx.epochMatches = false ∨ evalFast fk (readArgs st.regs b (fastArity fk)) = none)
    (hok : ctx.rowFallback row (readArgs st.regs b (fastArity fk)) = .ok v) :
    stepOp ctx st (.fast d fk b row) =
      .cont { regs := (st.regs.clearRange b (b + fastArity fk)).set d v,
              pc := st.pc + 1, ticks := st.ticks } := by
  cases hfb_trigger with
  | inl hf =>
    simp [stepOp, hf, hok]
  | inr hn =>
    by_cases he : ctx.epochMatches = true
    · simp [stepOp, he, hn, hok]
    · simp [stepOp, he, hok]

/-- `Op.fast` fallback `Except.error` returns the error without clearing argument
    registers (`vm.rs:1822`). -/
theorem fast_fallback_err_preserves_regs {ctx : Ctx} {st : State} {d b row : Nat}
    {fk : FastKind} {e : Err}
    (hfb_trigger : ctx.epochMatches = false ∨ evalFast fk (readArgs st.regs b (fastArity fk)) = none)
    (herr : ctx.rowFallback row (readArgs st.regs b (fastArity fk)) = .error e) :
    stepOp ctx st (.fast d fk b row) = .error e st.regs st.ticks := by
  cases hfb_trigger with
  | inl hf =>
    simp [stepOp, hf, herr]
  | inr hn =>
    by_cases he : ctx.epochMatches = true
    · simp [stepOp, he, hn, herr]
    · simp [stepOp, he, herr]

/-- `Op.recur` checks the tick budget FIRST, aborting before any register
    mutation when the tick limit is exceeded (`vm.rs:1560`). -/
theorem recur_tick_limit_preserves_regs {ctx : Ctx} {st : State}
    {to from_ n t lim : Nat}
    (hlim : ctx.tickLimit = some lim) (hexceed : lim < st.ticks + 1) :
    stepOp ctx st (.recur to from_ n t) = .error .stepLimit st.regs (st.ticks + 1) := by
  simp [stepOp, chargeTick, hlim, hexceed]

/-- `Op.test` always clears register `r` to `Val.nil` regardless of branch direction. -/
theorem test_always_clears_reg (ctx : Ctx) (st : State) (r : Reg) (flag : Bool) (t : Pc) :
    ∃ st', stepOp ctx st (.test r flag t) = .cont st' ∧ st'.regs r = .nil := by
  exact ⟨_, rfl, Regs.set_same st.regs r .nil⟩

/-- `Op.jumpF` keeps `r` untouched on falsy jump and clears `r` on truthy fallthrough. -/
theorem jumpF_clearing_spec (ctx : Ctx) (st : State) (r : Reg) (t : Pc) :
    ((st.regs r).truthy = true →
      stepOp ctx st (.jumpF r t) =
        .cont { regs := st.regs.set r .nil, pc := st.pc + 1, ticks := st.ticks }) ∧
    ((st.regs r).truthy = false →
      stepOp ctx st (.jumpF r t) =
        .cont { regs := st.regs, pc := t, ticks := st.ticks }) := by
  constructor
  · intro ht; simp [stepOp, ht]
  · intro hf; simp [stepOp, hf]

/-- `Op.jumpT` keeps `r` untouched on truthy jump and clears `r` on falsy fallthrough. -/
theorem jumpT_clearing_spec (ctx : Ctx) (st : State) (r : Reg) (t : Pc) :
    ((st.regs r).truthy = true →
      stepOp ctx st (.jumpT r t) =
        .cont { regs := st.regs, pc := t, ticks := st.ticks }) ∧
    ((st.regs r).truthy = false →
      stepOp ctx st (.jumpT r t) =
        .cont { regs := st.regs.set r .nil, pc := st.pc + 1, ticks := st.ticks }) := by
  constructor
  · intro ht; simp [stepOp, ht]
  · intro hf; simp [stepOp, hf]

/-! ### Phase 2 Observable Equivalence (`ObsOutcome`, `ProgObsEquiv`, `ObsWindowBisim`) -/

/-- Observable execution outcome projecting away the final register file.
    In `calc-core/src/vm.rs::run()`, `let r = enter(...); clear(&mut regs);`
    immediately wipes `regs` on both `Ok` and `Err` with zero allocations in
    between, so dead register differences at `.ret` or `.error` are unobservable. -/
inductive ObsOutcome where
  | ret (val : Val) (ticks : Nat)
  | error (err : Err) (ticks : Nat)
  | outOfFuel
  deriving DecidableEq, Repr, BEq

/-- Project a full `Outcome` to its externally observable `(val/err, ticks)`. -/
def Outcome.obs : Outcome → ObsOutcome
  | .ret v _ ticks => .ret v ticks
  | .error e _ ticks => .error e ticks
  | .outOfFuel => .outOfFuel

theorem Outcome.ne_outOfFuel_of_obs {o : Outcome} {obs : ObsOutcome}
    (hobs : o.obs = obs) (hne : obs ≠ .outOfFuel) : o ≠ .outOfFuel := by
  intro ho
  subst ho
  exact hne hobs.symm

/-- Existential-fuel observable terminating equivalence between two bytecode
    programs: matching return value or error and exact VM `ticks`, while
    permitting dead final register differences cleared by `vm.rs::run()`. -/
def ProgObsEquiv (p1 p2 : Array Op) : Prop :=
  ∀ (ctx : Ctx) (st : State), st.pc = 0 →
    ∀ (obs : ObsOutcome), obs ≠ .outOfFuel →
      ((∃ f, (runSteps f ctx p1 st).obs = obs) ↔ (∃ f, (runSteps f ctx p2 st).obs = obs))

theorem progObsEquiv_refl (p : Array Op) : ProgObsEquiv p p :=
  fun _ _ _ _ _ => Iff.rfl

theorem progObsEquiv_symm {p1 p2 : Array Op} (h : ProgObsEquiv p1 p2) : ProgObsEquiv p2 p1 :=
  fun ctx st hpc obs hne => (h ctx st hpc obs hne).symm

theorem progObsEquiv_trans {p1 p2 p3 : Array Op}
    (h12 : ProgObsEquiv p1 p2) (h23 : ProgObsEquiv p2 p3) : ProgObsEquiv p1 p3 :=
  fun ctx st hpc obs hne => (h12 ctx st hpc obs hne).trans (h23 ctx st hpc obs hne)

theorem progObsEquiv_of_progEquiv {p1 p2 : Array Op} (h : ProgEquiv p1 p2) :
    ProgObsEquiv p1 p2 := by
  intro ctx st hpc obs hne
  constructor
  · rintro ⟨f1, hf1⟩
    have ho_ne : runSteps f1 ctx p1 st ≠ .outOfFuel :=
      Outcome.ne_outOfFuel_of_obs hf1 hne
    obtain ⟨f2, hf2⟩ := (h ctx st hpc (runSteps f1 ctx p1 st) ho_ne).mp ⟨f1, rfl⟩
    exact ⟨f2, by rw [hf2, hf1]⟩
  · rintro ⟨f2, hf2⟩
    have ho_ne : runSteps f2 ctx p2 st ≠ .outOfFuel :=
      Outcome.ne_outOfFuel_of_obs hf2 hne
    obtain ⟨f1, hf1⟩ := (h ctx st hpc (runSteps f2 ctx p2 st) ho_ne).mpr ⟨f2, rfl⟩
    exact ⟨f1, by rw [hf1, hf2]⟩

/-- A single lockstep observable window simulation match between `(p1, s1)` and
    `(p2, s2)` in `k1 ≥ 1` and `k2 ≥ 1` steps: continuing states remain related
    by `R` (preserving exact `(regs, ticks)` mid-execution), while terminating
    `.ret` and `.error` outcomes match on `(val/err, ticks)` with arbitrary dead
    final register files `r1 r2`. -/
inductive ObsWindowMatch (ctx : Ctx) (p1 p2 : Array Op)
    (R : State → State → Prop) (s1 s2 : State) : Prop where
  | cont (k1 k2 : Nat) (s1' s2' : State) :
      ExecN ctx p1 (.cont s1') k1 s1 →
      ExecN ctx p2 (.cont s2') k2 s2 →
      R s1' s2' →
      ObsWindowMatch ctx p1 p2 R s1 s2
  | ret (k1 k2 : Nat) (v : Val) (r1 r2 : Regs) (ticks : Nat) :
      ExecN ctx p1 (.ret v r1 ticks) k1 s1 →
      ExecN ctx p2 (.ret v r2 ticks) k2 s2 →
      ObsWindowMatch ctx p1 p2 R s1 s2
  | error (k1 k2 : Nat) (e : Err) (r1 r2 : Regs) (ticks : Nat) :
      ExecN ctx p1 (.error e r1 ticks) k1 s1 →
      ExecN ctx p2 (.error e r2 ticks) k2 s2 →
      ObsWindowMatch ctx p1 p2 R s1 s2

/-- Symmetric multi-step observable window bisimulation relation over `p1` and `p2`. -/
def ObsWindowBisim (ctx : Ctx) (p1 p2 : Array Op) (R : State → State → Prop) : Prop :=
  ∀ s1 s2, R s1 s2 → ObsWindowMatch ctx p1 p2 R s1 s2

theorem obsWindowBisim_symm {ctx : Ctx} {p1 p2 : Array Op} {R : State → State → Prop}
    (h : ObsWindowBisim ctx p1 p2 R) :
    ObsWindowBisim ctx p2 p1 (fun s2 s1 => R s1 s2) := by
  intro s2 s1 hR
  cases h s1 s2 hR with
  | cont k1 k2 s1' s2' h1 h2 hR' => exact .cont k2 k1 s2' s1' h2 h1 hR'
  | ret k1 k2 v r1 r2 ticks h1 h2 => exact .ret k2 k1 v r2 r1 ticks h2 h1
  | error k1 k2 e r1 r2 ticks h1 h2 => exact .error k2 k1 e r2 r1 ticks h2 h1

/-- Core soundness theorem for multi-step observable window bisimulation
    (forward direction): any terminating execution of `p1` from `s1` implies a
    terminating execution of `p2` from `s2` with the exact same `ObsOutcome`. -/
theorem obsWindowBisim_forward {ctx : Ctx} {p1 p2 : Array Op} {R : State → State → Prop}
    (hbisim : ObsWindowBisim ctx p1 p2 R) :
    ∀ (f1 : Nat) (s1 s2 : State) (obs : ObsOutcome),
      R s1 s2 → obs ≠ .outOfFuel → (runSteps f1 ctx p1 s1).obs = obs →
      ∃ f2, (runSteps f2 ctx p2 s2).obs = obs := by
  intro f1
  induction f1 using Nat.strongRecOn with
  | ind f1 ih =>
    intro s1 s2 obs hR hne hrun
    have ho_ne : runSteps f1 ctx p1 s1 ≠ .outOfFuel :=
      Outcome.ne_outOfFuel_of_obs hrun hne
    cases hbisim s1 s2 hR with
    | ret k1 k2 v r1 r2 ticks h1 h2 =>
      have ho := execN_ret_eq h1 rfl ho_ne
      rw [ho] at hrun
      simp only [Outcome.obs] at hrun
      subst hrun
      exact ⟨k2, by rw [runSteps_of_execN_ret h2]; rfl⟩
    | error k1 k2 e r1 r2 ticks h1 h2 =>
      have ho := execN_error_eq h1 rfl ho_ne
      rw [ho] at hrun
      simp only [Outcome.obs] at hrun
      subst hrun
      exact ⟨k2, by rw [runSteps_of_execN_error h2]; rfl⟩
    | cont k1 k2 s1' s2' h1 h2 hR' =>
      obtain ⟨hle, hrem⟩ := execN_cont_split h1 rfl ho_ne
      have hk1pos : 0 < k1 := execN_pos h1
      have hlt : f1 - k1 < f1 := by omega
      have hrem_obs : (runSteps (f1 - k1) ctx p1 s1').obs = obs := by
        rw [hrem, hrun]
      obtain ⟨f2', hf2'⟩ := ih (f1 - k1) hlt s1' s2' obs hR' hne hrem_obs
      exact ⟨k2 + f2', by rw [runSteps_of_execN_cont h2 (f := f2') rfl, hf2']⟩

/-- Bidirectional existential-fuel observable equivalence from `ObsWindowBisim`. -/
theorem obsWindowBisim_iff {ctx : Ctx} {p1 p2 : Array Op} {R : State → State → Prop}
    (hbisim : ObsWindowBisim ctx p1 p2 R) {s1 s2 : State} (hR : R s1 s2)
    (obs : ObsOutcome) (hne : obs ≠ .outOfFuel) :
    (∃ f1, (runSteps f1 ctx p1 s1).obs = obs) ↔ (∃ f2, (runSteps f2 ctx p2 s2).obs = obs) := by
  constructor
  · rintro ⟨f1, hf1⟩
    exact obsWindowBisim_forward hbisim f1 s1 s2 obs hR hne hf1
  · rintro ⟨f2, hf2⟩
    exact obsWindowBisim_forward (obsWindowBisim_symm hbisim) f2 s2 s1 obs hR hne hf2

/-- Reusable specification for a local, potentially length-changing peephole
    rewrite replacing `[wStart, wStart + len1)` in `p1` with
    `[wStart, wStart + len2)` in `p2` up to observable `(val/err, ticks)`
    equivalence (`ProgObsEquiv`). -/
structure ObsPeepholeWindowSpec (ctx : Ctx) (p1 p2 : Array Op)
    (wStart len1 len2 : Nat) (Inv : State → Prop) : Prop where
  hlen1 : 1 ≤ len1
  hlen2 : 1 ≤ len2
  houtside_ops :
    ∀ pc, (pc < wStart ∨ wStart + len1 ≤ pc) →
      p2[remapPc wStart len1 len2 pc]? = (p1[pc]?).map (remapOp (remapPc wStart len1 len2))
  hno_interior_jump :
    ∀ pc op, (pc < wStart ∨ wStart + len1 ≤ pc) →
      p1[pc]? = some op → opTargetsValid (outsideWindow wStart len1) op
  hinv_outside :
    ∀ st st', (st.pc < wStart ∨ wStart + len1 ≤ st.pc) →
      Inv st → step ctx p1 st = .cont st' → Inv st'
  hwindow :
    ∀ st, st.pc = wStart → Inv st →
      ObsWindowMatch ctx p1 p2
        (fun s1 s2 =>
          outsideWindow wStart len1 s1.pc ∧
          s2 = { s1 with pc := remapPc wStart len1 len2 s1.pc } ∧
          Inv s1)
        st { st with pc := remapPc wStart len1 len2 st.pc }

/-- Every valid `ObsPeepholeWindowSpec` induces an `ObsWindowBisim`. -/
theorem obsPeephole_window_bisim {ctx : Ctx} {p1 p2 : Array Op}
    {wStart len1 len2 : Nat} {Inv : State → Prop}
    (spec : ObsPeepholeWindowSpec ctx p1 p2 wStart len1 len2 Inv) :
    ObsWindowBisim ctx p1 p2
      (fun s1 s2 =>
        outsideWindow wStart len1 s1.pc ∧
        s2 = { s1 with pc := remapPc wStart len1 len2 s1.pc } ∧
        Inv s1) := by
  intro s1 s2 ⟨hout, hs2, hinv⟩
  subst hs2
  by_cases hat : s1.pc = wStart
  · exact spec.hwindow s1 hat hinv
  · have hstrict : s1.pc < wStart ∨ wStart + len1 ≤ s1.pc := by
      cases hout with
      | inl hle => exact Or.inl (by omega)
      | inr hge => exact Or.inr hge
    have hop2 := spec.houtside_ops s1.pc hstrict
    cases hop1 : p1[s1.pc]? with
    | none =>
      have hstep1 : step ctx p1 s1 = .error .pcOutOfBounds s1.regs s1.ticks := by
        simp [step, hop1]
      have hstep2 : step ctx p2 { s1 with pc := remapPc wStart len1 len2 s1.pc } =
          .error .pcOutOfBounds s1.regs s1.ticks := by
        simp [step, hop2, hop1]
      exact .error 1 1 .pcOutOfBounds s1.regs s1.regs s1.ticks (.one hstep1) (.one hstep2)
    | some op =>
      have hvalid := spec.hno_interior_jump s1.pc op hstrict hop1
      have hrem := stepOp_remap_outside (ctx := ctx) (wStart := wStart)
        (len1 := len1) (len2 := len2) spec.hlen1 hstrict hvalid
      cases hso : stepOp ctx s1 op with
      | cont st' =>
        rw [hso] at hrem
        obtain ⟨hout', hso2⟩ := hrem
        have hstep1 : step ctx p1 s1 = .cont st' := by simp [step, hop1, hso]
        have hstep2 : step ctx p2 { s1 with pc := remapPc wStart len1 len2 s1.pc } =
            .cont { st' with pc := remapPc wStart len1 len2 st'.pc } := by
          simp [step, hop2, hop1, hso2]
        have hinv' := spec.hinv_outside s1 st' hstrict hinv hstep1
        exact .cont 1 1 st' { st' with pc := remapPc wStart len1 len2 st'.pc }
          (.one hstep1) (.one hstep2) ⟨hout', rfl, hinv'⟩
      | ret v regs ticks =>
        rw [hso] at hrem
        have hstep1 : step ctx p1 s1 = .ret v regs ticks := by simp [step, hop1, hso]
        have hstep2 : step ctx p2 { s1 with pc := remapPc wStart len1 len2 s1.pc } =
            .ret v regs ticks := by
          simp [step, hop2, hop1, hrem]
        exact .ret 1 1 v regs regs ticks (.one hstep1) (.one hstep2)
      | error e regs ticks =>
        rw [hso] at hrem
        have hstep1 : step ctx p1 s1 = .error e regs ticks := by simp [step, hop1, hso]
        have hstep2 : step ctx p2 { s1 with pc := remapPc wStart len1 len2 s1.pc } =
            .error e regs ticks := by
          simp [step, hop2, hop1, hrem]
        exact .error 1 1 e regs regs ticks (.one hstep1) (.one hstep2)

/-- Unconditional observable soundness theorem template for local peephole
    rewrites (`ProgObsEquiv`). -/
theorem peephole_window_progObsEquiv {p1 p2 : Array Op}
    {wStart len1 len2 : Nat}
    (hspec : ∀ ctx, ObsPeepholeWindowSpec ctx p1 p2 wStart len1 len2 (fun _ => True)) :
    ProgObsEquiv p1 p2 := by
  intro ctx st hpc obs hne
  have hbisim := obsPeephole_window_bisim (hspec ctx)
  have hR : outsideWindow wStart len1 st.pc ∧
      st = { st with pc := remapPc wStart len1 len2 st.pc } ∧ True := by
    refine ⟨Or.inl (by omega), ?_, trivial⟩
    cases st with
    | mk regs pc ticks =>
      simp at hpc
      subst hpc
      simp [remapPc_zero]
  exact obsWindowBisim_iff hbisim hR obs hne

/-! ### Phase 2 Bytecode Peephole & Jump-Threading Soundness Theorems -/

theorem remapPc_one_one (wStart pc : Nat) :
    remapPc wStart 1 1 pc = pc := by
  unfold remapPc
  split <;> omega

theorem remapOp_id {f : Nat → Nat} (hf : ∀ pc, f pc = pc) (op : Op) :
    remapOp f op = op := by
  cases op <;> simp [remapOp, hf]

theorem outsideWindow_one (wStart pc : Nat) :
    outsideWindow wStart 1 pc := by
  unfold outsideWindow
  omega

theorem opTargetsValid_outsideWindow_one (wStart : Nat) (op : Op) :
    opTargetsValid (outsideWindow wStart 1) op := by
  cases op <;> simp [opTargetsValid, outsideWindow_one]

/-- Phase 2 Theorem J1 (`jump_thread_jump_progEquiv`):
    Jump-to-jump threading at any PC `wStart` in any program `p1` (`len1 = 1, len2 = 1`):
    rewriting `p1[wStart]? = some (.jump t)` with `p1[t]? = some (.jump t2)` into
    `p2[wStart]? = some (.jump t2)` (with all other PCs identical) preserves full
    `ProgEquiv`. -/
theorem jump_thread_jump_progEquiv {p1 p2 : Array Op} {wStart t t2 : Nat}
    (hp1_w : p1[wStart]? = some (.jump t))
    (hp1_t : p1[t]? = some (.jump t2))
    (hp2_w : p2[wStart]? = some (.jump t2))
    (hother : ∀ pc, pc ≠ wStart → p2[pc]? = p1[pc]?) :
    ProgEquiv p1 p2 := by
  apply peephole_window_progEquiv (wStart := wStart) (len1 := 1) (len2 := 1)
  intro ctx
  refine
    { hlen1 := by omega
      hlen2 := by omega
      houtside_ops := ?_
      hno_interior_jump := fun _ op _ _ => opTargetsValid_outsideWindow_one wStart op
      hinv_outside := fun _ _ _ _ _ => trivial
      hwindow := ?_ }
  · intro pc hout
    have hne : pc ≠ wStart := by omega
    rw [remapPc_one_one, hother pc hne]
    cases h : p1[pc]? with
    | none => rfl
    | some op => simp [remapOp_id (remapPc_one_one wStart)]
  · intro st hpc _
    have hrem_st : { st with pc := remapPc wStart 1 1 st.pc } = st := by
      cases st; simp [remapPc_one_one]
    rw [hrem_st]
    have hs1a : step ctx p1 st = .cont { st with pc := t } := by
      simp [step, hpc, hp1_w, stepOp]
    have hs1b : step ctx p1 { st with pc := t } = .cont { st with pc := t2 } := by
      simp [step, hp1_t, stepOp]
    have hs2 : step ctx p2 st = .cont { st with pc := t2 } := by
      simp [step, hpc, hp2_w, stepOp]
    refine .cont 2 1 { st with pc := t2 } { st with pc := t2 }
      (.step hs1a (.one hs1b)) (.one hs2) ?_
    refine ⟨outsideWindow_one wStart t2, ?_, trivial⟩
    simp [remapPc_one_one]

/-- Phase 2 Theorem J2 (`jump_thread_ret_progEquiv`):
    Jump-to-return threading at any PC `wStart` in any program `p1` (`len1 = 1, len2 = 1`):
    rewriting `p1[wStart]? = some (.jump t)` with `p1[t]? = some (.ret r)` into
    `p2[wStart]? = some (.ret r)` (with all other PCs identical) preserves full
    `ProgEquiv`. -/
theorem jump_thread_ret_progEquiv {p1 p2 : Array Op} {wStart t r : Nat}
    (hp1_w : p1[wStart]? = some (.jump t))
    (hp1_t : p1[t]? = some (.ret r))
    (hp2_w : p2[wStart]? = some (.ret r))
    (hother : ∀ pc, pc ≠ wStart → p2[pc]? = p1[pc]?) :
    ProgEquiv p1 p2 := by
  apply peephole_window_progEquiv (wStart := wStart) (len1 := 1) (len2 := 1)
  intro ctx
  refine
    { hlen1 := by omega
      hlen2 := by omega
      houtside_ops := ?_
      hno_interior_jump := fun _ op _ _ => opTargetsValid_outsideWindow_one wStart op
      hinv_outside := fun _ _ _ _ _ => trivial
      hwindow := ?_ }
  · intro pc hout
    have hne : pc ≠ wStart := by omega
    rw [remapPc_one_one, hother pc hne]
    cases h : p1[pc]? with
    | none => rfl
    | some op => simp [remapOp_id (remapPc_one_one wStart)]
  · intro st hpc _
    have hrem_st : { st with pc := remapPc wStart 1 1 st.pc } = st := by
      cases st; simp [remapPc_one_one]
    rw [hrem_st]
    have hs1a : step ctx p1 st = .cont { st with pc := t } := by
      simp [step, hpc, hp1_w, stepOp]
    have hs1b : step ctx p1 { st with pc := t } =
        .ret (st.regs r) (st.regs.set r .nil) st.ticks := by
      simp [step, hp1_t, stepOp]
    have hs2 : step ctx p2 st =
        .ret (st.regs r) (st.regs.set r .nil) st.ticks := by
      simp [step, hpc, hp2_w, stepOp]
    exact .ret 2 1 (st.regs r) (st.regs.set r .nil) st.ticks
      (.step hs1a (.one hs1b)) (.one hs2)

/-- Predicate characterizing instructions that unconditionally overwrite register `d`
    without reading `d`, branching, or failing, so an immediately preceding
    single-slot `Op.drop d (d + 1)` is dead. -/
inductive OverwritesWithoutReading (d : Nat) : Op → Prop where
  | small (n : Int) : OverwritesWithoutReading d (.small d n)
  | const_ (k : Nat) : OverwritesWithoutReading d (.const_ d k)
  | move (s : Nat) (hne : s ≠ d) : OverwritesWithoutReading d (.move d s)
  | take (s : Nat) (hne : s ≠ d) : OverwritesWithoutReading d (.take d s)

theorem Regs.clearRange_single_set (regs : Regs) (d : Nat) (v : Val) :
    (regs.clearRange d (d + 1)).set d v = regs.set d v := by
  funext x
  by_cases hx : x = d
  · subst hx; simp [Regs.set]
  · have hnot : ¬(d ≤ x ∧ x < d + 1) := by omega
    simp [Regs.set, Regs.clearRange, hx, hnot]

/-- Phase 2 Theorem D1 (`drop_overwrite_elim_progEquiv`):
    Eliminating a dead single-slot `Op.drop d (d + 1)` immediately followed by an
    instruction `op` satisfying `OverwritesWithoutReading d op` at `[wStart, wStart + 2)`
    (with no interior jumps and outside PCs remapped by `remapPc wStart 2 1`)
    preserves full `ProgEquiv` (exact `(regs, ticks)`). -/
theorem drop_overwrite_elim_progEquiv {p1 p2 : Array Op} {wStart d : Nat} {op : Op}
    (hov : OverwritesWithoutReading d op)
    (hp1_0 : p1[wStart]? = some (.drop d (d + 1)))
    (hp1_1 : p1[wStart + 1]? = some op)
    (hp2_0 : p2[wStart]? = some op)
    (houtside_ops :
      ∀ pc, (pc < wStart ∨ wStart + 2 ≤ pc) →
        p2[remapPc wStart 2 1 pc]? = (p1[pc]?).map (remapOp (remapPc wStart 2 1)))
    (hno_interior_jump :
      ∀ pc op', (pc < wStart ∨ wStart + 2 ≤ pc) →
        p1[pc]? = some op' → opTargetsValid (outsideWindow wStart 2) op') :
    ProgEquiv p1 p2 := by
  apply peephole_window_progEquiv (wStart := wStart) (len1 := 2) (len2 := 1)
  intro ctx
  refine
    { hlen1 := by omega
      hlen2 := by omega
      houtside_ops := houtside_ops
      hno_interior_jump := hno_interior_jump
      hinv_outside := fun _ _ _ _ _ => trivial
      hwindow := ?_ }
  intro st hpc _
  have hrem_st : { st with pc := remapPc wStart 2 1 st.pc } = st := by
    cases st
    simp only at hpc
    subst hpc
    simp [remapPc_wStart]
  rw [hrem_st]
  have hs1a : step ctx p1 st =
      .cont { regs := st.regs.clearRange d (d + 1), pc := wStart + 1, ticks := st.ticks } := by
    simp [step, hpc, hp1_0, stepOp]
  have hexit : remapPc wStart 2 1 (wStart + 2) = wStart + 1 :=
    remapPc_exit (wStart := wStart) (len1 := 2) (len2 := 1) (by omega)
  cases hov with
  | small n =>
    have hs1b : step ctx p1
        { regs := st.regs.clearRange d (d + 1), pc := wStart + 1, ticks := st.ticks } =
        .cont { regs := st.regs.set d (.int n), pc := wStart + 2, ticks := st.ticks } := by
      simp [step, hp1_1, stepOp, Regs.clearRange_single_set]
    have hs2 : step ctx p2 st =
        .cont { regs := st.regs.set d (.int n), pc := wStart + 1, ticks := st.ticks } := by
      simp [step, hpc, hp2_0, stepOp]
    refine .cont 2 1
      { regs := st.regs.set d (.int n), pc := wStart + 2, ticks := st.ticks }
      { regs := st.regs.set d (.int n), pc := wStart + 1, ticks := st.ticks }
      (.step hs1a (.one hs1b)) (.one hs2) ?_
    exact ⟨Or.inr (Nat.le_refl _), by simp [hexit], trivial⟩
  | const_ k =>
    have hs1b : step ctx p1
        { regs := st.regs.clearRange d (d + 1), pc := wStart + 1, ticks := st.ticks } =
        .cont { regs := st.regs.set d (ctx.consts k), pc := wStart + 2, ticks := st.ticks } := by
      simp [step, hp1_1, stepOp, Regs.clearRange_single_set]
    have hs2 : step ctx p2 st =
        .cont { regs := st.regs.set d (ctx.consts k), pc := wStart + 1, ticks := st.ticks } := by
      simp [step, hpc, hp2_0, stepOp]
    refine .cont 2 1
      { regs := st.regs.set d (ctx.consts k), pc := wStart + 2, ticks := st.ticks }
      { regs := st.regs.set d (ctx.consts k), pc := wStart + 1, ticks := st.ticks }
      (.step hs1a (.one hs1b)) (.one hs2) ?_
    exact ⟨Or.inr (Nat.le_refl _), by simp [hexit], trivial⟩
  | move s hne =>
    have hs_out : ¬(d ≤ s ∧ s < d + 1) := by omega
    have hr_s : (st.regs.clearRange d (d + 1)) s = st.regs s :=
      Regs.clearRange_out st.regs hs_out
    have hs1b : step ctx p1
        { regs := st.regs.clearRange d (d + 1), pc := wStart + 1, ticks := st.ticks } =
        .cont { regs := st.regs.set d (st.regs s), pc := wStart + 2, ticks := st.ticks } := by
      simp [step, hp1_1, stepOp, hr_s, Regs.clearRange_single_set]
    have hs2 : step ctx p2 st =
        .cont { regs := st.regs.set d (st.regs s), pc := wStart + 1, ticks := st.ticks } := by
      simp [step, hpc, hp2_0, stepOp]
    refine .cont 2 1
      { regs := st.regs.set d (st.regs s), pc := wStart + 2, ticks := st.ticks }
      { regs := st.regs.set d (st.regs s), pc := wStart + 1, ticks := st.ticks }
      (.step hs1a (.one hs1b)) (.one hs2) ?_
    exact ⟨Or.inr (Nat.le_refl _), by simp [hexit], trivial⟩
  | take s hne =>
    have hs_out : ¬(d ≤ s ∧ s < d + 1) := by omega
    have hr_s : (st.regs.clearRange d (d + 1)) s = st.regs s :=
      Regs.clearRange_out st.regs hs_out
    have hregs_eq :
        (((st.regs.clearRange d (d + 1)).set s .nil).set d (st.regs s)) =
        ((st.regs.set s .nil).set d (st.regs s)) := by
      funext x
      by_cases hxd : x = d
      · subst hxd; simp [Regs.set]
      · by_cases hxs : x = s
        · subst hxs; simp [Regs.set, hxd]
        · have hx_out : ¬(d ≤ x ∧ x < d + 1) := by omega
          simp [Regs.set, Regs.clearRange, hxd, hxs, hx_out]
    have hs1b : step ctx p1
        { regs := st.regs.clearRange d (d + 1), pc := wStart + 1, ticks := st.ticks } =
        .cont { regs := (st.regs.set s .nil).set d (st.regs s),
                pc := wStart + 2, ticks := st.ticks } := by
      simp [step, hp1_1, stepOp, hr_s, hregs_eq]
    have hs2 : step ctx p2 st =
        .cont { regs := (st.regs.set s .nil).set d (st.regs s),
                pc := wStart + 1, ticks := st.ticks } := by
      simp [step, hpc, hp2_0, stepOp]
    refine .cont 2 1
      { regs := (st.regs.set s .nil).set d (st.regs s), pc := wStart + 2, ticks := st.ticks }
      { regs := (st.regs.set s .nil).set d (st.regs s), pc := wStart + 1, ticks := st.ticks }
      (.step hs1a (.one hs1b)) (.one hs2) ?_
    exact ⟨Or.inr (Nat.le_refl _), by simp [hexit], trivial⟩

/-- Phase 2 Theorem M1 (`drop_ret_elim_progObsEquiv`):
    Eliminating a dead `Op.drop a b` immediately before `Op.ret r` (when
    `r < a ∨ b ≤ r`, with no interior jumps and outside PCs remapped by
    `remapPc wStart 2 1`) preserves `ProgObsEquiv` (identical return value and
    ticks; `vm.rs::run()` clears `regs` immediately after `enter()`). -/
theorem drop_ret_elim_progObsEquiv {p1 p2 : Array Op} {wStart a b r : Nat}
    (hr : r < a ∨ b ≤ r)
    (hp1_0 : p1[wStart]? = some (.drop a b))
    (hp1_1 : p1[wStart + 1]? = some (.ret r))
    (hp2_0 : p2[wStart]? = some (.ret r))
    (houtside_ops :
      ∀ pc, (pc < wStart ∨ wStart + 2 ≤ pc) →
        p2[remapPc wStart 2 1 pc]? = (p1[pc]?).map (remapOp (remapPc wStart 2 1)))
    (hno_interior_jump :
      ∀ pc op', (pc < wStart ∨ wStart + 2 ≤ pc) →
        p1[pc]? = some op' → opTargetsValid (outsideWindow wStart 2) op') :
    ProgObsEquiv p1 p2 := by
  apply peephole_window_progObsEquiv (wStart := wStart) (len1 := 2) (len2 := 1)
  intro ctx
  refine
    { hlen1 := by omega
      hlen2 := by omega
      houtside_ops := houtside_ops
      hno_interior_jump := hno_interior_jump
      hinv_outside := fun _ _ _ _ _ => trivial
      hwindow := ?_ }
  intro st hpc _
  have hrem_st : { st with pc := remapPc wStart 2 1 st.pc } = st := by
    cases st
    simp only at hpc
    subst hpc
    simp [remapPc_wStart]
  rw [hrem_st]
  have hr_out : ¬(a ≤ r ∧ r < b) := by omega
  have hr_eq : (st.regs.clearRange a b) r = st.regs r :=
    Regs.clearRange_out st.regs hr_out
  have hs1a : step ctx p1 st =
      .cont { regs := st.regs.clearRange a b, pc := wStart + 1, ticks := st.ticks } := by
    simp [step, hpc, hp1_0, stepOp]
  have hs1b : step ctx p1
      { regs := st.regs.clearRange a b, pc := wStart + 1, ticks := st.ticks } =
      .ret (st.regs r) ((st.regs.clearRange a b).set r .nil) st.ticks := by
    simp [step, hp1_1, stepOp, hr_eq]
  have hs2 : step ctx p2 st =
      .ret (st.regs r) (st.regs.set r .nil) st.ticks := by
    simp [step, hpc, hp2_0, stepOp]
  exact .ret 2 1 (st.regs r)
    ((st.regs.clearRange a b).set r .nil) (st.regs.set r .nil) st.ticks
    (.step hs1a (.one hs1b)) (.one hs2)

/-- Phase 2 Theorem M2 (`take_ret_elim_progObsEquiv`):
    Fusing a tail `[Op.take d s, Op.ret d]` into `[Op.ret s]` at `[wStart, wStart + 2)`
    (for arbitrary `d s : Nat`, with no interior jumps and outside PCs remapped by
    `remapPc wStart 2 1`) preserves `ProgObsEquiv` (identical return value
    `st.regs s` and ticks; `vm.rs::run()` clears `regs` immediately after `enter()`). -/
theorem take_ret_elim_progObsEquiv {p1 p2 : Array Op} {wStart d s : Nat}
    (hp1_0 : p1[wStart]? = some (.take d s))
    (hp1_1 : p1[wStart + 1]? = some (.ret d))
    (hp2_0 : p2[wStart]? = some (.ret s))
    (houtside_ops :
      ∀ pc, (pc < wStart ∨ wStart + 2 ≤ pc) →
        p2[remapPc wStart 2 1 pc]? = (p1[pc]?).map (remapOp (remapPc wStart 2 1)))
    (hno_interior_jump :
      ∀ pc op', (pc < wStart ∨ wStart + 2 ≤ pc) →
        p1[pc]? = some op' → opTargetsValid (outsideWindow wStart 2) op') :
    ProgObsEquiv p1 p2 := by
  apply peephole_window_progObsEquiv (wStart := wStart) (len1 := 2) (len2 := 1)
  intro ctx
  refine
    { hlen1 := by omega
      hlen2 := by omega
      houtside_ops := houtside_ops
      hno_interior_jump := hno_interior_jump
      hinv_outside := fun _ _ _ _ _ => trivial
      hwindow := ?_ }
  intro st hpc _
  have hrem_st : { st with pc := remapPc wStart 2 1 st.pc } = st := by
    cases st
    simp only at hpc
    subst hpc
    simp [remapPc_wStart]
  rw [hrem_st]
  let r2 := (st.regs.set s .nil).set d (st.regs s)
  have hs1a : step ctx p1 st =
      .cont { regs := r2, pc := wStart + 1, ticks := st.ticks } := by
    simp [step, hpc, hp1_0, stepOp, r2]
  have hs1b : step ctx p1 { regs := r2, pc := wStart + 1, ticks := st.ticks } =
      .ret (st.regs s) (r2.set d .nil) st.ticks := by
    simp [step, hp1_1, stepOp, r2]
  have hs2 : step ctx p2 st =
      .ret (st.regs s) (st.regs.set s .nil) st.ticks := by
    simp [step, hpc, hp2_0, stepOp]
  exact .ret 2 1 (st.regs s) (r2.set d .nil) (st.regs.set s .nil) st.ticks
    (.step hs1a (.one hs1b)) (.one hs2)

/-! ### Phase 3 Unboxed Speculative `i64` Loop Lane & Atomic Deopt Soundness -/

/-- Unboxed scalar value stored in the Phase 3 unboxed register file (`vals`/`tags`).
    Heap-allocated values (`Val.heap id`) are never unboxed (`none` in `URegs`);
    their untouched `Value` slots remain in the boxed register file `base`. -/
inductive UVal where
  | nil
  | bool (b : Bool)
  | int (n : Int)
  deriving DecidableEq, Repr, BEq

/-- Materialize an unboxed scalar `UVal` back into a boxed `Val`. -/
def UVal.toVal : UVal → Val
  | .nil => .nil
  | .bool b => .bool b
  | .int n => .int n

/-- Truthiness on `UVal`, matching `Val.truthy`. -/
def UVal.truthy : UVal → Bool
  | .nil => false
  | .bool false => false
  | _ => true

@[simp]
theorem UVal.truthy_toVal (uv : UVal) : uv.toVal.truthy = uv.truthy := by
  cases uv with
  | nil => rfl
  | bool b => cases b <;> rfl
  | int _ => rfl

@[simp]
theorem isHeapId_uval_toVal (id : Nat) (uv : UVal) : isHeapId id uv.toVal = 0 := by
  cases uv <;> rfl

/-- Unbox a runtime `Val` into `Option UVal`, returning `none` on `Val.heap id`. -/
def unboxVal : Val → Option UVal
  | .nil => some .nil
  | .bool b => some (.bool b)
  | .int n => some (.int n)
  | .heap _ => none

theorem unboxVal_toVal_of_some {v : Val} {uv : UVal} (h : unboxVal v = some uv) :
    uv.toVal = v := by
  cases v with
  | nil => cases h; rfl
  | bool _ => cases h; rfl
  | int _ => cases h; rfl
  | heap _ => cases h

/-- Unboxed register file: `some uv` holds a scalar value; `none` denotes a
    `TAG_BOXED` slot whose untouched `Val` lives in the base register file. -/
abbrev URegs := Nat → Option UVal

def URegs.set (u : URegs) (r : Nat) (v : Option UVal) : URegs :=
  fun x => if x = r then v else u x

def URegs.clearRange (u : URegs) (lo hi : Nat) : URegs :=
  fun x => if lo ≤ x ∧ x < hi then some .nil else u x

def URegs.applyClearMask (u : URegs) (clearMask : Reg → Bool) : URegs :=
  fun x => if clearMask x then some .nil else u x

/-- Unbox every slot of a boxed register file `regs`. -/
def unboxRegs (regs : Regs) : URegs :=
  fun r => unboxVal (regs r)

/-- Materialize an unboxed register file `u` onto `base`, writing back all
    `some uv` scalar slots while leaving `none` (`TAG_BOXED`) slots untouched in `base`. -/
def materializeRegs (u : URegs) (base : Regs) : Regs :=
  fun r =>
    match u r with
    | some uv => uv.toVal
    | none => base r

theorem materializeRegs_set_some (u : URegs) (base : Regs) (r : Nat) (uv : UVal) :
    materializeRegs (u.set r (some uv)) base = (materializeRegs u base).set r uv.toVal := by
  funext x
  by_cases hx : x = r <;> simp [materializeRegs, URegs.set, Regs.set, hx]

theorem materializeRegs_clearRange (u : URegs) (base : Regs) (lo hi : Nat) :
    materializeRegs (u.clearRange lo hi) base = (materializeRegs u base).clearRange lo hi := by
  funext x
  by_cases hin : lo ≤ x ∧ x < hi <;>
    simp [materializeRegs, URegs.clearRange, Regs.clearRange, UVal.toVal, hin]

/-- Phase 3 Theorem U1 (`unbox_materialize_id`):
    Unboxing any register file `regs` and immediately materializing it back onto
    `regs` is the exact identity function. -/
theorem unbox_materialize_id (regs : Regs) :
    materializeRegs (unboxRegs regs) regs = regs := by
  funext r
  cases h : regs r <;> simp [materializeRegs, unboxRegs, unboxVal, UVal.toVal, h]

/-- Phase 3 Theorem U2 (`unbox_preserves_heap_refCount`, CADR-0065):
    Whenever every slot `< numRegs` holding `Val.heap id` in `base` remains
    unboxed (`none` / `TAG_BOXED`) in `u`, materializing `u` onto `base`
    preserves `refCount numRegs _ id` identically (zero aliasing, zero loss of
    unique ownership). -/
theorem unbox_preserves_heap_refCount {numRegs id : Nat} {u : URegs} {base : Regs}
    (hkeep : ∀ r, r < numRegs → base r = .heap id → u r = none) :
    refCount numRegs (materializeRegs u base) id = refCount numRegs base id := by
  induction numRegs with
  | zero => rfl
  | succ n ih =>
    have hih : refCount n (materializeRegs u base) id = refCount n base id :=
      ih (fun r hr => hkeep r (Nat.lt_succ_of_lt hr))
    have hslot : isHeapId id (materializeRegs u base n) = isHeapId id (base n) := by
      cases hb : base n with
      | nil =>
        cases hu : u n with
        | none => simp [materializeRegs, hu, hb]
        | some uv => simp [materializeRegs, hu]
      | bool b =>
        cases hu : u n with
        | none => simp [materializeRegs, hu, hb]
        | some uv => simp [materializeRegs, hu]
      | int k =>
        cases hu : u n with
        | none => simp [materializeRegs, hu, hb]
        | some uv => simp [materializeRegs, hu]
      | heap h =>
        by_cases hid : h = id
        · subst hid
          have hu : u n = none := hkeep n (Nat.lt_succ_self n) hb
          simp [materializeRegs, hu, hb]
        · cases hu : u n with
          | none => simp [materializeRegs, hu, hb]
          | some uv =>
            simp only [materializeRegs, hu, isHeapId_uval_toVal]
            simp [isHeapId, hid]
    simp only [refCount, hih, hslot]

/-! #### Bounded `i64` Checked Arithmetic & Atomic Unboxed Micro-Ops -/

/-- Boolean range check matching signed 64-bit two's-complement bounds (`checkedI64`). -/
def inI64 (n : Int) : Bool :=
  decide (i64Min ≤ n ∧ n ≤ i64Max)

/-- Checked signed 64-bit integer constructor in the unboxed domain. -/
def checkedUInt (n : Int) : Option UVal :=
  if inI64 n then some (.int n) else none

theorem checkedUInt_toVal (n : Int) :
    (checkedUInt n).map UVal.toVal = checkedI64 n := by
  unfold checkedUInt checkedI64 inI64
  by_cases h : i64Min ≤ n ∧ n ≤ i64Max <;> simp [h, UVal.toVal]

theorem checkedUInt_some_to_checkedI64 {n : Int} {uv : UVal}
    (h : checkedUInt n = some uv) :
    checkedI64 n = some uv.toVal := by
  have hm := checkedUInt_toVal n
  rw [h] at hm
  exact hm.symm

/-- Read `n` consecutive unboxed register slots starting at `b`. -/
def readUArgs (u : URegs) (b : Reg) : Nat → List (Option UVal)
  | 0 => []
  | n + 1 => u b :: readUArgs u (b + 1) n

/-- Speculative unboxed fast-path evaluator for all 16 `FastKind` operations.
    Returns `none` on any non-integer / `TAG_BOXED` operand, signed 64-bit
    overflow, or division/remainder/modulo by zero (or `i64Min / -1`). -/
def evalUnboxedFast (fk : FastKind) (args : List (Option UVal)) : Option UVal :=
  match fk, args with
  | .inc, [some (.int x)] => checkedUInt (x + 1)
  | .dec, [some (.int x)] => checkedUInt (x - 1)
  | .zero, [some (.int x)] => some (.bool (x == 0))
  | .pos, [some (.int x)] => some (.bool (x > 0))
  | .neg, [some (.int x)] => some (.bool (x < 0))
  | .add, [some (.int x), some (.int y)] => checkedUInt (x + y)
  | .sub, [some (.int x), some (.int y)] => checkedUInt (x - y)
  | .mul, [some (.int x), some (.int y)] => checkedUInt (x * y)
  | .lt, [some (.int x), some (.int y)] => some (.bool (x < y))
  | .gt, [some (.int x), some (.int y)] => some (.bool (x > y))
  | .le, [some (.int x), some (.int y)] => some (.bool (x ≤ y))
  | .ge, [some (.int x), some (.int y)] => some (.bool (x ≥ y))
  | .eq, [some (.int x), some (.int y)] => some (.bool (x == y))
  | .quot, [some (.int x), some (.int y)] =>
    if y == 0 || (x == i64Min && y == -1) then none
    else checkedUInt (Int.tdiv x y)
  | .rem, [some (.int x), some (.int y)] =>
    if y == 0 || (x == i64Min && y == -1) then none
    else checkedUInt (Int.tmod x y)
  | .mod, [some (.int x), some (.int y)] =>
    if y == 0 || (x == i64Min && y == -1) then none
    else
      let r := Int.tmod x y
      if r != 0 && ((r < 0) != (y < 0)) then checkedUInt (r + y)
      else checkedUInt r
  | _, _ => none

theorem evalUnboxedFast_sound_1 {fk : FastKind} {ou : Option UVal} {v0 : Val} {res : UVal}
    (hv0 : ∀ uv, ou = some uv → v0 = uv.toVal)
    (h : evalUnboxedFast fk [ou] = some res) :
    evalFast fk [v0] = some res.toVal := by
  cases ou with
  | none =>
    cases fk <;> simp [evalUnboxedFast] at h
  | some uv =>
    have hv : v0 = uv.toVal := hv0 uv rfl
    subst hv
    cases uv with
    | nil => cases fk <;> simp [evalUnboxedFast] at h
    | bool _ => cases fk <;> simp [evalUnboxedFast] at h
    | int x =>
      cases fk <;> simp [evalUnboxedFast, evalFast, UVal.toVal] at h ⊢
      · exact checkedUInt_some_to_checkedI64 h
      · exact checkedUInt_some_to_checkedI64 h
      · cases h; rfl
      · cases h; rfl
      · cases h; rfl

theorem evalUnboxedFast_sound_2 {fk : FastKind} {ou0 ou1 : Option UVal}
    {v0 v1 : Val} {res : UVal}
    (hv0 : ∀ uv, ou0 = some uv → v0 = uv.toVal)
    (hv1 : ∀ uv, ou1 = some uv → v1 = uv.toVal)
    (h : evalUnboxedFast fk [ou0, ou1] = some res) :
    evalFast fk [v0, v1] = some res.toVal := by
  cases ou0 with
  | none =>
    cases fk <;> simp [evalUnboxedFast] at h
  | some uv0 =>
    cases ou1 with
    | none =>
      cases fk <;> cases uv0 <;> simp [evalUnboxedFast] at h
    | some uv1 =>
      have hv0' : v0 = uv0.toVal := hv0 uv0 rfl
      have hv1' : v1 = uv1.toVal := hv1 uv1 rfl
      subst hv0'; subst hv1'
      cases uv0 with
      | nil => cases fk <;> simp [evalUnboxedFast] at h
      | bool _ => cases fk <;> simp [evalUnboxedFast] at h
      | int x =>
        cases uv1 with
        | nil => cases fk <;> simp [evalUnboxedFast] at h
        | bool _ => cases fk <;> simp [evalUnboxedFast] at h
        | int y =>
          cases fk <;> simp only [evalUnboxedFast, evalFast, UVal.toVal] at h ⊢
          · exact checkedUInt_some_to_checkedI64 h
          · exact checkedUInt_some_to_checkedI64 h
          · exact checkedUInt_some_to_checkedI64 h
          · cases h; rfl
          · cases h; rfl
          · cases h; rfl
          · cases h; rfl
          · cases h; rfl
          · split at h
            · cases h
            · rename_i hcond
              simp [hcond]
              exact checkedUInt_some_to_checkedI64 h
          · split at h
            · cases h
            · rename_i hcond
              simp [hcond]
              exact checkedUInt_some_to_checkedI64 h
          · split at h
            · cases h
            · rename_i hcond
              simp only [hcond, Bool.false_eq_true, ↓reduceIte]
              split at h
              · rename_i hmod
                simp only [hmod, ↓reduceIte]
                exact checkedUInt_some_to_checkedI64 h
              · rename_i hmod
                simp only [hmod, Bool.false_eq_true, ↓reduceIte]
                exact checkedUInt_some_to_checkedI64 h
          · cases h
          · cases h
          · cases h
          · cases h
          · cases h

theorem evalUnboxedFast_readUArgs_sound {fk : FastKind} {u : URegs} {base : Regs}
    {b : Reg} {res : UVal}
    (h : evalUnboxedFast fk (readUArgs u b (fastArity fk)) = some res) :
    evalFast fk (readArgs (materializeRegs u base) b (fastArity fk)) = some res.toVal := by
  have hm : ∀ r uv, u r = some uv → materializeRegs u base r = uv.toVal := by
    intro r uv hu
    simp [materializeRegs, hu]
  cases fk <;> simp only [fastArity, readUArgs, readArgs] at h ⊢
  · exact evalUnboxedFast_sound_2 (hm b) (hm (b + 1)) h
  · exact evalUnboxedFast_sound_2 (hm b) (hm (b + 1)) h
  · exact evalUnboxedFast_sound_2 (hm b) (hm (b + 1)) h
  · exact evalUnboxedFast_sound_2 (hm b) (hm (b + 1)) h
  · exact evalUnboxedFast_sound_2 (hm b) (hm (b + 1)) h
  · exact evalUnboxedFast_sound_2 (hm b) (hm (b + 1)) h
  · exact evalUnboxedFast_sound_2 (hm b) (hm (b + 1)) h
  · exact evalUnboxedFast_sound_2 (hm b) (hm (b + 1)) h
  · exact evalUnboxedFast_sound_2 (hm b) (hm (b + 1)) h
  · exact evalUnboxedFast_sound_2 (hm b) (hm (b + 1)) h
  · exact evalUnboxedFast_sound_2 (hm b) (hm (b + 1)) h
  · exact evalUnboxedFast_sound_1 (hm b) h
  · exact evalUnboxedFast_sound_1 (hm b) h
  · exact evalUnboxedFast_sound_1 (hm b) h
  · exact evalUnboxedFast_sound_1 (hm b) h
  · exact evalUnboxedFast_sound_1 (hm b) h

/-- Atomic unboxed micro-ops corresponding 1-to-1 to the 11 scalar-safe boxed
    loop instructions in `Op`. -/
inductive UOp where
  | small (d : Nat) (n : Int)
  | const_ (d : Nat) (k : Nat)
  | move (d s : Nat)
  | take (d s : Nat)
  | drop (a b : Nat)
  | jump (t : Nat)
  | test (r : Nat) (flag : Bool) (t : Nat)
  | jumpF (r : Nat) (t : Nat)
  | jumpT (r : Nat) (t : Nat)
  | fast (d : Nat) (fk : FastKind) (b : Nat) (row : Nat)
  | recur (to from_ n : Nat) (t : Nat)
  deriving DecidableEq, Repr, BEq

/-- Corresponding boxed `Op` for each atomic `UOp`. -/
def UOp.toOp : UOp → Op
  | .small d n => .small d n
  | .const_ d k => .const_ d k
  | .move d s => .move d s
  | .take d s => .take d s
  | .drop a b => .drop a b
  | .jump t => .jump t
  | .test r flag t => .test r flag t
  | .jumpF r t => .jumpF r t
  | .jumpT r t => .jumpT r t
  | .fast d fk b row => .fast d fk b row
  | .recur to from_ n t => .recur to from_ n t

/-- Clear every register marked `true` by `clearMask` to `Val.nil` in a boxed `Regs`. -/
def Regs.applyClearMask (regs : Regs) (clearMask : Reg → Bool) : Regs :=
  fun x => if clearMask x then Val.nil else regs x

/-- Representation invariant established by `vm.rs::unbox_init` and preserved by all
    unboxed micro-ops: every `none` (`TAG_BOXED`) slot in `u` holds a heap object
    (`Val.heap id`) in `base`, while all scalar values (`nil`, `bool`, `int`) live
    in `u` as `some uv`. -/
def BoxedSlotsHeap (u : URegs) (base : Regs) : Prop :=
  ∀ r, u r = none → ∃ id, base r = .heap id

theorem boxedSlotsHeap_unboxRegs (regs : Regs) :
    BoxedSlotsHeap (unboxRegs regs) regs := by
  intro r hr
  cases h : regs r with
  | nil => simp [unboxRegs, unboxVal, h] at hr
  | bool _ => simp [unboxRegs, unboxVal, h] at hr
  | int _ => simp [unboxRegs, unboxVal, h] at hr
  | heap id => exact ⟨id, rfl⟩

/-- Write an unboxed scalar `uv` to `d`, clearing any `TAG_BOXED` backing slot in `base`
    (`vm.rs::clear_regs(g, &mut st, db)` followed by scalar mask/value update). -/
def uWriteScalar (u : URegs) (base : Regs) (d : Reg) (uv : UVal) : URegs × Regs :=
  (u.set d (some uv), base.set d .nil)

theorem uWriteScalar_materialize (u : URegs) (base : Regs) (d : Reg) (uv : UVal) :
    materializeRegs (u.set d (some uv)) (base.set d .nil) =
      (materializeRegs u base).set d uv.toVal := by
  funext x
  by_cases hx : x = d <;> simp [materializeRegs, URegs.set, Regs.set, hx]

theorem uWriteScalar_boxedSlotsHeap {u : URegs} {base : Regs}
    (h : BoxedSlotsHeap u base) (d : Reg) (uv : UVal) :
    BoxedSlotsHeap (u.set d (some uv)) (base.set d .nil) := by
  intro r hr
  by_cases hx : r = d
  · subst hx; simp [URegs.set] at hr
  · simp only [URegs.set, hx, ↓reduceIte] at hr
    simp only [Regs.set, hx, ↓reduceIte]
    exact h r hr

theorem uClearRange_materialize (u : URegs) (base : Regs) (lo hi : Nat) :
    materializeRegs (u.clearRange lo hi) (base.clearRange lo hi) =
      (materializeRegs u base).clearRange lo hi := by
  funext x
  by_cases hin : lo ≤ x ∧ x < hi <;>
    simp [materializeRegs, URegs.clearRange, Regs.clearRange, UVal.toVal, hin]

theorem uClearRange_boxedSlotsHeap {u : URegs} {base : Regs}
    (h : BoxedSlotsHeap u base) (lo hi : Nat) :
    BoxedSlotsHeap (u.clearRange lo hi) (base.clearRange lo hi) := by
  intro r hr
  by_cases hin : lo ≤ r ∧ r < hi
  · simp [URegs.clearRange, hin] at hr
  · simp only [URegs.clearRange, hin, ↓reduceIte] at hr
    simp only [Regs.clearRange, hin, ↓reduceIte]
    exact h r hr

theorem uClearMask_materialize (u : URegs) (base : Regs) (mask : Reg → Bool) :
    materializeRegs (u.applyClearMask mask) (base.applyClearMask mask) =
      (materializeRegs u base).applyClearMask mask := by
  funext x
  cases hm : mask x <;>
    simp [materializeRegs, URegs.applyClearMask, Regs.applyClearMask, UVal.toVal, hm]

theorem uClearMask_boxedSlotsHeap {u : URegs} {base : Regs}
    (h : BoxedSlotsHeap u base) (mask : Reg → Bool) :
    BoxedSlotsHeap (u.applyClearMask mask) (base.applyClearMask mask) := by
  intro r hr
  cases hm : mask r
  · simp only [URegs.applyClearMask, hm, Bool.false_eq_true, ↓reduceIte] at hr
    simp only [Regs.applyClearMask, hm, Bool.false_eq_true, ↓reduceIte]
    exact h r hr
  · simp [URegs.applyClearMask, hm] at hr

/-- In-place `Move` across both scalar and `TAG_BOXED` slots (`vm.rs::unboxed_copy_reg`
    + `boxed_move_take` with `is_take = false`): copies scalar slots in `u` (clearing
    any overwritten boxed slot in `base`) and copies `TAG_BOXED` slots directly in `base`
    without deopting. -/
def uMoveReg (u : URegs) (base : Regs) (d s : Reg) : URegs × Regs :=
  match u s with
  | some uv => (u.set d (some uv), base.set d .nil)
  | none => (u.set d none, base.set d (base s))

theorem uMoveReg_materialize (u : URegs) (base : Regs) (d s : Reg) :
    let p := uMoveReg u base d s
    materializeRegs p.1 p.2 = (materializeRegs u base).set d (materializeRegs u base s) := by
  dsimp only [uMoveReg]
  cases hs : u s with
  | some uv =>
    funext x
    by_cases hx : x = d <;> simp [materializeRegs, URegs.set, Regs.set, hs, hx]
  | none =>
    funext x
    by_cases hx : x = d <;> simp [materializeRegs, URegs.set, Regs.set, hs, hx]

theorem uMoveReg_boxedSlotsHeap {u : URegs} {base : Regs}
    (h : BoxedSlotsHeap u base) (d s : Reg) :
    let p := uMoveReg u base d s
    BoxedSlotsHeap p.1 p.2 := by
  dsimp only [uMoveReg]
  cases hs : u s with
  | some uv =>
    exact uWriteScalar_boxedSlotsHeap h d uv
  | none =>
    intro r hr
    by_cases hx : r = d
    · subst hx
      simp only [Regs.set_same]
      exact h s hs
    · simp only [URegs.set, hx, ↓reduceIte] at hr
      simp only [Regs.set, hx, ↓reduceIte]
      exact h r hr

/-- In-place `Take` across both scalar and `TAG_BOXED` slots (`vm.rs::unboxed_copy_reg`
    + `boxed_move_take` with `is_take = true`): moves `s` into `d` and clears `s` to
    `Val.nil` in both `u` and `base` (handling `d = s` identically as a no-op on
    materialized registers), preserving CADR-0065 unique heap ownership without deopting. -/
def uTakeReg (u : URegs) (base : Regs) (d s : Reg) : URegs × Regs :=
  match u s with
  | some uv =>
    ((u.set s (some .nil)).set d (some uv), (base.set s .nil).set d .nil)
  | none =>
    ((u.set s (some .nil)).set d none, (base.set s .nil).set d (base s))

theorem uTakeReg_materialize (u : URegs) (base : Regs) (d s : Reg) :
    let p := uTakeReg u base d s
    materializeRegs p.1 p.2 =
      ((materializeRegs u base).set s .nil).set d (materializeRegs u base s) := by
  dsimp only [uTakeReg]
  cases hs : u s with
  | some uv =>
    funext x
    by_cases hxd : x = d
    · subst hxd; simp [materializeRegs, URegs.set, Regs.set, hs]
    · by_cases hxs : x = s
      · subst hxs; simp [materializeRegs, URegs.set, Regs.set, hxd, UVal.toVal]
      · simp [materializeRegs, URegs.set, Regs.set, hxd, hxs]
  | none =>
    funext x
    by_cases hxd : x = d
    · subst hxd; simp [materializeRegs, URegs.set, Regs.set, hs]
    · by_cases hxs : x = s
      · subst hxs; simp [materializeRegs, URegs.set, Regs.set, hxd, UVal.toVal]
      · simp [materializeRegs, URegs.set, Regs.set, hxd, hxs]

theorem uTakeReg_boxedSlotsHeap {u : URegs} {base : Regs}
    (h : BoxedSlotsHeap u base) (d s : Reg) :
    let p := uTakeReg u base d s
    BoxedSlotsHeap p.1 p.2 := by
  dsimp only [uTakeReg]
  cases hs : u s with
  | some uv =>
    intro r hr
    by_cases hxd : r = d
    · subst hxd; simp [URegs.set] at hr
    · by_cases hxs : r = s
      · subst hxs; simp [URegs.set, hxd] at hr
      · simp only [URegs.set, hxd, hxs, ↓reduceIte] at hr
        simp only [Regs.set, hxd, hxs, ↓reduceIte]
        exact h r hr
  | none =>
    intro r hr
    by_cases hxd : r = d
    · subst hxd
      simp only [Regs.set_same]
      exact h s hs
    · by_cases hxs : r = s
      · subst hxs; simp [URegs.set, hxd] at hr
      · simp only [URegs.set, hxd, hxs, ↓reduceIte] at hr
        simp only [Regs.set, hxd, hxs, ↓reduceIte]
        exact h r hr

/-- Truthiness test in the unboxed register file (`vm.rs:2583` `(int_m | boxed_m | true_m)`):
    scalar slots use `UVal.truthy`, while `none` (`TAG_BOXED`) slots are always truthy
    because `Nil` and `Bool(false)` are always unboxed as scalar tags. -/
def uSlotTruthy (u : URegs) (r : Reg) : Bool :=
  match u r with
  | some uv => uv.truthy
  | none => true

theorem uSlotTruthy_eq_materialize {u : URegs} {base : Regs}
    (h : BoxedSlotsHeap u base) (r : Reg) :
    uSlotTruthy u r = (materializeRegs u base r).truthy := by
  cases hr : u r with
  | some uv =>
    simp [uSlotTruthy, materializeRegs, hr, UVal.truthy_toVal]
  | none =>
    obtain ⟨id, hid⟩ := h r hr
    simp [uSlotTruthy, materializeRegs, hr, hid, Val.truthy]

/-- Unboxed execution state: unboxed scalar register file `uregs`, boxed backing array
    `base` (for `TAG_BOXED` heap values), current boxed `pc`, and VM `ticks` counter. -/
structure UState where
  uregs : URegs
  base : Regs
  pc : Pc
  ticks : Nat

/-- Materialize an unboxed `UState` into its exact boxed `State`. -/
def UState.materialize (ust : UState) : State :=
  { regs := materializeRegs ust.uregs ust.base, pc := ust.pc, ticks := ust.ticks }

/-- Initialize an unboxed `UState` from a boxed `State` (`vm.rs::unbox_init`). -/
def UState.ofBoxed (st : State) : UState :=
  { uregs := unboxRegs st.regs, base := st.regs, pc := st.pc, ticks := st.ticks }

theorem UState.materialize_ofBoxed (st : State) :
    (UState.ofBoxed st).materialize = st := by
  cases st
  simp [UState.ofBoxed, UState.materialize, unbox_materialize_id]

theorem UState.boxedSlotsHeap_ofBoxed (st : State) :
    BoxedSlotsHeap (UState.ofBoxed st).uregs (UState.ofBoxed st).base :=
  boxedSlotsHeap_unboxRegs st.regs

/-- Sequential in-place take-then-set move across both scalar and `TAG_BOXED` slots
    for `UOp.recur` (`vm.rs:2728-2731`). -/
def uRecurMoveLoop (u : URegs) (base : Regs) (to from_ i : Nat) : Nat → URegs × Regs
  | 0 => (u, base)
  | k + 1 =>
    let p := uTakeReg u base (to + i) (from_ + i)
    uRecurMoveLoop p.1 p.2 to from_ (i + 1) k

def uRecurMove (u : URegs) (base : Regs) (to from_ n : Nat) : URegs × Regs :=
  uRecurMoveLoop u base to from_ 0 n

theorem uRecurMoveLoop_materialize (u : URegs) (base : Regs) (to from_ i k : Nat) :
    let p := uRecurMoveLoop u base to from_ i k
    materializeRegs p.1 p.2 = recurMoveLoop (materializeRegs u base) to from_ i k := by
  induction k generalizing u base i with
  | zero => rfl
  | succ k ih =>
    simp only [uRecurMoveLoop, recurMoveLoop]
    have hih := ih (uTakeReg u base (to + i) (from_ + i)).1
      (uTakeReg u base (to + i) (from_ + i)).2 (i + 1)
    have htake := uTakeReg_materialize u base (to + i) (from_ + i)
    dsimp only at hih htake ⊢
    rw [hih, htake]

theorem uRecurMove_materialize (u : URegs) (base : Regs) (to from_ n : Nat) :
    let p := uRecurMove u base to from_ n
    materializeRegs p.1 p.2 = recurMove (materializeRegs u base) to from_ n :=
  uRecurMoveLoop_materialize u base to from_ 0 n

theorem uRecurMoveLoop_boxedSlotsHeap {u : URegs} {base : Regs}
    (h : BoxedSlotsHeap u base) (to from_ i k : Nat) :
    let p := uRecurMoveLoop u base to from_ i k
    BoxedSlotsHeap p.1 p.2 := by
  induction k generalizing u base i with
  | zero => exact h
  | succ k ih =>
    simp only [uRecurMoveLoop]
    exact ih (uTakeReg_boxedSlotsHeap h (to + i) (from_ + i)) (i + 1)

theorem uRecurMove_boxedSlotsHeap {u : URegs} {base : Regs}
    (h : BoxedSlotsHeap u base) (to from_ n : Nat) :
    let p := uRecurMove u base to from_ n
    BoxedSlotsHeap p.1 p.2 :=
  uRecurMoveLoop_boxedSlotsHeap h to from_ 0 n

/-- Three-way outcome of an atomic unboxed micro-op (`vm.rs::run_unboxed_loop`):
    - `hit ust'`: stayed in the unboxed register file.
    - `handoff`: periodic `CANCEL_EVERY` (or tick-limit) `UnboxedExit::Jump(recur_pc)`
      exit before `eval::tick`; does NOT latch `deopted_mask`, allowing re-entry on
      the next back-edge after boxed `Op.recur` runs hooks/tick.
    - `deopt`: pre-mutation `UnboxedExit::Deopt(deopt_pc)` on non-integer operand,
      `i64` overflow, div/rem/mod by zero, epoch mismatch, or non-scalar constant;
      latches `deopted_mask` for the remainder of the current call. -/
inductive UnboxedStep where
  | hit (ust' : UState)
  | handoff
  | deopt

/-- Single atomic speculative unboxed step with `TAG_BOXED` in-place copy/take/branch
    support and optional `cancelEvery` periodic `Jump(recur_pc)` handoff (`256` in `vm.rs`). -/
def stepUnboxed (ctx : Ctx) (cancelEvery : Nat) (ust : UState) : UOp → UnboxedStep
  | .small d n =>
    let p := uWriteScalar ust.uregs ust.base d (.int n)
    .hit { uregs := p.1, base := p.2, pc := ust.pc + 1, ticks := ust.ticks }
  | .const_ d k =>
    match unboxVal (ctx.consts k) with
    | some uv =>
      let p := uWriteScalar ust.uregs ust.base d uv
      .hit { uregs := p.1, base := p.2, pc := ust.pc + 1, ticks := ust.ticks }
    | none => .deopt
  | .move d s =>
    let p := uMoveReg ust.uregs ust.base d s
    .hit { uregs := p.1, base := p.2, pc := ust.pc + 1, ticks := ust.ticks }
  | .take d s =>
    let p := uTakeReg ust.uregs ust.base d s
    .hit { uregs := p.1, base := p.2, pc := ust.pc + 1, ticks := ust.ticks }
  | .drop a b =>
    .hit { uregs := ust.uregs.clearRange a b,
           base := ust.base.clearRange a b,
           pc := ust.pc + 1,
           ticks := ust.ticks }
  | .jump t =>
    .hit { ust with pc := t }
  | .test r flag t =>
    let pc' := if uSlotTruthy ust.uregs r == flag then t else ust.pc + 1
    let p := uWriteScalar ust.uregs ust.base r .nil
    .hit { uregs := p.1, base := p.2, pc := pc', ticks := ust.ticks }
  | .jumpF r t =>
    if uSlotTruthy ust.uregs r then
      let p := uWriteScalar ust.uregs ust.base r .nil
      .hit { uregs := p.1, base := p.2, pc := ust.pc + 1, ticks := ust.ticks }
    else
      .hit { ust with pc := t }
  | .jumpT r t =>
    if uSlotTruthy ust.uregs r then
      .hit { ust with pc := t }
    else
      let p := uWriteScalar ust.uregs ust.base r .nil
      .hit { uregs := p.1, base := p.2, pc := ust.pc + 1, ticks := ust.ticks }
  | .fast d fk b _ =>
    if ctx.epochMatches then
      match evalUnboxedFast fk (readUArgs ust.uregs b (fastArity fk)) with
      | some uv =>
        let p := uWriteScalar ust.uregs ust.base d uv
        .hit { uregs := p.1, base := p.2, pc := ust.pc + 1, ticks := ust.ticks }
      | none => .deopt
    else
      .deopt
  | .recur to from_ n t =>
    if cancelEvery > 0 && (ust.ticks + 1) % cancelEvery == 0 then
      .handoff
    else
      match chargeTick ctx ust.ticks with
      | .error _ => .handoff
      | .ok ticks' =>
        let p := uRecurMove ust.uregs ust.base to from_ n
        .hit { uregs := p.1, base := p.2, pc := t, ticks := ticks' }

/-- `Option UState` view of `stepUnboxed`: returns `some ust'` on an unboxed hit, and
    `none` on any pre-mutation exit (`deopt` or `CANCEL_EVERY` `handoff`), leaving `ust`
    completely unmodified at `ust.pc`. -/
def evalUnboxedStep (ctx : Ctx) (ust : UState) (uop : UOp) (cancelEvery : Nat := 0) :
    Option UState :=
  match stepUnboxed ctx cancelEvery ust uop with
  | .hit ust' => some ust'
  | .handoff | .deopt => none

/-- Single-entry fuel-bounded speculative unboxed loop executor: runs in the unboxed
    register file while `evalUnboxedStep` hits, and on any `none` (deopt or periodic
    `cancelEvery` handoff) or loop exit materializes `ust` and resumes boxed `runSteps`. -/
def runUnboxedWithDeopt :
    Nat → Ctx → Array Op → (Pc → Option UOp) → Nat → UState → Outcome
  | 0, _, _, _, _, _ => .outOfFuel
  | fuel + 1, ctx, prog, decode, cancelEvery, ust =>
    match decode ust.pc with
    | some uop =>
      match evalUnboxedStep ctx ust uop cancelEvery with
      | some ust' => runUnboxedWithDeopt fuel ctx prog decode cancelEvery ust'
      | none => runSteps (fuel + 1) ctx prog ust.materialize
    | none => runSteps (fuel + 1) ctx prog ust.materialize

/-- Call-scoped hybrid executor modeling `vm.rs::step` + `dispatch_unboxed` +
    `run_unboxed_loop` including every-`cancelEvery`-steps `Jump(recur_pc)` handoff
    with subsequent unboxed re-entry AND per-call `deopted` latching on `.deopt`. -/
def runVmWithUnboxedLane :
    Nat → Ctx → Array Op → (Pc → Option UOp) → Nat → Bool → UState → Outcome
  | 0, _, _, _, _, _, _ => .outOfFuel
  | fuel + 1, ctx, prog, decode, cancelEvery, deopted, ust =>
    if deopted then
      runSteps (fuel + 1) ctx prog ust.materialize
    else
      match decode ust.pc with
      | none =>
        match step ctx prog ust.materialize with
        | .cont st' =>
          runVmWithUnboxedLane fuel ctx prog decode cancelEvery false (UState.ofBoxed st')
        | .ret v regs' ticks' => .ret v regs' ticks'
        | .error e regs' ticks' => .error e regs' ticks'
      | some uop =>
        match stepUnboxed ctx cancelEvery ust uop with
        | .hit ust' =>
          runVmWithUnboxedLane fuel ctx prog decode cancelEvery false ust'
        | .handoff =>
          match step ctx prog ust.materialize with
          | .cont st' =>
            runVmWithUnboxedLane fuel ctx prog decode cancelEvery false (UState.ofBoxed st')
          | .ret v regs' ticks' => .ret v regs' ticks'
          | .error e regs' ticks' => .error e regs' ticks'
        | .deopt =>
          runSteps (fuel + 1) ctx prog ust.materialize

/-- Phase 3 Theorem U3 (`unboxed_step_hit_sound`):
    Whenever `ust` satisfies `BoxedSlotsHeap` and `evalUnboxedStep ctx ust uop cancelEvery
    = some ust'`, `ust'` preserves `BoxedSlotsHeap` and executing the corresponding boxed
    instruction `uop.toOp` from `ust.materialize` transitions to the exact materialized
    state `ust'.materialize` (matching all registers, `pc`, and `ticks`). -/
theorem unboxed_step_hit_sound {ctx : Ctx} {ust ust' : UState} {uop : UOp}
    {cancelEvery : Nat}
    (hbox : BoxedSlotsHeap ust.uregs ust.base)
    (hhit : evalUnboxedStep ctx ust uop cancelEvery = some ust') :
    BoxedSlotsHeap ust'.uregs ust'.base ∧
    stepOp ctx ust.materialize uop.toOp = .cont ust'.materialize := by
  unfold evalUnboxedStep at hhit
  cases uop with
  | small d n =>
    simp only [stepUnboxed, Option.some.injEq] at hhit
    subst hhit
    refine ⟨uWriteScalar_boxedSlotsHeap hbox d (.int n), ?_⟩
    simp [UOp.toOp, stepOp, UState.materialize, uWriteScalar, uWriteScalar_materialize, UVal.toVal]
  | const_ d k =>
    simp only [stepUnboxed] at hhit
    cases hc : unboxVal (ctx.consts k) with
    | none => simp [hc] at hhit
    | some uv =>
      simp only [hc, Option.some.injEq] at hhit
      subst hhit
      have hv : uv.toVal = ctx.consts k := unboxVal_toVal_of_some hc
      refine ⟨uWriteScalar_boxedSlotsHeap hbox d uv, ?_⟩
      simp [UOp.toOp, stepOp, UState.materialize, uWriteScalar, uWriteScalar_materialize, hv]
  | move d s =>
    simp only [stepUnboxed, Option.some.injEq] at hhit
    subst hhit
    refine ⟨uMoveReg_boxedSlotsHeap hbox d s, ?_⟩
    have hm := uMoveReg_materialize ust.uregs ust.base d s
    dsimp only at hm
    simp [UOp.toOp, stepOp, UState.materialize, hm]
  | take d s =>
    simp only [stepUnboxed, Option.some.injEq] at hhit
    subst hhit
    refine ⟨uTakeReg_boxedSlotsHeap hbox d s, ?_⟩
    have hm := uTakeReg_materialize ust.uregs ust.base d s
    dsimp only at hm
    simp [UOp.toOp, stepOp, UState.materialize, hm]
  | drop a b =>
    simp only [stepUnboxed, Option.some.injEq] at hhit
    subst hhit
    refine ⟨uClearRange_boxedSlotsHeap hbox a b, ?_⟩
    simp [UOp.toOp, stepOp, UState.materialize, uClearRange_materialize]
  | jump t =>
    simp only [stepUnboxed, Option.some.injEq] at hhit
    subst hhit
    exact ⟨hbox, by simp [UOp.toOp, stepOp, UState.materialize]⟩
  | test r flag t =>
    simp only [stepUnboxed, Option.some.injEq] at hhit
    subst hhit
    refine ⟨uWriteScalar_boxedSlotsHeap hbox r .nil, ?_⟩
    have htr : uSlotTruthy ust.uregs r = (materializeRegs ust.uregs ust.base r).truthy :=
      uSlotTruthy_eq_materialize hbox r
    simp [UOp.toOp, stepOp, UState.materialize, uWriteScalar, uWriteScalar_materialize,
      UVal.toVal, htr]
  | jumpF r t =>
    simp only [stepUnboxed] at hhit
    have htr : uSlotTruthy ust.uregs r = (materializeRegs ust.uregs ust.base r).truthy :=
      uSlotTruthy_eq_materialize hbox r
    cases ht : uSlotTruthy ust.uregs r with
    | true =>
      simp only [ht, ↓reduceIte, Option.some.injEq] at hhit
      subst hhit
      rw [ht] at htr
      refine ⟨uWriteScalar_boxedSlotsHeap hbox r .nil, ?_⟩
      simp [UOp.toOp, stepOp, UState.materialize, uWriteScalar, uWriteScalar_materialize,
        UVal.toVal, ← htr]
    | false =>
      simp only [ht, Bool.false_eq_true, ↓reduceIte, Option.some.injEq] at hhit
      subst hhit
      rw [ht] at htr
      exact ⟨hbox, by simp [UOp.toOp, stepOp, UState.materialize, ← htr]⟩
  | jumpT r t =>
    simp only [stepUnboxed] at hhit
    have htr : uSlotTruthy ust.uregs r = (materializeRegs ust.uregs ust.base r).truthy :=
      uSlotTruthy_eq_materialize hbox r
    cases ht : uSlotTruthy ust.uregs r with
    | true =>
      simp only [ht, ↓reduceIte, Option.some.injEq] at hhit
      subst hhit
      rw [ht] at htr
      exact ⟨hbox, by simp [UOp.toOp, stepOp, UState.materialize, ← htr]⟩
    | false =>
      simp only [ht, Bool.false_eq_true, ↓reduceIte, Option.some.injEq] at hhit
      subst hhit
      rw [ht] at htr
      refine ⟨uWriteScalar_boxedSlotsHeap hbox r .nil, ?_⟩
      simp [UOp.toOp, stepOp, UState.materialize, uWriteScalar, uWriteScalar_materialize,
        UVal.toVal, ← htr]
  | fast d fk b row =>
    simp only [stepUnboxed] at hhit
    by_cases hepoch : ctx.epochMatches = true
    · simp only [hepoch, ↓reduceIte] at hhit
      cases hf : evalUnboxedFast fk (readUArgs ust.uregs b (fastArity fk)) with
      | none => simp [hf] at hhit
      | some uv =>
        simp only [hf, Option.some.injEq] at hhit
        subst hhit
        refine ⟨uWriteScalar_boxedSlotsHeap hbox d uv, ?_⟩
        have hfast : evalFast fk (readArgs (materializeRegs ust.uregs ust.base) b (fastArity fk)) =
            some uv.toVal := evalUnboxedFast_readUArgs_sound hf
        simp [UOp.toOp, stepOp, UState.materialize, hepoch, hfast, uWriteScalar,
          uWriteScalar_materialize]
    · simp [hepoch] at hhit
  | recur to from_ n t =>
    by_cases hcanc : (decide (cancelEvery > 0) && ((ust.ticks + 1) % cancelEvery == 0)) = true
    · simp [stepUnboxed, hcanc] at hhit
    · cases htick : chargeTick ctx ust.ticks with
      | error _ => simp [stepUnboxed, hcanc, htick] at hhit
      | ok ticks' =>
        simp only [stepUnboxed, hcanc, Bool.false_eq_true, ↓reduceIte, htick,
          Option.some.injEq] at hhit
        subst hhit
        refine ⟨uRecurMove_boxedSlotsHeap hbox to from_ n, ?_⟩
        have hmat := uRecurMove_materialize ust.uregs ust.base to from_ n
        dsimp only at hmat
        simp [UOp.toOp, stepOp, UState.materialize, htick, hmat]

/-- `k`-step (`k ≥ 0`) unboxed execution trace from `ust0` to `ust`. -/
inductive UnboxedTrace (ctx : Ctx) (prog : Array Op) (decode : Pc → Option UOp)
    (cancelEvery : Nat) : Nat → UState → UState → Prop where
  | refl (ust : UState) :
      UnboxedTrace ctx prog decode cancelEvery 0 ust ust
  | step {k : Nat} {ust0 ust1 ust2 : UState} {uop : UOp} :
      decode ust0.pc = some uop →
      prog[ust0.pc]? = some uop.toOp →
      evalUnboxedStep ctx ust0 uop cancelEvery = some ust1 →
      UnboxedTrace ctx prog decode cancelEvery k ust1 ust2 →
      UnboxedTrace ctx prog decode cancelEvery (k + 1) ust0 ust2

/-- `k` (`k ≥ 0`) boxed VM continuation steps (`0` steps = identity; `k + 1` steps = `ExecN`). -/
def BoxedSteps (ctx : Ctx) (prog : Array Op) : Nat → State → State → Prop
  | 0, st0, st => st = st0
  | k + 1, st0, st => ExecN ctx prog (.cont st) (k + 1) st0

theorem runSteps_of_boxedSteps {ctx : Ctx} {prog : Array Op} {k f : Nat}
    {st0 st : State} (hbs : BoxedSteps ctx prog k st0 st) :
    runSteps (k + f) ctx prog st0 = runSteps f ctx prog st := by
  cases k with
  | zero =>
    simp only [BoxedSteps] at hbs
    subst hbs
    simp
  | succ k' =>
    exact runSteps_of_execN_cont hbs rfl

theorem boxedSteps_prepend {ctx : Ctx} {prog : Array Op} {k : Nat}
    {s0 s1 s2 : State} (h01 : step ctx prog s0 = .cont s1)
    (h12 : BoxedSteps ctx prog k s1 s2) :
    BoxedSteps ctx prog (k + 1) s0 s2 := by
  cases k with
  | zero =>
    simp only [BoxedSteps] at h12
    subst h12
    exact .one h01
  | succ k' =>
    exact .step h01 h12

/-- Every `k`-step `UnboxedTrace` starting from an invariant-preserving `ust0` simulates
    `k` exact boxed VM steps (`BoxedSteps`) and preserves `BoxedSlotsHeap`. -/
theorem unboxedTrace_simulates_boxed {ctx : Ctx} {prog : Array Op}
    {decode : Pc → Option UOp} {cancelEvery k : Nat} {ust0 ust : UState}
    (hbox0 : BoxedSlotsHeap ust0.uregs ust0.base)
    (htrace : UnboxedTrace ctx prog decode cancelEvery k ust0 ust) :
    BoxedSlotsHeap ust.uregs ust.base ∧
    BoxedSteps ctx prog k ust0.materialize ust.materialize := by
  induction htrace with
  | refl _ =>
    exact ⟨hbox0, rfl⟩
  | @step k' u0 u1 u2 uop _ hprog hhit _ ih =>
    obtain ⟨hbox1, hso⟩ := unboxed_step_hit_sound hbox0 hhit
    have hstepBox : step ctx prog u0.materialize = .cont u1.materialize := by
      unfold step
      have hpc : u0.materialize.pc = u0.pc := rfl
      rw [hpc, hprog]
      exact hso
    obtain ⟨hbox2, hbs⟩ := ih hbox1
    exact ⟨hbox2, boxedSteps_prepend hstepBox hbs⟩

/-- Phase 3 Theorem U4 (`unboxed_step_deopt_sound`):
    Starting from ANY boxed entry state `st0 : State` (`UState.ofBoxed st0`, with zero
    assumed materialization equality), after `k` (`k ≥ 0`) successful unboxed steps
    reaching `{ uregs := u, base := base, pc := start_pc, ticks := ticks }`, if step
    `k + 1` at `start_pc` returns `evalUnboxedStep ... = none` (on `i64` overflow,
    div/rem/mod by zero, non-int/`Val.heap` operand, epoch mismatch, non-scalar constant,
    or `CANCEL_EVERY`/tick-limit handoff), then:
    1. There exists the unique `k`-step boxed state `st` (`BoxedSteps ctx prog k st0 st`),
    2. `{ regs := materializeRegs u base, pc := start_pc, ticks := ticks } = st` is
       DERIVED (zero registers or ticks were mutated before `none`), and
    3. Resuming boxed `runSteps` from `start_pc` yields the exact same `Outcome` and
       `ObsOutcome` as `runSteps f ctx prog st` and `runSteps (k + f) ctx prog st0`. -/
theorem unboxed_step_deopt_sound {ctx : Ctx} {prog : Array Op} {decode : Pc → Option UOp}
    {cancelEvery k : Nat} {st0 : State} {u : URegs} {base : Regs}
    {start_pc ticks : Nat} {uop : UOp}
    (htrace : UnboxedTrace ctx prog decode cancelEvery k (UState.ofBoxed st0)
      { uregs := u, base := base, pc := start_pc, ticks := ticks })
    (hdec : decode start_pc = some uop)
    (hdeopt : evalUnboxedStep ctx
      { uregs := u, base := base, pc := start_pc, ticks := ticks } uop cancelEvery = none) :
    ∃ st : State,
      BoxedSteps ctx prog k st0 st ∧
      { regs := materializeRegs u base, pc := start_pc, ticks := ticks } = st ∧
      (∀ f, runSteps f ctx prog { regs := materializeRegs u base, pc := start_pc, ticks := ticks } =
        runSteps f ctx prog st) ∧
      (∀ f, runSteps (k + f) ctx prog st0 =
        runSteps f ctx prog { regs := materializeRegs u base, pc := start_pc, ticks := ticks }) ∧
      (∀ f, (runSteps (k + f) ctx prog st0).obs =
        (runSteps f ctx prog { regs := materializeRegs u base, pc := start_pc, ticks := ticks }).obs) ∧
      (∀ f, runUnboxedWithDeopt (f + 1) ctx prog decode cancelEvery
        { uregs := u, base := base, pc := start_pc, ticks := ticks } =
        runSteps (f + 1) ctx prog st) := by
  obtain ⟨_, hbs⟩ := unboxedTrace_simulates_boxed (UState.boxedSlotsHeap_ofBoxed st0) htrace
  rw [UState.materialize_ofBoxed st0] at hbs
  let st : State := { regs := materializeRegs u base, pc := start_pc, ticks := ticks }
  refine ⟨st, hbs, rfl, ?_, ?_, ?_, ?_⟩
  · intro _; rfl
  · intro f
    exact runSteps_of_boxedSteps hbs
  · intro f
    rw [runSteps_of_boxedSteps hbs]
    rfl
  · intro f
    simp [runUnboxedWithDeopt, hdec, hdeopt, UState.materialize, st]

/-- End-to-end multi-step soundness of `runUnboxedWithDeopt` for any `cancelEvery` period:
    executing any number of speculative unboxed steps and atomically materializing on
    `none` or loop exit yields the exact same `Outcome` as boxed `runSteps`. -/
theorem runUnboxedWithDeopt_sound (fuel : Nat) {ctx : Ctx} {prog : Array Op}
    {decode : Pc → Option UOp} {cancelEvery : Nat}
    (hdecode : ∀ pc uop, decode pc = some uop → prog[pc]? = some uop.toOp)
    {ust : UState} (hbox : BoxedSlotsHeap ust.uregs ust.base) :
    runUnboxedWithDeopt fuel ctx prog decode cancelEvery ust =
      runSteps fuel ctx prog ust.materialize := by
  induction fuel generalizing ust with
  | zero => rfl
  | succ f ih =>
    simp only [runUnboxedWithDeopt]
    cases hdec : decode ust.pc with
    | none => rfl
    | some uop =>
      simp only
      cases hstep : evalUnboxedStep ctx ust uop cancelEvery with
      | none => rfl
      | some ust' =>
        simp only
        obtain ⟨hbox', hso⟩ := unboxed_step_hit_sound hbox hstep
        have hprog : prog[ust.pc]? = some uop.toOp := hdecode ust.pc uop hdec
        have hboxStep : step ctx prog ust.materialize = .cont ust'.materialize := by
          unfold step
          have hpc : ust.materialize.pc = ust.pc := rfl
          rw [hpc, hprog]
          exact hso
        rw [ih hbox']
        simp [runSteps, hboxStep]

/-- Entry-to-exit soundness from any boxed state `st`: unboxing via `UState.ofBoxed`
    and running `runUnboxedWithDeopt` equals boxed `runSteps fuel ctx prog st`. -/
theorem runUnboxedWithDeopt_from_boxed (fuel : Nat) {ctx : Ctx} {prog : Array Op}
    {decode : Pc → Option UOp} {cancelEvery : Nat} {st : State}
    (hdecode : ∀ pc uop, decode pc = some uop → prog[pc]? = some uop.toOp) :
    runUnboxedWithDeopt fuel ctx prog decode cancelEvery (UState.ofBoxed st) =
      runSteps fuel ctx prog st := by
  rw [runUnboxedWithDeopt_sound fuel hdecode (UState.boxedSlotsHeap_ofBoxed st),
    UState.materialize_ofBoxed]

/-- End-to-end soundness of the re-entrant hybrid executor `runVmWithUnboxedLane`:
    combining in-place `TAG_BOXED` moves/takes/branches/recurs, periodic `CANCEL_EVERY`
    (`cancelEvery`, e.g. `256`) `Jump(recur_pc)` handoff to boxed `Op.recur` + re-entry,
    and per-call `deopted` latching on `.deopt` produces the exact same `Outcome` as
    pure boxed `runSteps` for every fuel budget and every `cancelEvery`. -/
theorem unboxed_cancel_handoff_reentry_sound (fuel : Nat) {ctx : Ctx} {prog : Array Op}
    {decode : Pc → Option UOp} {cancelEvery : Nat}
    (hdecode : ∀ pc uop, decode pc = some uop → prog[pc]? = some uop.toOp)
    (deopted : Bool) {ust : UState} (hbox : BoxedSlotsHeap ust.uregs ust.base) :
    runVmWithUnboxedLane fuel ctx prog decode cancelEvery deopted ust =
      runSteps fuel ctx prog ust.materialize := by
  induction fuel generalizing deopted ust with
  | zero => rfl
  | succ f ih =>
    simp only [runVmWithUnboxedLane]
    cases deopted with
    | true => rfl
    | false =>
      simp only [Bool.false_eq_true, ↓reduceIte]
      cases hdec : decode ust.pc with
      | none =>
        simp only [runSteps]
        cases hs : step ctx prog ust.materialize with
        | cont st' =>
          dsimp only
          rw [ih false (UState.boxedSlotsHeap_ofBoxed st'), UState.materialize_ofBoxed]
        | ret _ _ _ => rfl
        | error _ _ _ => rfl
      | some uop =>
        simp only
        cases hsu : stepUnboxed ctx cancelEvery ust uop with
        | hit ust' =>
          simp only
          have hhit : evalUnboxedStep ctx ust uop cancelEvery = some ust' := by
            simp [evalUnboxedStep, hsu]
          obtain ⟨hbox', hso⟩ := unboxed_step_hit_sound hbox hhit
          have hprog : prog[ust.pc]? = some uop.toOp := hdecode ust.pc uop hdec
          have hboxStep : step ctx prog ust.materialize = .cont ust'.materialize := by
            unfold step
            have hpc : ust.materialize.pc = ust.pc := rfl
            rw [hpc, hprog]
            exact hso
          rw [ih false hbox']
          simp [runSteps, hboxStep]
        | handoff =>
          simp only [runSteps]
          cases hs : step ctx prog ust.materialize with
          | cont st' =>
            dsimp only
            rw [ih false (UState.boxedSlotsHeap_ofBoxed st'), UState.materialize_ofBoxed]
          | ret _ _ _ => rfl
          | error _ _ _ => rfl
        | deopt =>
          rfl

/-! #### Fused 3-Address Arithmetic & Compare-Branch Soundness -/

/-- Two register files agree on every register marked live by `live`. -/
def AgreeOn (live : Reg → Bool) (r1 r2 : Regs) : Prop :=
  ∀ r, live r = true → r1 r = r2 r

/-- `prog` contains the instruction list `ops` contiguously starting at `pc`. -/
def ProgSlice (prog : Array Op) (pc : Pc) : List Op → Prop
  | [] => True
  | op :: rest => prog[pc]? = some op ∧ ProgSlice prog (pc + 1) rest

theorem progSlice_append {prog : Array Op} {pc : Pc} {ops1 ops2 : List Op}
    (h : ProgSlice prog pc (ops1 ++ ops2)) :
    ProgSlice prog pc ops1 ∧ ProgSlice prog (pc + ops1.length) ops2 := by
  induction ops1 generalizing pc with
  | nil =>
    simpa [ProgSlice] using h
  | cons op rest ih =>
    simp only [List.cons_append, ProgSlice] at h ⊢
    obtain ⟨hop, hrest⟩ := h
    obtain ⟨h1, h2⟩ := ih hrest
    refine ⟨⟨hop, h1⟩, ?_⟩
    have hpc : pc + (rest.length + 1) = (pc + 1) + rest.length := by
      rw [Nat.add_comm rest.length 1, ← Nat.add_assoc]
    simpa [List.length_cons, hpc] using h2

theorem execN_trans {ctx : Ctx} {prog : Array Op} {k1 k2 : Nat} {s1 s2 : State} {r : StepResult}
    (h1 : ExecN ctx prog (.cont s2) k1 s1) (h2 : ExecN ctx prog r k2 s2) :
    ExecN ctx prog r (k1 + k2) s1 := by
  induction h1 with
  | one hstep =>
    have hadd : 1 + k2 = k2 + 1 := Nat.add_comm 1 k2
    rw [hadd]
    exact .step hstep h2
  | @step k' _ _ hstep _ ih =>
    have hadd : (k' + 1) + k2 = (k' + k2) + 1 := by omega
    rw [hadd]
    exact .step hstep ih

/-- Staging operand load immediately preceding `Op.fast` in a fused 3-address window:
    either already in place (0 boxed ops), `Op.small`, `Op.move`, or `Op.take`. -/
inductive StageOp where
  | inPlace
  | small (n : Int)
  | move (src : Reg)
  | take (src : Reg)
  deriving DecidableEq, Repr, BEq

/-- Boxed instruction(s) (0 or 1 op) emitted by a staging load into `slot`. -/
def StageOp.toOps (slot : Reg) : StageOp → List Op
  | .inPlace => []
  | .small n => [.small slot n]
  | .move src => [.move slot src]
  | .take src => [.take slot src]

/-- Whether this staging op mutates `slot`. -/
def StageOp.writesSlot : StageOp → Bool
  | .inPlace => false
  | _ => true

/-- Source register cleared to `Val.nil` when staging via `Op.take`. -/
def StageOp.takeSrc : StageOp → Option Reg
  | .take src => some src
  | _ => none

/-- Exact `clear_mask` contribution of staging `s` into `slot` (`vm.rs::try_fuse_fast`
    lines 1297-1332): clears BOTH the written dead scratch slot `slot` (`sm`) AND any
    `Take` source register `src`. -/
def StageOp.clearsReg (slot : Reg) : StageOp → Reg → Bool
  | .inPlace, _ => false
  | .small _, r => r == slot
  | .move _, r => r == slot
  | .take src, r => (r == slot) || (src == r)

theorem StageOp.clearsReg_of_ne {slot r : Reg} (s : StageOp) (hne : r ≠ slot) :
    s.clearsReg slot r = (s.takeSrc == some r) := by
  cases s with
  | inPlace => rfl
  | small _ => simp [StageOp.clearsReg, StageOp.takeSrc, hne]
  | move _ => simp [StageOp.clearsReg, StageOp.takeSrc, hne]
  | take src =>
    have hfalse : (r == slot) = false := beq_eq_false_iff_ne.mpr hne
    simp [StageOp.clearsReg, StageOp.takeSrc, hfalse]

/-- Read the unboxed operand value from pre-window `u` without mutating `u`. -/
def StageOp.evalU (u : URegs) (slot : Reg) : StageOp → Option UVal
  | .inPlace => u slot
  | .small n => some (.int n)
  | .move src => u src
  | .take src => u src

/-- Whether staging into `slot` reads register `r`. -/
def StageOp.readsReg (slot : Reg) (r : Reg) : StageOp → Prop
  | .inPlace => r = slot
  | .small _ => False
  | .move src => r = src
  | .take src => r = src

/-- Exact register-file transition performed by executing `s.toOps slot`. -/
def StageOp.stepRegs (regs : Regs) (slot : Reg) : StageOp → Regs
  | .inPlace => regs
  | .small n => regs.set slot (.int n)
  | .move src => regs.set slot (regs src)
  | .take src => (regs.set src .nil).set slot (regs src)

theorem StageOp.stepRegs_slot_eq_evalU {u : URegs} {base : Regs} {slot : Reg}
    {s : StageOp} {uv : UVal} (h : s.evalU u slot = some uv) :
    (s.stepRegs (materializeRegs u base) slot) slot = uv.toVal := by
  cases s with
  | inPlace =>
    simp only [StageOp.evalU] at h
    simp [StageOp.stepRegs, materializeRegs, h]
  | small n =>
    simp only [StageOp.evalU, Option.some.injEq] at h
    subst h
    simp [StageOp.stepRegs, UVal.toVal]
  | move src =>
    simp only [StageOp.evalU] at h
    simp [StageOp.stepRegs, materializeRegs, h]
  | take src =>
    simp only [StageOp.evalU] at h
    simp [StageOp.stepRegs, materializeRegs, h]

theorem StageOp.stepRegs_other {regs : Regs} {slot r : Reg} {s : StageOp}
    (hne : r ≠ slot) :
    (s.stepRegs regs slot) r =
      if s.takeSrc == some r then .nil else regs r := by
  cases s with
  | inPlace => simp [StageOp.stepRegs, StageOp.takeSrc]
  | small n => simp [StageOp.stepRegs, StageOp.takeSrc, Regs.set_ne regs (.int n) hne]
  | move src => simp [StageOp.stepRegs, StageOp.takeSrc, Regs.set_ne regs (regs src) hne]
  | take src =>
    simp only [StageOp.stepRegs, StageOp.takeSrc, Regs.set_ne _ _ hne]
    by_cases hsr : src = r
    · subst hsr; simp [Regs.set]
    · have hrs : r ≠ src := fun h => hsr h.symm
      simp [Regs.set, hrs, hsr]

theorem StageOp.stepRegs_unchanged_of_not_writes {regs : Regs} {slot : Reg} {s : StageOp}
    (h : s.writesSlot = false) : s.stepRegs regs slot = regs := by
  cases s <;> simp [StageOp.writesSlot, StageOp.stepRegs] at h ⊢

theorem StageOp.stepRegs_reads_preserved {regs : Regs} {slot0 slot1 : Reg}
    {s0 s1 : StageOp}
    (hno_slot : s0.writesSlot = true → ¬ s1.readsReg slot1 slot0)
    (hno_take : ∀ r0, s0.takeSrc = some r0 → ¬ s1.readsReg slot1 r0) :
    (s1.stepRegs (s0.stepRegs regs slot0) slot1) slot1 =
      (s1.stepRegs regs slot1) slot1 := by
  cases s1 with
  | inPlace =>
    simp only [StageOp.readsReg] at hno_slot hno_take
    change (s0.stepRegs regs slot0) slot1 = regs slot1
    by_cases hw : s0.writesSlot = true
    · have hne : slot1 ≠ slot0 := fun h => hno_slot hw h.symm
      rw [StageOp.stepRegs_other hne]
      cases ht : s0.takeSrc with
      | none => simp
      | some r0 =>
        have hr0 : r0 ≠ slot1 := hno_take r0 ht
        simp [hr0]
    · have hwf : s0.writesSlot = false := by cases hw' : s0.writesSlot <;> simp_all
      rw [StageOp.stepRegs_unchanged_of_not_writes hwf]
  | small n =>
    simp [StageOp.stepRegs]
  | move src =>
    simp only [StageOp.readsReg] at hno_slot hno_take
    change ((s0.stepRegs regs slot0).set slot1 ((s0.stepRegs regs slot0) src)) slot1 =
      (regs.set slot1 (regs src)) slot1
    rw [Regs.set_same, Regs.set_same]
    by_cases hw : s0.writesSlot = true
    · have hne : src ≠ slot0 := fun h => hno_slot hw h.symm
      rw [StageOp.stepRegs_other hne]
      cases ht : s0.takeSrc with
      | none => simp
      | some r0 =>
        have hr0 : r0 ≠ src := hno_take r0 ht
        simp [hr0]
    · have hwf : s0.writesSlot = false := by cases hw' : s0.writesSlot <;> simp_all
      rw [StageOp.stepRegs_unchanged_of_not_writes hwf]
  | take src =>
    simp only [StageOp.readsReg] at hno_slot hno_take
    change (((s0.stepRegs regs slot0).set src .nil).set slot1 ((s0.stepRegs regs slot0) src)) slot1 =
      ((regs.set src .nil).set slot1 (regs src)) slot1
    rw [Regs.set_same, Regs.set_same]
    by_cases hw : s0.writesSlot = true
    · have hne : src ≠ slot0 := fun h => hno_slot hw h.symm
      rw [StageOp.stepRegs_other hne]
      cases ht : s0.takeSrc with
      | none => simp
      | some r0 =>
        have hr0 : r0 ≠ src := hno_take r0 ht
        simp [hr0]
    · have hwf : s0.writesSlot = false := by cases hw' : s0.writesSlot <;> simp_all
      rw [StageOp.stepRegs_unchanged_of_not_writes hwf]

theorem StageOp.exec_cont {ctx : Ctx} {prog : Array Op} {slot : Reg} {s : StageOp}
    {st : State} {k : Nat} {r : StepResult}
    (hslice : ProgSlice prog st.pc (s.toOps slot))
    (hnext : ExecN ctx prog r k
      { regs := s.stepRegs st.regs slot, pc := st.pc + (s.toOps slot).length, ticks := st.ticks }) :
    ExecN ctx prog r ((s.toOps slot).length + k) st := by
  cases s with
  | inPlace =>
    simpa [StageOp.toOps, StageOp.stepRegs] using hnext
  | small n =>
    simp only [StageOp.toOps, ProgSlice] at hslice
    have hs : step ctx prog st =
        .cont { regs := st.regs.set slot (.int n), pc := st.pc + 1, ticks := st.ticks } := by
      simp [step, hslice.1, stepOp]
    have hadd : 1 + k = k + 1 := Nat.add_comm 1 k
    simpa [StageOp.toOps, StageOp.stepRegs, hadd] using ExecN.step hs hnext
  | move src =>
    simp only [StageOp.toOps, ProgSlice] at hslice
    have hs : step ctx prog st =
        .cont { regs := st.regs.set slot (st.regs src), pc := st.pc + 1, ticks := st.ticks } := by
      simp [step, hslice.1, stepOp]
    have hadd : 1 + k = k + 1 := Nat.add_comm 1 k
    simpa [StageOp.toOps, StageOp.stepRegs, hadd] using ExecN.step hs hnext
  | take src =>
    simp only [StageOp.toOps, ProgSlice] at hslice
    have hs : step ctx prog st =
        .cont { regs := (st.regs.set src .nil).set slot (st.regs src),
                pc := st.pc + 1, ticks := st.ticks } := by
      simp [step, hslice.1, stepOp]
    have hadd : 1 + k = k + 1 := Nat.add_comm 1 k
    simpa [StageOp.toOps, StageOp.stepRegs, hadd] using ExecN.step hs hnext

/-- Fused 3-address unboxed arithmetic / comparison micro-op combining optional
    staging loads into scratch slot `b` (and `b + 1` for binary ops) with
    `Op.fast dst fk b row`. -/
inductive FusedArithOp where
  | unary (dst : Reg) (fk : FastKind) (b : Reg) (row : Nat) (s0 : StageOp)
  | binary (dst : Reg) (fk : FastKind) (b : Reg) (row : Nat) (s0 s1 : StageOp)
  deriving DecidableEq, Repr, BEq

def FusedArithOp.dst : FusedArithOp → Reg
  | .unary dst _ _ _ _ => dst
  | .binary dst _ _ _ _ _ => dst

def FusedArithOp.toOps : FusedArithOp → List Op
  | .unary dst fk b row s0 => s0.toOps b ++ [.fast dst fk b row]
  | .binary dst fk b row s0 s1 => s0.toOps b ++ s1.toOps (b + 1) ++ [.fast dst fk b row]

/-- Exact `op.clear_mask` of `IOP_BIN` (`vm.rs::try_fuse_fast` lines 1297-1332):
    clears both written dead-scratch slots (`sm`: `b`, `b + 1`) AND any `Take` sources. -/
def FusedArithOp.clearMask : FusedArithOp → Reg → Bool
  | .unary _ _ b _ s0 => s0.clearsReg b
  | .binary _ _ b _ s0 s1 => fun r => s0.clearsReg b r || s1.clearsReg (b + 1) r

/-- Pre-mutation speculative evaluator for the value produced by `FusedArithOp`:
    checks `ctx.epochMatches`, scalar integer tags, and checked `i64` bounds
    without modifying any registers. -/
def FusedArithOp.evalVal (ctx : Ctx) (u : URegs) : FusedArithOp → Option UVal
  | .unary _ fk b _ s0 =>
    if ctx.epochMatches && fastArity fk == 1 then
      evalUnboxedFast fk [s0.evalU u b]
    else none
  | .binary _ fk b _ s0 s1 =>
    if ctx.epochMatches && fastArity fk == 2 then
      evalUnboxedFast fk [s0.evalU u b, s1.evalU u (b + 1)]
    else none

/-- Fused 3-address unboxed step (`vm.rs::IOP_BIN`): evaluates `evalVal` first; on
    `some uv`, clears `clearMask` (both `Take` sources and dead scratch `sm` across
    `uregs` and `base`) and writes `dst := uv`; on `none`, returns `none` with `ust`
    completely unmodified at the window-start `deopt_pc`. -/
def FusedArithOp.eval (ctx : Ctx) (ust : UState) (fop : FusedArithOp) : Option UState :=
  match fop.evalVal ctx ust.uregs with
  | none => none
  | some uv =>
    let u1 := ust.uregs.applyClearMask fop.clearMask
    let base1 := ust.base.applyClearMask fop.clearMask
    let p := uWriteScalar u1 base1 fop.dst uv
    some { uregs := p.1,
           base := p.2,
           pc := ust.pc + fop.toOps.length,
           ticks := ust.ticks }

/-- Well-formedness and dead-scratch liveness conditions for fusing staging
    loads with `Op.fast` relative to post-window live set `live`. -/
def FusedArithOp.Wf (live : Reg → Bool) : FusedArithOp → Prop
  | .unary dst fk b _ s0 =>
    fastArity fk = 1 ∧
    (s0.writesSlot = true → b ≠ dst → live b = false)
  | .binary dst fk b _ s0 s1 =>
    fastArity fk = 2 ∧
    (s0.writesSlot = true → ¬ s1.readsReg (b + 1) b) ∧
    (∀ r0, s0.takeSrc = some r0 → ¬ s1.readsReg (b + 1) r0) ∧
    (∀ r1, s1.takeSrc = some r1 → r1 ≠ b) ∧
    (s0.writesSlot = true → b ≠ dst → live b = false) ∧
    (s1.writesSlot = true → b + 1 ≠ dst → live (b + 1) = false)

/-- Phase 3 Theorem U5 (`unboxed_fused_arith_sound`):
    When `FusedArithOp.eval` succeeds (`some ust'`) on a well-formed fused
    3-address window (with dead scratch slots `b`/`b+1` unless overwritten by
    `dst`), `BoxedSlotsHeap` is preserved and the original multi-step boxed slice
    (`s0.toOps ++ (s1.toOps ++) [Op.fast dst fk b row]`) executes via `ExecN` to
    a boxed state `stBoxed` with identical `pc`, identical `ticks`, and `AgreeOn live`
    (including exact `clear_mask` clearing of both `Take` sources and dead scratch `sm`). -/
theorem unboxed_fused_arith_sound {ctx : Ctx} {prog : Array Op} {live : Reg → Bool}
    {ust ust' : UState} {fop : FusedArithOp}
    (hbox : BoxedSlotsHeap ust.uregs ust.base)
    (hwf : fop.Wf live)
    (hslice : ProgSlice prog ust.pc fop.toOps)
    (hhit : fop.eval ctx ust = some ust') :
    BoxedSlotsHeap ust'.uregs ust'.base ∧
    ∃ stBoxed,
      ExecN ctx prog (.cont stBoxed) fop.toOps.length ust.materialize ∧
      stBoxed.pc = ust'.pc ∧
      stBoxed.ticks = ust'.ticks ∧
      AgreeOn live stBoxed.regs ust'.materialize.regs := by
  unfold FusedArithOp.eval at hhit
  cases hval : fop.evalVal ctx ust.uregs with
  | none => simp [hval] at hhit
  | some uv =>
    simp only [hval, Option.some.injEq] at hhit
    subst hhit
    have hbox' : BoxedSlotsHeap
        ((ust.uregs.applyClearMask fop.clearMask).set fop.dst (some uv))
        ((ust.base.applyClearMask fop.clearMask).set fop.dst .nil) :=
      uWriteScalar_boxedSlotsHeap (uClearMask_boxedSlotsHeap hbox fop.clearMask) fop.dst uv
    refine ⟨hbox', ?_⟩
    cases fop with
    | unary dst fk b row s0 =>
      obtain ⟨harity, hdead0⟩ := hwf
      simp only [FusedArithOp.evalVal, harity, beq_self_eq_true, Bool.and_true] at hval
      by_cases hepoch : ctx.epochMatches = true
      · simp only [hepoch, ↓reduceIte] at hval
        simp only [FusedArithOp.toOps] at hslice ⊢
        obtain ⟨hsl0, hslFast⟩ := progSlice_append hslice
        simp only [ProgSlice] at hslFast
        let r0 := materializeRegs ust.uregs ust.base
        let r1 := s0.stepRegs r0 b
        have harg0 : ∀ uv0, s0.evalU ust.uregs b = some uv0 → r1 b = uv0.toVal :=
          fun _ h0 => StageOp.stepRegs_slot_eq_evalU h0
        have hfast_val : evalFast fk (readArgs r1 b (fastArity fk)) = some uv.toVal := by
          rw [harity]
          simp only [readArgs]
          exact evalUnboxedFast_sound_1 harg0 hval
        let stBoxed : State :=
          { regs := r1.set dst uv.toVal,
            pc := ust.pc + (s0.toOps b).length + 1,
            ticks := ust.ticks }
        have hstepFast : step ctx prog
            { regs := r1, pc := ust.pc + (s0.toOps b).length, ticks := ust.ticks } =
            .cont stBoxed := by
          simp [step, hslFast.1, stepOp, hepoch, hfast_val, stBoxed]
        have hexec : ExecN ctx prog (.cont stBoxed) ((s0.toOps b).length + 1)
            ust.materialize :=
          StageOp.exec_cont (slot := b) (s := s0) hsl0 (.one hstepFast)
        refine ⟨stBoxed, by simpa [List.length_append] using hexec, ?_, rfl, ?_⟩
        · simp [stBoxed, List.length_append, Nat.add_assoc]
        · intro r hlive
          simp only [stBoxed, UState.materialize, FusedArithOp.dst, FusedArithOp.clearMask,
            uWriteScalar, uWriteScalar_materialize, uClearMask_materialize]
          by_cases hrd : r = dst
          · subst hrd; simp [Regs.set]
          · simp only [Regs.set_ne _ _ hrd]
            by_cases hrb : r = b
            · subst hrb
              have hnw : s0.writesSlot = false := by
                cases hw : s0.writesSlot with
                | false => rfl
                | true =>
                  have hfalse := hdead0 hw hrd
                  rw [hfalse] at hlive
                  cases hlive
              have hreq : r1 r = r0 r := by
                simp [r1, StageOp.stepRegs_unchanged_of_not_writes hnw]
              have hcl : s0.clearsReg r r = false := by
                cases s0 <;> simp [StageOp.writesSlot, StageOp.clearsReg] at hnw ⊢
              simp [hreq, r0, Regs.applyClearMask, hcl]
            · have hother := StageOp.stepRegs_other (regs := r0) (slot := b) (r := r) (s := s0) hrb
              have hcl : s0.clearsReg b r = (s0.takeSrc == some r) :=
                StageOp.clearsReg_of_ne s0 hrb
              simp [r1, r0, hother, Regs.applyClearMask, hcl]
      · simp [hepoch] at hval
    | binary dst fk b row s0 s1 =>
      obtain ⟨harity, hnoSlot, hnoTake, hnoTakeB, hdead0, hdead1⟩ := hwf
      simp only [FusedArithOp.evalVal, harity, beq_self_eq_true, Bool.and_true] at hval
      by_cases hepoch : ctx.epochMatches = true
      · simp only [hepoch, ↓reduceIte] at hval
        simp only [FusedArithOp.toOps] at hslice ⊢
        obtain ⟨hsl01, hslFast⟩ := progSlice_append hslice
        obtain ⟨hsl0, hsl1⟩ := progSlice_append hsl01
        simp only [ProgSlice] at hslFast
        let r0 := materializeRegs ust.uregs ust.base
        let r1 := s0.stepRegs r0 b
        let r2 := s1.stepRegs r1 (b + 1)
        have harg0 : ∀ uv0, s0.evalU ust.uregs b = some uv0 → r2 b = uv0.toVal := by
          intro uv0 h0
          have hne : b ≠ b + 1 := Nat.ne_of_lt (Nat.lt_succ_self b)
          have hstep1 := StageOp.stepRegs_other (regs := r1) (slot := b + 1) (r := b) (s := s1) hne
          have hnotk : (s1.takeSrc == some b) = false := by
            cases ht : s1.takeSrc with
            | none => rfl
            | some r1' =>
              have hne' : r1' ≠ b := hnoTakeB r1' ht
              simp [hne']
          change (s1.stepRegs r1 (b + 1)) b = uv0.toVal
          rw [hstep1, hnotk]
          exact StageOp.stepRegs_slot_eq_evalU h0
        have harg1 : ∀ uv1, s1.evalU ust.uregs (b + 1) = some uv1 → r2 (b + 1) = uv1.toVal := by
          intro uv1 h1
          have hpres := StageOp.stepRegs_reads_preserved (regs := r0)
            (slot0 := b) (slot1 := b + 1) (s0 := s0) (s1 := s1) hnoSlot hnoTake
          rw [show r2 (b + 1) = (s1.stepRegs r0 (b + 1)) (b + 1) from hpres]
          exact StageOp.stepRegs_slot_eq_evalU h1
        have hfast_val : evalFast fk (readArgs r2 b (fastArity fk)) = some uv.toVal := by
          rw [harity]
          simp only [readArgs]
          exact evalUnboxedFast_sound_2 harg0 harg1 hval
        let stBoxed : State :=
          { regs := r2.set dst uv.toVal,
            pc := ust.pc + ((s0.toOps b).length + (s1.toOps (b + 1)).length) + 1,
            ticks := ust.ticks }
        have hpc_add : ust.pc + (s0.toOps b ++ s1.toOps (b + 1)).length =
            ust.pc + (s0.toOps b).length + (s1.toOps (b + 1)).length := by
          simp [List.length_append, Nat.add_assoc]
        have hstepFast : step ctx prog
            { regs := r2,
              pc := ust.pc + (s0.toOps b).length + (s1.toOps (b + 1)).length,
              ticks := ust.ticks } =
            .cont stBoxed := by
          have hslFast' : prog[ust.pc + (s0.toOps b).length + (s1.toOps (b + 1)).length]? =
              some (.fast dst fk b row) := by
            rw [← hpc_add]
            exact hslFast.1
          have hpc_eq : ust.pc + (s0.toOps b).length + (s1.toOps (b + 1)).length + 1 =
              stBoxed.pc := by
            simp [stBoxed, Nat.add_assoc]
          simp [step, hslFast', stepOp, hepoch, hfast_val, stBoxed, hpc_eq]
        have hexec1 : ExecN ctx prog (.cont stBoxed) ((s1.toOps (b + 1)).length + 1)
            { regs := r1, pc := ust.pc + (s0.toOps b).length, ticks := ust.ticks } :=
          StageOp.exec_cont (slot := b + 1) (s := s1) hsl1 (.one hstepFast)
        have hexec0 : ExecN ctx prog (.cont stBoxed)
            ((s0.toOps b).length + ((s1.toOps (b + 1)).length + 1))
            ust.materialize :=
          StageOp.exec_cont (slot := b) (s := s0) hsl0 hexec1
        have hlen_eq : (s0.toOps b ++ s1.toOps (b + 1) ++ [Op.fast dst fk b row]).length =
            (s0.toOps b).length + ((s1.toOps (b + 1)).length + 1) := by
          simp [List.length_append]
        refine ⟨stBoxed, by rw [hlen_eq]; exact hexec0, ?_, rfl, ?_⟩
        · simp [stBoxed, List.length_append, Nat.add_assoc]
        · intro r hlive
          simp only [stBoxed, UState.materialize, FusedArithOp.dst, FusedArithOp.clearMask,
            uWriteScalar, uWriteScalar_materialize, uClearMask_materialize]
          by_cases hrd : r = dst
          · subst hrd; simp [Regs.set]
          · simp only [Regs.set_ne _ _ hrd]
            have hr2 : r2 r = if s1.takeSrc == some r then .nil else r1 r := by
              by_cases hrb1 : r = b + 1
              · subst hrb1
                have hnw1 : s1.writesSlot = false := by
                  cases hw : s1.writesSlot with
                  | false => rfl
                  | true =>
                    have hfalse := hdead1 hw hrd
                    rw [hfalse] at hlive
                    cases hlive
                have hreq : r2 (b + 1) = r1 (b + 1) := by
                  simp [r2, StageOp.stepRegs_unchanged_of_not_writes hnw1]
                have htk1 : (s1.takeSrc == some (b + 1)) = false := by
                  cases s1 <;> simp [StageOp.writesSlot, StageOp.takeSrc] at hnw1 ⊢
                rw [hreq, htk1]
                rfl
              · exact StageOp.stepRegs_other (regs := r1) (slot := b + 1) (r := r) (s := s1) hrb1
            have hr1 : r1 r = if s0.takeSrc == some r then .nil else r0 r := by
              by_cases hrb0 : r = b
              · subst hrb0
                have hnw0 : s0.writesSlot = false := by
                  cases hw : s0.writesSlot with
                  | false => rfl
                  | true =>
                    have hfalse := hdead0 hw hrd
                    rw [hfalse] at hlive
                    cases hlive
                have hreq : r1 r = r0 r := by
                  simp [r1, StageOp.stepRegs_unchanged_of_not_writes hnw0]
                have htk0 : (s0.takeSrc == some r) = false := by
                  cases s0 <;> simp [StageOp.writesSlot, StageOp.takeSrc] at hnw0 ⊢
                rw [hreq, htk0]
                rfl
              · exact StageOp.stepRegs_other (regs := r0) (slot := b) (r := r) (s := s0) hrb0
            have hcl1 : s1.clearsReg (b + 1) r = (s1.takeSrc == some r) := by
              by_cases hrb1 : r = b + 1
              · subst hrb1
                have hnw1 : s1.writesSlot = false := by
                  cases hw : s1.writesSlot with
                  | false => rfl
                  | true =>
                    have hfalse := hdead1 hw hrd
                    rw [hfalse] at hlive
                    cases hlive
                cases s1 <;> simp [StageOp.writesSlot, StageOp.clearsReg, StageOp.takeSrc] at hnw1 ⊢
              · exact StageOp.clearsReg_of_ne s1 hrb1
            have hcl0 : s0.clearsReg b r = (s0.takeSrc == some r) := by
              by_cases hrb0 : r = b
              · subst hrb0
                have hnw0 : s0.writesSlot = false := by
                  cases hw : s0.writesSlot with
                  | false => rfl
                  | true =>
                    have hfalse := hdead0 hw hrd
                    rw [hfalse] at hlive
                    cases hlive
                cases s0 <;> simp [StageOp.writesSlot, StageOp.clearsReg, StageOp.takeSrc] at hnw0 ⊢
              · exact StageOp.clearsReg_of_ne s0 hrb0
            rw [hr2, hr1]
            simp only [Regs.applyClearMask, hcl0, hcl1]
            cases htk1 : (s1.takeSrc == some r) <;> cases htk0 : (s0.takeSrc == some r) <;> simp [r0]
      · simp [hepoch] at hval

/-- Fused unboxed compare-and-branch micro-op (`vm.rs::IOP_CMP`): combines staging loads +
    `Op.fast tmp fk b row` + `Op.test tmp flag target` into a single conditional jump,
    clearing `Take` sources, dead staging scratch `sm`, AND `tmp` (`cm |= 1u16 << dst`
    in `vm.rs:1373`). -/
structure FusedCmpBranchOp where
  arith : FusedArithOp
  flag : Bool
  target : Pc
  deriving DecidableEq, Repr, BEq

def FusedCmpBranchOp.toOps (cb : FusedCmpBranchOp) : List Op :=
  cb.arith.toOps ++ [.test cb.arith.dst cb.flag cb.target]

/-- Exact `op.clear_mask` of `IOP_CMP` (`vm.rs:1373` `cm |= 1u16 << dst`). -/
def FusedCmpBranchOp.clearMask (cb : FusedCmpBranchOp) : Reg → Bool :=
  fun r => cb.arith.clearMask r || (r == cb.arith.dst)

/-- Pre-mutation speculative compare-and-branch step: checks `ctx.epochMatches`,
    scalar integer tags, and checked `i64` bounds first; on `some uv`, applies
    `cb.clearMask` across `uregs` and `base` and branches; on `none`, returns `none`
    with `ust` completely untouched at the window-start `deopt_pc`. -/
def FusedCmpBranchOp.eval (ctx : Ctx) (ust : UState) (cb : FusedCmpBranchOp) : Option UState :=
  match cb.arith.evalVal ctx ust.uregs with
  | none => none
  | some uv =>
    let pc' := if uv.truthy == cb.flag then cb.target else ust.pc + cb.toOps.length
    some { uregs := ust.uregs.applyClearMask cb.clearMask,
           base := ust.base.applyClearMask cb.clearMask,
           pc := pc',
           ticks := ust.ticks }

/-- Well-formedness and dead-register liveness conditions for `FusedCmpBranchOp`:
    the comparison temporary `tmp = cb.arith.dst` and any written staging scratch
    slots `b`/`b+1` are dead on BOTH branch targets (`liveTaken` and `liveFall`). -/
def FusedCmpBranchOp.Wf (liveTaken liveFall : Reg → Bool) (cb : FusedCmpBranchOp) : Prop :=
  let tmp := cb.arith.dst
  liveTaken tmp = false ∧
  liveFall tmp = false ∧
  cb.arith.Wf (fun r => decide (r = tmp) || liveTaken r) ∧
  cb.arith.Wf (fun r => decide (r = tmp) || liveFall r)

/-- Phase 3 Theorem U6 (`unboxed_fused_cmp_branch_sound`):
    When `FusedCmpBranchOp.eval` succeeds (`some ust'`) on a well-formed
    compare-and-branch window (with `tmp` and fused scratch `b`/`b+1` dead on
    both branch targets), `BoxedSlotsHeap` is preserved and the original multi-step
    boxed slice (`staging ++ [Op.fast tmp fk b row, Op.test tmp flag target]`)
    executes via `ExecN` to a boxed state `stBoxed` with identical branch target
    `pc`, identical `ticks`, and `AgreeOn` on the active branch target's live
    register set (preserving exact `clear_mask` clearing of `Take` sources, dead
    scratch `sm`, and `tmp`). -/
theorem unboxed_fused_cmp_branch_sound {ctx : Ctx} {prog : Array Op}
    {liveTaken liveFall : Reg → Bool}
    {ust ust' : UState} {cb : FusedCmpBranchOp}
    (hbox : BoxedSlotsHeap ust.uregs ust.base)
    (hwf : cb.Wf liveTaken liveFall)
    (hslice : ProgSlice prog ust.pc cb.toOps)
    (hhit : cb.eval ctx ust = some ust') :
    BoxedSlotsHeap ust'.uregs ust'.base ∧
    ∃ stBoxed,
      ExecN ctx prog (.cont stBoxed) cb.toOps.length ust.materialize ∧
      stBoxed.pc = ust'.pc ∧
      stBoxed.ticks = ust'.ticks ∧
      ((ust'.pc = cb.target ∧ AgreeOn liveTaken stBoxed.regs ust'.materialize.regs) ∨
       (ust'.pc = ust.pc + cb.toOps.length ∧
        AgreeOn liveFall stBoxed.regs ust'.materialize.regs)) := by
  obtain ⟨hdeadT, hdeadF, hwfT, hwfF⟩ := hwf
  unfold FusedCmpBranchOp.eval at hhit
  cases hval : cb.arith.evalVal ctx ust.uregs with
  | none => simp [hval] at hhit
  | some uv =>
    simp only [hval, Option.some.injEq] at hhit
    subst hhit
    refine ⟨uClearMask_boxedSlotsHeap hbox cb.clearMask, ?_⟩
    simp only [FusedCmpBranchOp.toOps] at hslice ⊢
    obtain ⟨hslArith, hslTest⟩ := progSlice_append hslice
    simp only [ProgSlice] at hslTest
    let tmp := cb.arith.dst
    let u1 := ust.uregs.applyClearMask cb.arith.clearMask
    let base1 := ust.base.applyClearMask cb.arith.clearMask
    let pMid := uWriteScalar u1 base1 tmp uv
    let ustMid : UState :=
      { uregs := pMid.1,
        base := pMid.2,
        pc := ust.pc + cb.arith.toOps.length,
        ticks := ust.ticks }
    have harithHit : cb.arith.eval ctx ust = some ustMid := by
      simp [FusedArithOp.eval, hval, ustMid, pMid, u1, base1, tmp]
    by_cases hbr : (uv.truthy == cb.flag) = true
    · obtain ⟨_, stMid, hexecA, hpcMid, hticksMid, hagreeMid⟩ :=
        unboxed_fused_arith_sound hbox hwfT hslArith harithHit
      have htmp_val : stMid.regs tmp = uv.toVal := by
        have hliveTmp : (decide (tmp = tmp) || liveTaken tmp) = true := by simp
        have h := hagreeMid tmp hliveTmp
        simpa [ustMid, pMid, uWriteScalar, UState.materialize, uWriteScalar_materialize] using h
      let stBoxed : State :=
        { regs := stMid.regs.set tmp .nil, pc := cb.target, ticks := ust.ticks }
      have hstepTest : step ctx prog stMid = .cont stBoxed := by
        simp [step, hpcMid, ustMid, hslTest.1, stepOp, htmp_val, hbr, hticksMid, stBoxed, tmp]
      have hexec : ExecN ctx prog (.cont stBoxed) (cb.arith.toOps.length + 1)
          ust.materialize :=
        execN_trans hexecA (.one hstepTest)
      refine ⟨stBoxed, by simpa [List.length_append] using hexec, ?_, rfl, Or.inl ⟨?_, ?_⟩⟩
      · simp [stBoxed, hbr]
      · simp [hbr]
      · intro r hlive
        have hne : r ≠ tmp := by
          intro hEq
          subst hEq
          rw [hdeadT] at hlive
          cases hlive
        have hlive' : (decide (r = tmp) || liveTaken r) = true := by simp [hlive]
        have hmid := hagreeMid r hlive'
        have hr_ne_tmp : (r == tmp) = false := beq_eq_false_iff_ne.mpr hne
        simp only [stBoxed, Regs.set_ne _ _ hne, hmid, ustMid, pMid, u1, base1, uWriteScalar,
          UState.materialize, uWriteScalar_materialize, uClearMask_materialize,
          FusedCmpBranchOp.clearMask, Regs.applyClearMask, tmp] at hr_ne_tmp ⊢
        simp [hr_ne_tmp]
    · have hbrf : (uv.truthy == cb.flag) = false := Bool.eq_false_iff.mpr hbr
      obtain ⟨_, stMid, hexecA, hpcMid, hticksMid, hagreeMid⟩ :=
        unboxed_fused_arith_sound hbox hwfF hslArith harithHit
      have htmp_val : stMid.regs tmp = uv.toVal := by
        have hliveTmp : (decide (tmp = tmp) || liveFall tmp) = true := by simp
        have h := hagreeMid tmp hliveTmp
        simpa [ustMid, pMid, uWriteScalar, UState.materialize, uWriteScalar_materialize] using h
      let stBoxed : State :=
        { regs := stMid.regs.set tmp .nil,
          pc := ust.pc + cb.arith.toOps.length + 1,
          ticks := ust.ticks }
      have hstepTest : step ctx prog stMid = .cont stBoxed := by
        simp [step, hpcMid, ustMid, hslTest.1, stepOp, htmp_val, hbrf, hticksMid, stBoxed, tmp]
      have hexec : ExecN ctx prog (.cont stBoxed) (cb.arith.toOps.length + 1)
          ust.materialize :=
        execN_trans hexecA (.one hstepTest)
      refine ⟨stBoxed, by simpa [List.length_append] using hexec, ?_, rfl, Or.inr ⟨?_, ?_⟩⟩
      · simp [stBoxed, hbrf, List.length_append, Nat.add_assoc]
      · simp [hbrf, List.length_append]
      · intro r hlive
        have hne : r ≠ tmp := by
          intro hEq
          subst hEq
          rw [hdeadF] at hlive
          cases hlive
        have hlive' : (decide (r = tmp) || liveFall r) = true := by simp [hlive]
        have hmid := hagreeMid r hlive'
        have hr_ne_tmp : (r == tmp) = false := beq_eq_false_iff_ne.mpr hne
        simp only [stBoxed, Regs.set_ne _ _ hne, hmid, ustMid, pMid, u1, base1, uWriteScalar,
          UState.materialize, uWriteScalar_materialize, uClearMask_materialize,
          FusedCmpBranchOp.clearMask, Regs.applyClearMask, tmp] at hr_ne_tmp ⊢
        simp [hr_ne_tmp]

/-- Pre-mutation window-start deopt soundness for fused 3-address `IOP_BIN` and
    `IOP_CMP`: when `eval` returns `none` (on non-int operand, `i64` overflow,
    div/rem/mod by zero, or epoch mismatch), zero staging `Move`/`Take` writes or
    `clear_mask` clears occurred, so `ust.materialize` is the exact pre-window
    boxed state at `deopt_pc = ust.pc` and resuming boxed `runSteps` executes the
    original unfused staging + `Op.fast` fallback identically. -/
theorem unboxed_fused_deopt_sound {ctx : Ctx} {prog : Array Op}
    {decode : Pc → Option UOp} {cancelEvery k : Nat} {st0 : State} {ust : UState}
    (htrace : UnboxedTrace ctx prog decode cancelEvery k (UState.ofBoxed st0) ust)
    {fop : FusedArithOp} (hdeopt : fop.eval ctx ust = none) :
    fop.evalVal ctx ust.uregs = none ∧
    ∃ st : State,
      BoxedSteps ctx prog k st0 st ∧
      ust.materialize = st ∧
      ∀ f, runSteps (k + f) ctx prog st0 = runSteps f ctx prog ust.materialize := by
  have hval : fop.evalVal ctx ust.uregs = none := by
    unfold FusedArithOp.eval at hdeopt
    cases hv : fop.evalVal ctx ust.uregs with
    | none => rfl
    | some _ => simp [hv] at hdeopt
  obtain ⟨_, hbs⟩ := unboxedTrace_simulates_boxed (UState.boxedSlotsHeap_ofBoxed st0) htrace
  rw [UState.materialize_ofBoxed st0] at hbs
  exact ⟨hval, ust.materialize, hbs, rfl, fun _ => runSteps_of_boxedSteps hbs⟩

/-- Soundness predicate for a per-PC liveness map `liveAt : Pc → Reg → Bool`:
    any two states at the same `(pc, ticks)` agreeing on `liveAt pc` step in
    lockstep to identical observable outcomes or to matching `(pc', ticks')`
    agreeing on `liveAt pc'`. -/
def LiveSound (ctx : Ctx) (prog : Array Op) (liveAt : Pc → Reg → Bool) : Prop :=
  ∀ s1 s2,
    s1.pc = s2.pc →
    s1.ticks = s2.ticks →
    AgreeOn (liveAt s1.pc) s1.regs s2.regs →
    match step ctx prog s1, step ctx prog s2 with
    | .cont s1', .cont s2' =>
      s1'.pc = s2'.pc ∧ s1'.ticks = s2'.ticks ∧ AgreeOn (liveAt s1'.pc) s1'.regs s2'.regs
    | .ret v1 _ t1, .ret v2 _ t2 => v1 = v2 ∧ t1 = t2
    | .error e1 _ t1, .error e2 _ t2 => e1 = e2 ∧ t1 = t2
    | _, _ => False

/-- Live-register agreement lifts to full observable outcome equivalence
    (`ObsOutcome`) via Phase 2's `ObsWindowBisim`, bridging `AgreeOn live` from
    `unboxed_fused_arith_sound` and `unboxed_fused_cmp_branch_sound` to
    end-to-end observable equivalence (`ProgObsEquiv`). -/
theorem live_agree_obs_equiv {ctx : Ctx} {prog : Array Op} {liveAt : Pc → Reg → Bool}
    (hlive : LiveSound ctx prog liveAt) {s1 s2 : State}
    (hpc : s1.pc = s2.pc) (hticks : s1.ticks = s2.ticks)
    (hagree : AgreeOn (liveAt s1.pc) s1.regs s2.regs)
    (obs : ObsOutcome) (hne : obs ≠ .outOfFuel) :
    (∃ f1, (runSteps f1 ctx prog s1).obs = obs) ↔
    (∃ f2, (runSteps f2 ctx prog s2).obs = obs) := by
  have hbisim : ObsWindowBisim ctx prog prog
      (fun a b => a.pc = b.pc ∧ a.ticks = b.ticks ∧ AgreeOn (liveAt a.pc) a.regs b.regs) := by
    intro a b ⟨hapc, haticks, haagree⟩
    have hs := hlive a b hapc haticks haagree
    cases h1 : step ctx prog a with
    | cont a' =>
      rw [h1] at hs
      cases h2 : step ctx prog b with
      | cont b' =>
        rw [h2] at hs
        exact .cont 1 1 a' b' (.one h1) (.one h2) hs
      | ret _ _ _ => rw [h2] at hs; exact False.elim hs
      | error _ _ _ => rw [h2] at hs; exact False.elim hs
    | ret v1 r1 t1 =>
      rw [h1] at hs
      cases h2 : step ctx prog b with
      | cont _ => rw [h2] at hs; exact False.elim hs
      | ret v2 r2 t2 =>
        rw [h2] at hs
        obtain ⟨hv, ht⟩ := hs
        subst hv; subst ht
        exact .ret 1 1 v1 r1 r2 t1 (.one h1) (.one h2)
      | error _ _ _ => rw [h2] at hs; exact False.elim hs
    | error e1 r1 t1 =>
      rw [h1] at hs
      cases h2 : step ctx prog b with
      | cont _ => rw [h2] at hs; exact False.elim hs
      | ret _ _ _ => rw [h2] at hs; exact False.elim hs
      | error e2 r2 t2 =>
        rw [h2] at hs
        obtain ⟨he, ht⟩ := hs
        subst he; subst ht
        exact .error 1 1 e1 r1 r2 t1 (.one h1) (.one h2)
  exact obsWindowBisim_iff hbisim ⟨hpc, hticks, hagree⟩ obs hne

end CalcCore.VmEquiv

/-! ## 7. Mechanical Trust-Boundary Audit

### Modeled Core vs. Unmodeled `vm.rs` Trust Boundary
- **Formalized 12-instruction core subset (`Op`):** `small`, `const_`, `move`,
  `take`, `drop`, `jump`, `test`, `jumpF`, `jumpT`, `fast`, `recur`, `ret`.
  All Phase 2 peephole and jump-threading rewrites (`J1`, `J2`, `D1`, `M1`, `M2`)
  match and emit instructions strictly within this 12-instruction subset.
- **Formalized Phase 3 unboxed speculative `i64` loop lane (`UVal`, `UState`,
  `UOp`, `FusedArithOp`, `FusedCmpBranchOp`):**
  - Models the unboxed scalar register file (`nil`, `bool`, `int`) paired with
    mutable `TAG_BOXED` backing slots (`base : Regs`) under `BoxedSlotsHeap`,
    proving exact round-trip materialization (`unbox_materialize_id`), CADR-0065
    heap `refCount` preservation (`unbox_preserves_heap_refCount`), and in-place
    `TAG_BOXED` `move`, `take`, `drop`, `test`, `jumpF`, `jumpT`, and `recur`
    semantics (`uMoveReg`, `uTakeReg`, `uSlotTruthy`, `uRecurMove`).
  - Models checked 64-bit signed arithmetic (`inI64`, `evalUnboxedFast`) across
    all 16 `FastKind` operations, multi-step `UnboxedTrace` simulation and
    derived (non-assumed) pre-mutation atomic deopt soundness from any boxed
    entry state `UState.ofBoxed st0` (`unboxed_step_hit_sound`,
    `unboxed_step_deopt_sound`, `runUnboxedWithDeopt_sound`,
    `runUnboxedWithDeopt_from_boxed`), and the periodic `CANCEL_EVERY`
    `Jump(recur_pc)` handoff to boxed `Op.recur` with subsequent unboxed
    re-entry and per-call `deopted` latching (`runVmWithUnboxedLane`,
    `unboxed_cancel_handoff_reentry_sound`).
  - Models fused 3-address arithmetic (`IOP_BIN`) and compare-and-branch
    (`IOP_CMP`) lowering, including exact `clear_mask` clearing of `Take`
    sources, written dead staging scratch slots (`sm`: `b`, `b + 1`), and `tmp`
    (`cm |= 1u16 << dst`), plus pre-mutation window-start deopt
    (`unboxed_fused_arith_sound`, `unboxed_fused_cmp_branch_sound`,
    `unboxed_fused_deopt_sound`, `live_agree_obs_equiv`).
- **Unmodeled `vm.rs` compiler, instructions, side-tables & allocator guards
  (verified by Gate B tests, not Lean proofs):**
  - Non-core instructions and `More` side-tables (`Var`, `Global`, `Up`,
    `Closure`, `Bind`, `Case`, `Call`, `Core`, `Vec`, `Map`, `Tree`,
    `More::cases`, `More::loops`, `More::iloops`, and optional line tables).
  - The Rust compile-time loop-region recognizer (`lower_iloop`), backward
    dataflow solver (`before`/`after` establishing `LiveSound`), 12-byte `IOp`
    bitpacking / 10-bit branch-target patching / `unary_as_binimm` encoding, and
    entry-block `header_int_mask` copy-origin tracing (`dispatch_unboxed`).
  - Heap-allocator `OutOfMemory` timing (`mem::low()` checked at loop entry and
    every `CANCEL_EVERY` steps via boxed `eval::tick`, while `boxed_move_take`
    cloning an inline `Value::BigInt` inside the loop allocates on the heap) and
    `Ret` direct loop exits (`IOP_RET`).
  - Exact runtime parity for these unmodeled seams (including mid-loop
    `i64 -> BigInt` overflow, div-by-zero line numbers via `ClojureApp`, dynamic
    type changes, `CANCEL_EVERY`/`BUSY_AFTER` preemption hooks, and CADR-0065
    heap peaks) rests on Gate B (`gate_b_unboxed_speculative_deopt_and_parity`),
    `tests/vm.rs`, and `tests/vm_heap.rs`.

### Multi-Window Composition & `run()` Clearing Boundary
- `vm.rs::peephole()` performs simultaneous non-overlapping left-to-right
  compaction of `J1`, `J2`, `D1`, `M1`, and `M2` windows while remapping all
  branch/loop/case targets and optional line tables.
- Because the selected rewrite windows are pairwise disjoint and no branch or
  side-table target enters any window interior, simultaneous left-to-right
  compaction produces the exact same bytecode as applying each single-window
  replacement sequentially from right to left (highest `wStart` first, so
  earlier window PCs are unchanged until their own turn).
- Composing those single-window theorems via `progObsEquiv_of_progEquiv` (for
  full-`ProgEquiv` steps `J1`, `J2`, `D1`) and `progObsEquiv_trans` (combining
  them with observable-`ProgObsEquiv` steps `M1`, `M2`) yields end-to-end
  `ProgObsEquiv` for the full peephole pass, relying on `vm.rs::run()` calling
  `clear(&mut regs)` immediately on both `Ok` and `Err` with zero intervening
  allocations so dead final register differences at `.ret`/`.error` are
  unobservable.
-/

#print axioms CalcCore.VmEquiv.runSteps_mono
#print axioms CalcCore.VmEquiv.progEquiv_refl
#print axioms CalcCore.VmEquiv.progEquiv_symm
#print axioms CalcCore.VmEquiv.progEquiv_trans
#print axioms CalcCore.VmEquiv.windowBisim_iff
#print axioms CalcCore.VmEquiv.peephole_window_progEquivUnder
#print axioms CalcCore.VmEquiv.peephole_window_progEquiv
#print axioms CalcCore.VmEquiv.small_take_fusion
#print axioms CalcCore.VmEquiv.small_take_fusion_progEquiv
#print axioms CalcCore.VmEquiv.take_drop_elim
#print axioms CalcCore.VmEquiv.take_drop_elim_progEquiv
#print axioms CalcCore.VmEquiv.take_preserves_unique_heap_ref
#print axioms CalcCore.VmEquiv.move_aliases_unique_heap_ref
#print axioms CalcCore.VmEquiv.progObsEquiv_of_progEquiv
#print axioms CalcCore.VmEquiv.progObsEquiv_trans
#print axioms CalcCore.VmEquiv.peephole_window_progObsEquiv
#print axioms CalcCore.VmEquiv.jump_thread_jump_progEquiv
#print axioms CalcCore.VmEquiv.jump_thread_ret_progEquiv
#print axioms CalcCore.VmEquiv.drop_overwrite_elim_progEquiv
#print axioms CalcCore.VmEquiv.drop_ret_elim_progObsEquiv
#print axioms CalcCore.VmEquiv.take_ret_elim_progObsEquiv
#print axioms CalcCore.VmEquiv.unbox_materialize_id
#print axioms CalcCore.VmEquiv.unbox_preserves_heap_refCount
#print axioms CalcCore.VmEquiv.unboxed_step_hit_sound
#print axioms CalcCore.VmEquiv.unboxed_step_deopt_sound
#print axioms CalcCore.VmEquiv.runUnboxedWithDeopt_sound
#print axioms CalcCore.VmEquiv.runUnboxedWithDeopt_from_boxed
#print axioms CalcCore.VmEquiv.unboxed_cancel_handoff_reentry_sound
#print axioms CalcCore.VmEquiv.unboxed_fused_arith_sound
#print axioms CalcCore.VmEquiv.unboxed_fused_cmp_branch_sound
#print axioms CalcCore.VmEquiv.unboxed_fused_deopt_sound
#print axioms CalcCore.VmEquiv.live_agree_obs_equiv
