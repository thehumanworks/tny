------------------------------ MODULE Steer ------------------------------
\* Messages sent while a turn runs. The UI and the turn are separate tasks.
\* They share only the lanes in `waiting`, whose steps are generated from Rust.
\* The journal is what the agent has recorded and `asked` what a model request
\* has carried. Any interleaving of the user, the UI, the turn and a custom
\* controller is allowed.
EXTENDS Naturals, Sequences, FiniteSets, RustWaiting
CONSTANT Design
VARIABLES sent, lane, waiting, accepts, stop, phase, prompt, calls, done,
          journal, asked, joined, late, dropped
ui == <<sent, lane, accepts, stop, late>>
vars == <<sent, lane, waiting, accepts, stop, phase, prompt, calls, done,
          journal, asked, joined, late, dropped>>

Max == 3
Empty == <<<<>>, <<>>>>
Range(s) == {s[i] : i \in 1..Len(s)}
Held == Range(waiting[1]) \cup Range(waiting[2])

Init == /\ sent = 0 /\ lane = <<"None", "None", "None">> /\ waiting = Empty
        /\ accepts = FALSE /\ stop = FALSE /\ phase = "Idle" /\ prompt = 0
        /\ calls = FALSE /\ done = FALSE /\ journal = <<>> /\ asked = {}
        /\ joined = {} /\ late = {} /\ dropped = {}

---------------------------------------------------------------------------
\* The user and the UI task

\* `accepts` says whether the running turn still takes steering.
Send(kind) ==
  /\ sent < Max /\ sent' = sent + 1
  /\ IF phase = "Idle"
     THEN /\ phase' = "Start" /\ prompt' = sent' /\ accepts' = TRUE
          /\ lane' = [lane EXCEPT ![sent'] = "Prompt"]
          /\ UNCHANGED <<waiting, late>>
     ELSE LET redirect == stop /\ waiting = Empty
              to == IF redirect \/ (kind = "Steer" /\ (accepts \/ stop))
                    THEN "Steer" ELSE "Queue"
          IN /\ waiting' = Step(waiting, to, sent')[1]
             /\ lane' = [lane EXCEPT ![sent'] = to]
             /\ late' = IF stop THEN late \cup {sent'} ELSE late
             /\ UNCHANGED <<phase, prompt, accepts>>
  /\ UNCHANGED <<stop, calls, done, journal, asked, joined, dropped>>

\* Ctrl-C reaches the UI first. The turn sees it at its next await.
Stop ==
  /\ phase # "Idle" /\ stop' = TRUE
  /\ accepts' = (Design = "Open" /\ accepts)
  /\ dropped' = dropped \cup Held /\ waiting' = Step(waiting, "Clear", 0)[1]
  /\ UNCHANGED <<sent, lane, phase, prompt, calls, done, journal, asked, joined, late>>

\* The UI handles the end of a turn and starts the next one.
Finish ==
  /\ phase = "Finish"
  /\ LET left == IF Design = "Owned" THEN <<<<>>, waiting[2]>> ELSE waiting
         next == Step(left, "Start", 0)
     IN /\ waiting' = next[1] /\ prompt' = next[2]
        /\ accepts' = (next[2] # 0)
        /\ phase' = IF next[2] = 0 THEN "Idle" ELSE "Start"
  /\ stop' = FALSE /\ joined' = {} /\ late' = {} /\ done' = FALSE
  /\ UNCHANGED <<sent, lane, calls, journal, asked, dropped>>

---------------------------------------------------------------------------
\* The turn

End(completed) == phase' = "Finish" /\ done' = completed

Record ==
  /\ phase = "Start" /\ phase' = "Decide"
  /\ journal' = Append(journal, prompt) /\ prompt' = 0
  /\ UNCHANGED <<ui, waiting, calls, done, asked, joined, dropped>>

\* A controller must run proposed commands. Otherwise it may infer or run more.
Decide(to) ==
  /\ phase = "Decide" /\ (calls => to = "Tools") /\ phase' = to
  /\ UNCHANGED <<ui, waiting, prompt, calls, done, journal, asked, joined, dropped>>

\* It may also answer without asking a model.
Answer ==
  /\ phase = "Decide" /\ ~calls /\ End(TRUE)
  /\ UNCHANGED <<ui, waiting, prompt, calls, journal, asked, joined, dropped>>

\* The turn takes one message at a time and never awaits in between.
Take(at, next, carried) ==
  /\ phase = at
  /\ LET step == Step(waiting, "Join", 0) IN
     IF step[2] = 0 \/ (stop /\ Design # "Open")
     THEN phase' = next /\ asked' = carried /\ UNCHANGED <<waiting, journal, joined>>
     ELSE /\ waiting' = step[1] /\ journal' = Append(journal, step[2])
          /\ joined' = joined \cup {step[2]} /\ UNCHANGED <<phase, asked>>
  /\ UNCHANGED <<ui, prompt, calls, done, dropped>>
Join == Take("Join", "Request", Range(journal))
Collect == Take("Collect", "Decide", asked)

Reply ==
  /\ phase = "Request" /\ phase' = "Decide" /\ calls' \in BOOLEAN
  /\ UNCHANGED <<ui, waiting, prompt, done, journal, asked, joined, dropped>>

Results ==
  /\ phase = "Tools" /\ calls' = FALSE
  /\ phase' = IF Design = "Eager" THEN "Collect" ELSE "Decide"
  /\ UNCHANGED <<ui, waiting, prompt, done, journal, asked, joined, dropped>>

\* A step limit, a lost connection or an observed Ctrl-C. Recovery settles
\* open calls. A prompt that was never recorded is reported to the user.
Abort(phases) ==
  /\ phase \in phases /\ End(FALSE) /\ calls' = FALSE /\ prompt' = 0
  /\ dropped' = IF prompt = 0 THEN dropped ELSE dropped \cup {prompt}
  /\ UNCHANGED <<ui, waiting, journal, asked, joined>>
Fail == Abort({"Start", "Decide", "Request"})
Cancel == stop /\ Abort({"Start", "Decide", "Request", "Tools"})

Turn == Record \/ Decide("Join") \/ Decide("Tools") \/ Answer \/ Join
        \/ Collect \/ Reply \/ Results \/ Cancel
Next == Send("Steer") \/ Send("Queue") \/ Stop \/ Finish \/ Turn \/ Fail
\* Each task keeps running and commands return. A turn that infers again and
\* again need not end.
Endless == Init /\ [][Next]_vars /\ WF_vars(Finish) /\ WF_vars(Turn) /\ SF_vars(Cancel)
           /\ SF_vars(Decide("Join"))
Spec == Endless /\ SF_vars(Answer)

---------------------------------------------------------------------------
Copies(m) == Cardinality({i \in 1..Len(journal) : journal[i] = m})
             + Cardinality({i \in 1..Len(waiting[1]) : waiting[1][i] = m})
             + Cardinality({i \in 1..Len(waiting[2]) : waiting[2][i] = m})
             + (IF prompt = m THEN 1 ELSE 0) + (IF m \in dropped THEN 1 ELSE 0)
\* Every message is waiting, about to start a turn, recorded, or was dropped
\* in view of the user. It is never in two places.
Conserved == \A m \in 1..Max : Copies(m) = IF m <= sent THEN 1 ELSE 0
\* A completed turn has shown the model all the steering it recorded.
Answered == phase = "Finish" /\ done => joined \subseteq asked
\* A message sent after Ctrl-C belongs to the next turn, not the stopped one.
Redirected == joined \cap late = {}
\* Queued work never enters a running turn.
Separate == \A m \in joined : lane[m] = "Steer"
\* No message is recorded between a call and its result.
Paired == phase \in {"Start", "Join", "Collect"} => ~calls
Ordered == \A i, j \in 1..Len(journal) :
             i < j /\ lane[journal[i]] = lane[journal[j]] => journal[i] < journal[j]
NothingLeft == phase = "Idle" => waiting = Empty
\* Witness: some message does enter a running turn.
NeverJoined == joined = {}

Settled(m) == m \in Range(journal) \cup dropped
SteeringArrives == \A m \in 1..Max : (sent >= m /\ lane[m] = "Steer") ~> Settled(m)
AllArrive == \A m \in 1..Max : (sent >= m) ~> Settled(m)
=========================================================================
