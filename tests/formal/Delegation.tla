------------------------ MODULE Delegation ------------------------
EXTENDS Naturals, RustJob
CONSTANT Fault
VARIABLES phase, attempt, pending, owner, claimed, published
vars == <<phase, attempt, pending, owner, claimed, published>>

\* One saved job. Publication precedes spawn. A missing worker models a
\* crash in between. An old process may wake after any number of retries.
Init == /\ phase = "Queued" /\ attempt = 1 /\ pending \in {{}, {1}}
        /\ owner = 0 /\ claimed = {} /\ published = 0

Retry == /\ owner = 0 \/ Fault = "BusyRetry"
         /\ attempt < Attempts /\ Step(phase, "Launch") # "Reject"
         /\ phase' = Step(phase, "Launch") /\ attempt' = attempt + 1
         /\ pending' \in {pending, pending \cup {attempt'}}
         /\ UNCHANGED <<owner, claimed, published>>

Start(t) ==
    LET next == Claim(phase, attempt, IF Fault = "Stale" THEN attempt ELSE t)
    IN /\ owner = 0 /\ t \in pending /\ next # "Reject"
       /\ phase' = next /\ owner' = t /\ pending' = pending \ {t}
       /\ claimed' = claimed \cup {t}
       /\ UNCHANGED <<attempt, published>>

\* A worker losing its lock leaves Running on disk until inspection or retry.
Crash == /\ owner # 0 /\ owner' = 0
         /\ UNCHANGED <<phase, attempt, pending, claimed, published>>
Fail == /\ phase = "Running" \/ (phase = "Queued" /\ attempt \notin pending)
        /\ phase' = Step(phase, "Fail") /\ owner' = 0
        /\ UNCHANGED <<attempt, pending, claimed, published>>
Publish == /\ owner # 0 /\ phase' = Step(phase, "Succeed")
           /\ published' = owner /\ owner' = 0
           /\ UNCHANGED <<attempt, pending, claimed>>

Next == Retry \/ (\E t \in pending : Start(t)) \/ Crash \/ Fail \/ Publish
Spec == Init /\ [][Next]_vars

CurrentOwner == owner = 0 \/ (phase = "Running" /\ owner = attempt)
Tickets == \A t \in 1..Attempts :
              Claim(phase, attempt, t) =
                  IF phase = "Queued" /\ attempt = t THEN "Running" ELSE "Reject"
Final == /\ (phase = "Done") = (published # 0)
         /\ published # 0 => published = attempt /\ published \in claimed
         /\ phase = "Done" => Step(phase, "Launch") = "Reject"
Recoverable == /\ phase \in {"Queued", "Running", "Failed", "Done"}
               /\ phase # "Done" => Step(phase, "Launch") = "Queued"
               /\ phase = "Running" => Step(phase, "Fail") = "Failed"
\* Deliberately false. Require a completed retry with the old worker still delayed.
NoRetrySuccess == ~(published = 2 /\ 1 \in pending)
===================================================================
