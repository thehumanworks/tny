------------------------------ MODULE Jobs ------------------------------
\* Applying and reverting the edits of two background jobs. A command replaces
\* one file at a time and may die between any two. The outcome of every command
\* is generated from Rust as RustJobs.
\*
\* Job 1 changes file 1 and adds file 2. Job 2 changes file 1. A file holds 0
\* for its original version or the number of the job that wrote it. Job 2
\* started from the original files ("Same") or from job 1's result ("Chain").
EXTENDS Naturals, RustJobs
CONSTANTS Design, Base, Upgrade
VARIABLES file, state, holder, todo, old
vars == <<file, state, holder, todo, old>>

Jobs == {1, 2}
Touched(j) == IF j = 1 THEN {1, 2} ELSE {1}
Version(j, after) == IF after THEN j ELSE IF j = 2 /\ Base = "Chain" THEN 1 ELSE 0
Partial(j) == state[j] \in {"Applying", "Reverting"}

\* With Upgrade, releases without the guard may have used the workspace first.
Init == /\ file = IF Base = "Chain" THEN <<1, 1>> ELSE <<0, 0>>
        /\ state = <<IF Base = "Chain" THEN "Applied" ELSE "Done", "Done">>
        /\ holder = 0 /\ todo = {} /\ old = Upgrade

\* Each file must hold the version to replace. A job that stopped partway may
\* already have replaced it.
Fits(j, revert) == \A f \in Touched(j) :
  \/ file[f] = Version(j, revert)
  \/ Partial(j) /\ file[f] = Version(j, ~revert)
\* Refuse to start while another job is partway. "Guard" makes an exception for
\* a job that already conflicts, "Strict" does not.
Clear(j) == old \/ Design = "None" \/ Partial(j)
  \/ \A k \in Jobs \ {j} : Partial(k) => Design = "Guard" /\ ~Fits(k, FALSE)
Allowed(j, revert) == /\ Partial(j) \/ (revert <=> state[j] = "Applied")
                      /\ Clear(j) /\ Fits(j, revert)

Begin(j, revert) ==
  /\ holder = 0 /\ Allowed(j, revert) /\ holder' = j
  /\ state' = [state EXCEPT ![j] = IF revert THEN "Reverting" ELSE "Applying"]
  /\ todo' = {f \in Touched(j) : file[f] # Version(j, ~revert)}
  /\ UNCHANGED <<file, old>>
Write == \E f \in todo :
  /\ file' = [file EXCEPT ![f] = Version(holder, state[holder] = "Applying")]
  /\ todo' = todo \ {f} /\ UNCHANGED <<state, holder, old>>
Settled(s) == IF s = "Applying" THEN "Applied" ELSE "Done"
Finish == /\ holder # 0 /\ todo = {} /\ holder' = 0
          /\ state' = [state EXCEPT ![holder] = Settled(@)]
          /\ UNCHANGED <<file, todo, old>>
\* After an update, a command that dies is run again until it gets through.
Crash == /\ holder # 0 /\ (Upgrade => old) /\ holder' = 0 /\ todo' = {}
         /\ UNCHANGED <<file, state, old>>
Update == old /\ holder = 0 /\ old' = FALSE /\ UNCHANGED <<file, state, holder, todo>>

Next == (\E j \in Jobs, r \in BOOLEAN : Begin(j, r))
        \/ Write \/ Finish \/ Crash \/ Update
\* The user keeps trying every command that is not refused.
Spec == /\ Init /\ [][Next]_vars /\ SF_vars(Update) /\ SF_vars(Write) /\ SF_vars(Finish)
        /\ \A j \in Jobs, r \in BOOLEAN : SF_vars(Begin(j, r))

---------------------------------------------------------------------------
\* The real command accepts exactly the edits allowed here and, if it is not
\* interrupted, leaves the same files and records. A refusal is <<>>.
Outcome(j, r) ==
  IF ~Allowed(j, r) THEN <<>>
  ELSE <<[f \in {1, 2} |-> IF f \in Touched(j) THEN Version(j, ~r) ELSE file[f]],
         [state EXCEPT ![j] = IF r THEN "Done" ELSE "Applied"]>>
Conforms == holder = 0 /\ ~old =>
  \A j \in Jobs, r \in BOOLEAN : Step(Base, <<file, state>>, j, r) = Outcome(j, r)

\* A job that stopped partway can always be finished or undone.
Resolvable == holder = 0 => \A j \in Jobs : Partial(j) => Allowed(j, TRUE) /\ Allowed(j, FALSE)
\* Separate jobs never overwrite each other's applied files.
Whole == Base = "Same" =>
  \A j \in Jobs : state[j] = "Applied" => \A f \in Touched(j) : file[f] = j
\* Jobs entangled by an older release come apart again.
Untangles == <>[]Resolvable
=========================================================================
