--------------------------- MODULE Drain ---------------------------
EXTENDS Naturals, RustDrain
CONSTANT Stale
VARIABLES ready, hint, claimed, cancelled, stopped
vars == <<ready, hint, claimed, cancelled, stopped>>

\* Three goals due at startup. A later submission is present in Rust's
\* ledger but outside the drain. Collapse a claimed cycle to one step.
Due == 1..3
Init == /\ ready = Due /\ hint = 0 /\ stopped = FALSE
        /\ claimed = {} /\ cancelled = {}

Poll == /\ ~stopped /\ hint = 0
        /\ hint' = Claim(ready)
        /\ stopped' = (hint' = 0)
        /\ UNCHANGED <<ready, claimed, cancelled>>

Cancel == /\ ~stopped
          /\ \E g \in ready :
                /\ cancelled' = cancelled \cup {g}
                /\ ready' = ready \ {g}
          /\ UNCHANGED <<hint, claimed, stopped>>

\* The first read is a wake-up hint. Re-select under the edit lock.
Commit ==
    LET g == IF Stale THEN (IF hint \in ready THEN hint ELSE 0)
             ELSE Claim(ready)
    IN /\ ~stopped /\ hint # 0
       /\ hint' = 0 /\ stopped' = (g = 0)
       /\ claimed' = IF g = 0 THEN claimed ELSE claimed \cup {g}
       /\ ready' = ready \ {g}
       /\ UNCHANGED cancelled

Step == Poll \/ Commit
Next == Step \/ Cancel
Spec == Init /\ [][Next]_vars /\ WF_vars(Step)
Scope == claimed \subseteq Due /\ claimed \cap cancelled = {}
Drained == stopped => claimed \cup cancelled = Due
Terminates == <>stopped
====================================================================
