-------------------------- MODULE Inbox --------------------------
EXTENDS Naturals, Sequences, RustInbox
CONSTANT Early
VARIABLES phase, published, scanning, start, seen, required
vars == <<phase, published, scanning, start, seen, required>>

\* Two concurrent senders and an older committed message. Each writer can
\* stop indefinitely at any stage (including a complete but unrenamed file).
Senders == 1..2
Init == /\ phase = [i \in Senders |-> 0]
        /\ published = {} /\ seen = <<0>> /\ required = {}
        /\ scanning = FALSE /\ start = phase
Write(i) ==
    /\ phase[i] < 3
    /\ phase' = [phase EXCEPT ![i] = @ + 1]
    /\ published' = IF phase'[i] = 3 THEN published \cup {i} ELSE published
    /\ UNCHANGED <<scanning, start, seen, required>>

Begin == /\ ~scanning /\ scanning' = TRUE /\ start' = phase
         /\ UNCHANGED <<phase, published, seen, required>>

\* A scan can miss a concurrent rename. Observe each entry independently.
\* Early simulates treating a complete staging file as a committed message.
Observe(p) == IF Early /\ p = 2 THEN 3 ELSE p
Finish ==
    /\ scanning /\ scanning' = FALSE
    /\ \E a \in start[1]..phase[1], b \in start[2]..phase[2] :
          seen' = Read(Observe(a), Observe(b))
    /\ required' = {i \in Senders : start[i] = 3}
    /\ UNCHANGED <<phase, published, start>>
Next == Begin \/ Finish \/ (\E i \in Senders : Write(i))
Spec == Init /\ [][Next]_vars
Delivered == {seen[i] : i \in DOMAIN seen}
Committed == Delivered \subseteq published \cup {0}
Ordered == /\ seen[1] = 0
           /\ \A i \in 2..Len(seen) : seen[i-1] < seen[i]
Complete == required \subseteq Delivered
==================================================================
