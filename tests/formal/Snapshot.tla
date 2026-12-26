-------------------------- MODULE Snapshot --------------------------
EXTENDS Naturals, RustSnapshot
CONSTANT Unlocked
VARIABLES files, phase, writer, reading, first, baseline, torn
vars == <<files, phase, writer, reading, first, baseline, torn>>

\* Two regular files. 0 and 1 denote the complete before and after
\* versions (content and mode). A writer holds the lock from preflight
\* through the durable final status. A crash releases only the lock.
Pair(v) == <<v, v>>
Stable == {"Done", "Applied"}
Init == /\ files = Pair(0) /\ phase = "Done" /\ writer = FALSE
        /\ reading = FALSE /\ first = 0 /\ baseline = Pair(0) /\ torn = FALSE

BeginWrite ==
    /\ ~writer /\ (~reading \/ WriteDuringRead \/ Unlocked)
    /\ writer' = TRUE
    /\ phase' \in CASE phase = "Done" -> {"Applying"}
                      [] phase = "Applied" -> {"Reverting"}
                      [] OTHER -> {"Applying", "Reverting"}
    /\ UNCHANGED <<files, reading, first, baseline, torn>>

Target == IF phase = "Applying" THEN 1 ELSE 0
Replace ==
    /\ writer
    /\ \E i \in 1..2 :
           /\ files[i] # Target
           /\ files' = [files EXCEPT ![i] = Target]
    /\ UNCHANGED <<phase, writer, reading, first, baseline, torn>>

Commit ==
    /\ writer /\ files = Pair(Target)
    /\ writer' = FALSE /\ phase' = IF Target = 1 THEN "Applied" ELSE "Done"
    /\ UNCHANGED <<files, reading, first, baseline, torn>>
Crash == /\ writer /\ writer' = FALSE
         /\ UNCHANGED <<files, phase, reading, first, baseline, torn>>

\* Git reads one path at a time. An already interrupted patch may be
\* visible, but a live apply or recovery must not cross the two reads.
BeginRead ==
    /\ ~reading /\ (~writer \/ ReadDuringWrite \/ Unlocked)
    /\ reading' = TRUE /\ first' = files[1] /\ baseline' = files
    /\ UNCHANGED <<files, phase, writer, torn>>
EndRead ==
    /\ reading /\ reading' = FALSE /\ torn' = (<<first, files[2]>> # baseline)
    /\ UNCHANGED <<files, phase, writer, first, baseline>>

Next == BeginWrite \/ Replace \/ Commit \/ Crash \/ BeginRead \/ EndRead
Spec == Init /\ [][Next]_vars
Consistent == ~torn
Published == phase \in Stable => files = Pair(IF phase = "Done" THEN 0 ELSE 1)
=====================================================================
