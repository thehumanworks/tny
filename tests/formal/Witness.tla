------------------------------ MODULE Witness ------------------------------
EXTENDS Naturals, FiniteSets, RustWitness
CONSTANT Design
\* Three probes, three worker proposals and one optional recombination per
\* attempt. One retry. A row is one immutable tree tested
\* twice in independent checkouts. Unstable includes invalid exit codes.
VARIABLES phase, count, best, row, decision, fresh, combined, attempt
vars == <<phase, count, best, row, decision, fresh, combined, attempt>>
All == {1,2,3}
Rows == SUBSET All
Init == /\ phase = "start" /\ count = 0 /\ best = {}
        /\ row = {} /\ decision = "none" /\ fresh = TRUE
        /\ combined = FALSE /\ attempt = 1

\* Compare actual selection against the sets of behaviours observed by
\* the environment. Never credit one patch for a different patch's work.
Observe ==
  /\ phase \in {"start","repair","combine"}
  /\ combined' = (combined \/ phase = "combine")
  /\ row' \in Rows
  /\ fresh' \in IF phase = "start" THEN {TRUE} ELSE BOOLEAN
  /\ decision' = IF (Design = "pool" /\ phase = "repair" /\ best \cup row' = All)
                    \/ (Design = "trust" /\ phase = "combine")
                 THEN "Accept"
                 ELSE IF Design = "trade" /\ phase = "repair" /\
                         Cardinality(row') > Cardinality(best) /\ row' # All
                      THEN "Advance"
                      ELSE Choose(phase = "start", best, row', fresh')
  /\ phase' = "select"
  /\ count' = IF phase = "repair" THEN count + 1 ELSE count
  /\ UNCHANGED <<best,attempt>>

\* The paths might overlap entirely, leaving no distinct combination to test.
CanCombine == decision = "Reject" /\ ~combined /\ count > 1 /\ row \ best # {}
Select ==
  /\ phase = "select"
  /\ best' = IF decision \in {"Baseline","Advance"} THEN row ELSE best
  /\ (\/ CanCombine /\ phase' = "combine"
      \/ phase' = CASE decision = "Accept" -> "published"
                    [] decision = "Stop" \/ count = 3 -> "failed"
                    [] OTHER -> "repair")
  /\ UNCHANGED <<count,row,decision,fresh,combined,attempt>>

\* A failed worker, uncertain terminal or interrupted attempt cannot publish.
Abort == /\ phase \in {"start","repair","combine","select"}
         /\ phase' = "failed" /\ UNCHANGED <<count,best,row,decision,fresh,combined,attempt>>
Retry == /\ phase = "failed" /\ attempt = 1 /\ attempt' = 2
         /\ phase' = "start" /\ count' = 0 /\ combined' = FALSE
         /\ best' = IF Design = "stale" THEN best ELSE {}
         /\ row' = {} /\ decision' = "none" /\ fresh' = TRUE
Next == Observe \/ Select \/ Abort \/ Retry
Spec == Init /\ [][Next]_vars /\ WF_vars(Next)
OneTree == phase = "published" => row = All /\ fresh /\ count > 0
NoRegression == phase = "select" /\ decision = "Advance" =>
                best \subseteq row /\ best # row /\ row # All /\ fresh
Baseline == phase = "select" /\ count = 0 =>
            decision = IF row = All THEN "Stop" ELSE "Baseline"
Complete == phase = "select" /\ count > 0 =>
            /\ (decision = "Accept" <=> row = All /\ fresh)
            /\ (decision = "Advance" <=> best \subseteq row /\ best # row /\ row # All /\ fresh)
            /\ decision \in {"Advance","Reject","Accept"}
Stable == UnstableDecisions = {"Stop"}
CleanStart == phase = "start" => best = {} /\ row = {} /\ ~combined /\ count = 0
Bounded == count <= 3 /\ (phase = "combine" => ~combined /\ count >= 2)
Settles == <>[](phase \in {"failed","published"})
=============================================================================
