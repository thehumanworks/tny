--------------------------- MODULE Goals ---------------------------
EXTENDS RustGoal
CONSTANT Replay
VARIABLES phase, worked, checked, unknown, closed
vars == <<phase, worked, checked, unknown, closed>>

Init == /\ phase = "Queued" /\ closed = ""
        /\ worked = FALSE /\ checked = FALSE /\ unknown = FALSE

Actions == {"Plan","Planned","Work","More","Last","Verify","Pass",
            "Repeat","Repair","Fail","Resume","Cancel"}

\* Track independent witnesses, outside Rust's transition relation.
Apply(a) ==
    /\ Step(phase,a) # "Reject"
    /\ phase' = Step(phase,a)
    /\ worked' = IF a \in {"Plan","Work","Repair","Resume"} THEN FALSE
                 ELSE worked \/ a = "Last"
    /\ checked' = IF a \in {"Plan","Work","Repair","Resume"} THEN FALSE
                  ELSE checked \/ (phase = "Verifying" /\ a \in {"Pass","Repeat"})
    /\ unknown' = IF a = "Resume" THEN FALSE ELSE unknown \/ a = "Fail"
    /\ closed' = IF closed = "" /\ phase' \in {"Done","Cancelled"}
                 THEN phase' ELSE closed

\* Fault injection. Reissue an uncertain job without human guidance.
Retry == /\ Replay /\ unknown /\ phase = "Blocked" /\ phase' = "Ready"
         /\ UNCHANGED <<worked, checked, unknown, closed>>

Next == (\E a \in Actions : Apply(a)) \/ Retry
Spec == Init /\ [][Next]_vars
Completion == phase \in {"Done","Sleeping"} => worked /\ checked
Order == phase \in {"Checking","Verifying"} => worked
NoReplay == unknown => phase \in {"Blocked","Cancelled"}
Final == closed # "" => phase = closed
Recoverable == phase \in {"Planning","Working","Verifying"} =>
               Step(phase,"Fail") = "Blocked"
====================================================================
