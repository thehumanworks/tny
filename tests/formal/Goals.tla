--------------------------- MODULE Goals ---------------------------
EXTENDS RustGoal
CONSTANT Replay, Bypass
VARIABLES phase, worked, checked, unknown, closed, owner, orphan, overlap
vars == <<phase, worked, checked, unknown, closed, owner, orphan, overlap>>

Init == /\ phase = "Queued" /\ closed = ""
        /\ worked = FALSE /\ checked = FALSE /\ unknown = FALSE
        /\ owner = "up" /\ orphan = FALSE /\ overlap = FALSE

Actions == {"Plan","Planned","Work","More","Last","Verify","Pass",
            "Repeat","Repair","Fail","Resume","Cancel"}

\* Track independent witnesses, outside Rust's transition relation.
Apply(a) ==
    /\ owner = "up" \/ (owner = "paused" /\ a \in {"Resume","Cancel"})
    /\ owner' = "up" /\ orphan' = FALSE /\ UNCHANGED overlap
    /\ Step(phase,a) # "Reject"
    /\ phase' = Step(phase,a)
    /\ worked' = IF a \in {"Plan","Work","Repair","Resume"} THEN FALSE
                 ELSE worked \/ a = "Last"
    /\ checked' = IF a \in {"Plan","Work","Repair","Resume"} THEN FALSE
                  ELSE checked \/ (phase = "Verifying" /\ a \in {"Pass","Repeat"})
    /\ unknown' = IF a = "Resume" THEN FALSE ELSE unknown \/ a = "Fail"
    /\ closed' = IF closed = "" /\ phase' \in {"Done","Cancelled"}
                 THEN phase' ELSE closed

\* Abrupt exit may leave an executing command. A new owner must gate
\* even unrelated dispatch until explicit reconciliation.
Crash == /\ owner = "up" /\ phase \in {"Planning","Working","Verifying"}
         /\ owner' = "lost" /\ orphan' = TRUE
         /\ UNCHANGED <<phase, worked, checked, unknown, closed, overlap>>
Recover == /\ owner = "lost" /\ owner' = "paused" /\ unknown' = TRUE
           /\ phase' = Step(phase,"Fail")
           /\ UNCHANGED <<worked, checked, closed, orphan, overlap>>
\* SSH connection lost while the supervisor is still alive.
Disconnect == /\ owner = "up" /\ phase \in {"Planning","Working","Verifying"}
              /\ owner' = "paused" /\ orphan' = TRUE /\ unknown' = TRUE
              /\ phase' = Step(phase,"Fail")
              /\ UNCHANGED <<worked, checked, closed, overlap>>
Other == /\ owner = "up" \/ (Bypass /\ owner = "paused")
         /\ overlap' = orphan
         /\ UNCHANGED <<phase, worked, checked, unknown, closed, owner, orphan>>

\* Fault injection. Reissue an uncertain job without human guidance.
Retry == /\ Replay /\ unknown /\ phase = "Blocked" /\ phase' = "Ready"
         /\ UNCHANGED <<worked, checked, unknown, closed, owner, orphan, overlap>>

Next == (\E a \in Actions : Apply(a)) \/ Crash \/ Recover \/ Disconnect \/ Other \/ Retry
Spec == Init /\ [][Next]_vars
Completion == phase \in {"Done","Sleeping"} => worked /\ checked
Order == phase \in {"Checking","Verifying"} => worked
NoReplay == unknown => phase \in {"Blocked","Cancelled"}
NoOverlap == overlap = FALSE
Final == closed # "" => phase = closed
Recoverable == phase \in {"Planning","Working","Verifying"} =>
               Step(phase,"Fail") = "Blocked"
====================================================================
