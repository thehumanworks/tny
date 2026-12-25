-------------------------- MODULE Recovery --------------------------
EXTENDS Naturals, RustJob
CONSTANT Fault
VARIABLES phase, files, foreign, active, todo
vars == <<phase, files, foreign, active, todo>>
Paths == 1..2
Directions == {"Apply", "Revert"}
Source(d) == IF d = "Apply" THEN "old" ELSE "new"
Target(d) == IF d = "Apply" THEN "new" ELSE "old"
Intent(d) == IF d = "Apply" THEN "Applying" ELSE "Reverting"
Stable(d) == IF d = "Apply" THEN "Applied" ELSE "Done"

\* Start at publication of a nonempty patch. old/new include absence and
\* permissions. Independent witnesses record edits by another writer.
Init == /\ phase = "Done" /\ files = [i \in Paths |-> "old"]
        /\ foreign = {} /\ active = "" /\ todo = {}

Allowed(d) ==
    /\ Step(phase, d) # "Reject"
    /\ Fault # "OneWay" \/ phase # "Reverting" \/ d # "Apply"
    /\ Fault = "NoPreflight" \/ (\A i \in Paths : Plan(phase, d, files[i]) # "Conflict")

\* The writer lock covers preflight, durable intent, all file replacements
\* and commit. On restart only phase and files survive (plus witnesses).
Begin(d) == /\ active = "" /\ Allowed(d)
            /\ active' = d /\ phase' = Step(phase, d)
            /\ todo' = {i \in Paths : Plan(phase, d, files[i]) = "Write"}
            /\ UNCHANGED <<files, foreign>>

\* Explore both file orders. A failed recheck can only abandon the operation.
Write(i) == /\ i \in todo /\ active # ""
            /\ files[i] # "other" \/ Fault = "NoRecheck"
            /\ files' = [files EXCEPT ![i] = Target(active)]
            /\ todo' = todo \ {i}
            /\ UNCHANGED <<phase, active, foreign>>
Edit(i) == /\ i \notin foreign /\ foreign' = foreign \cup {i}
           /\ files' = [files EXCEPT ![i] = "other"]
           /\ UNCHANGED <<phase, active, todo>>
Crash == /\ active # "" /\ active' = "" /\ todo' = {}
         /\ UNCHANGED <<phase, files, foreign>>
Commit == /\ active # "" /\ (todo = {} \/ Fault = "EarlyCommit")
          /\ phase' = Step(phase, "Commit") /\ active' = "" /\ todo' = {}
          /\ UNCHANGED <<files, foreign>>

Next == (\E d \in Directions : Begin(d)) \/ (\E i \in Paths : Write(i) \/ Edit(i))
        \/ Crash \/ Commit
Spec == Init /\ [][Next]_vars

NoClobber == \A i \in foreign : files[i] = "other"
Preflight == foreign # {} => \A d \in Directions : ~Allowed(d)
\* Only recorded intent permits keeping a file already at the target.
Fresh == \A d \in Directions :
    LET initial == IF d = "Apply" THEN "Done" ELSE "Applied"
    IN phase = initial =>
        /\ Step(phase, d) = Intent(d)
        /\ Step(phase, IF d = "Apply" THEN "Revert" ELSE "Apply") = "Reject"
        /\ Plan(phase, d, Source(d)) = "Write"
        /\ Plan(phase, d, Target(d)) = "Conflict"
Complete == \A d \in Directions : phase = Stable(d) =>
                \A i \in Paths \ foreign : files[i] = Target(d)
Ordered == /\ phase \in {"Done", "Applied", "Applying", "Reverting"}
           /\ active # "" => phase = Intent(active) /\ Step(phase, "Commit") = Stable(active)
           /\ Step(phase, "Launch") = "Reject"
Recoverable ==
    (phase \in {"Applying", "Reverting"} /\ active = "" /\ foreign = {})
    => \A d \in Directions :
        /\ Allowed(d) /\ Step(phase, d) = Intent(d)
        /\ \A i \in Paths : Plan(phase, d, files[i]) =
                IF files[i] = Target(d) THEN "Keep" ELSE "Write"
\* Witness an interrupted revert, including a completed and an outstanding file.
NoPartialRevert == ~(phase = "Reverting" /\ active = "" /\ foreign = {}
                     /\ files[1] # files[2])
=====================================================================
