-------------------------- MODULE Dispatch --------------------------
EXTENDS Naturals, RustEffect
CONSTANT Retry
VARIABLES owner, phase, armed, pending, executions, replies
vars == <<owner, phase, armed, pending, executions, replies>>

\* Each call ID has one journal entry and one writer. Only the journal and
\* events at the remote host survive losing the writer.
Init == /\ owner = 1 /\ phase = "Ready" /\ armed = FALSE
        /\ pending = 0 /\ executions = 0 /\ replies = 0

Record == /\ owner # 0 /\ Step(phase, "Dispatch") # "Reject"
          /\ phase' = Step(phase, "Dispatch") /\ armed' = TRUE
          /\ UNCHANGED <<owner, pending, executions, replies>>

Send == /\ owner # 0 /\ armed /\ armed' = FALSE
        /\ pending' = pending + 1
        /\ UNCHANGED <<owner, phase, executions, replies>>

Run == /\ pending > 0 /\ pending' = pending - 1
       /\ executions' = executions + 1 /\ replies' = replies + 1
       /\ UNCHANGED <<owner, phase, armed>>

Accept == /\ owner # 0 /\ replies > 0 /\ Step(phase, "Receive") # "Reject"
          /\ phase' = Step(phase, "Receive") /\ replies' = replies - 1
          /\ UNCHANGED <<owner, pending, executions, armed>>

Lose == /\ replies > 0 /\ replies' = replies - 1
        /\ UNCHANGED <<owner, phase, pending, executions, armed>>

Cancel == /\ owner # 0 /\ Step(phase, "Interrupt") # "Reject"
          /\ phase' = Step(phase, "Interrupt") /\ armed' = FALSE
          /\ UNCHANGED <<owner, pending, executions, replies>>

Crash == /\ owner = 1 /\ owner' = 0 /\ armed' = FALSE
         /\ UNCHANGED <<phase, pending, executions, replies>>

Recover == /\ owner = 0 /\ owner' = 2
           /\ armed' = (Retry /\ phase = "Sent")
           /\ phase' = IF armed' \/ Step(phase, "Interrupt") = "Reject"
                       THEN phase ELSE Step(phase, "Interrupt")
           /\ UNCHANGED <<pending, executions, replies>>

Next == Record \/ Send \/ Run \/ Accept \/ Lose \/ Cancel \/ Crash \/ Recover
Spec == Init /\ [][Next]_vars

AtMostOnce == executions <= 1
ValidReceipt == phase = "Done" => executions = 1
NoReplay == /\ (phase = "Skipped" => executions + pending = 0)
            /\ (armed => phase = "Sent")
            /\ (phase \in {"Done","Unknown","Skipped"} =>
                \A a \in {"Dispatch","Receive","Interrupt"} : Step(phase,a) = "Reject")
UnknownNeverRan == phase = "Unknown" => executions = 0
UnknownAlreadyRan == phase = "Unknown" => executions > 0
=======================================================================
