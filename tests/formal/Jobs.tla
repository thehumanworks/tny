------------------------------ MODULE Jobs ------------------------------
\* Applying and reverting the edits of two background jobs. A command stages a
\* copy of every new version, checks every file, then replaces one file at a
\* time. If anything fails it puts back what it replaced. It may die between any
\* two steps. The outcome of every command is generated from Rust as RustJobs.
\*
\* Job 1 changes file 1 and adds file 2. Job 2 changes file 1. A file holds 0
\* for its original version, the number of the job that wrote it or 3 for an
\* edit by the user. Job 2 started from the original files ("Same") or from
\* job 1's result ("Chain"). Checking and replacing a file is one step, because
\* the command swaps the files and looks at the one it got back.
EXTENDS Naturals, RustJobs
CONSTANTS Design, Base, Upgrade, Edits
VARIABLES file, state, holder, todo, old,
  phase,   \* What the running command does: "Stage", "Write" or "Undo".
  was,     \* The record to restore if it fails.
  done,    \* The files it has replaced.
  copies,  \* Staged copies on disk, as <<job, file>>.
  mine,    \* The file the user edited, or 0.
  killed   \* Whether any command died.
run == <<phase, was, done>>
vars == <<file, state, holder, todo, old, run, copies, mine, killed>>

Jobs == {1, 2}
Touched(j) == IF j = 1 THEN {1, 2} ELSE {1}
Version(j, after) == IF after THEN j ELSE IF j = 2 /\ Base = "Chain" THEN 1 ELSE 0
Partial(j) == state[j] \in {"Applying", "Reverting"}

\* With Upgrade, releases without the guard may have used the workspace first.
Init == /\ file = IF Base = "Chain" THEN <<1, 1>> ELSE <<0, 0>>
        /\ state = <<IF Base = "Chain" THEN "Applied" ELSE "Done", "Done">>
        /\ holder = 0 /\ todo = {} /\ old = Upgrade
        /\ phase = "Stage" /\ was = "Done" /\ done = {}
        /\ copies = {} /\ mine = 0 /\ killed = FALSE

\* Each file must hold the version to replace. A job that stopped partway may
\* already have replaced it.
Fits(j, revert) == \A f \in Touched(j) :
  \/ file[f] = Version(j, revert)
  \/ Partial(j) /\ file[f] = Version(j, ~revert)
\* Refuse to start while another job is partway. "Guard" makes an exception for
\* a job that already conflicts, "Strict" does not.
Clear(j) == old \/ Design = "None" \/ Partial(j)
  \/ \A k \in Jobs \ {j} : Partial(k) => Design # "Strict" /\ ~Fits(k, FALSE)
Allowed(j, revert) == /\ Partial(j) \/ (revert <=> state[j] = "Applied")
                      /\ Clear(j) /\ Fits(j, revert)

Others(j) == {c \in copies : c[1] # j}
Begin(j, revert) ==
  /\ holder = 0 /\ Allowed(j, revert) /\ holder' = j
  /\ state' = [state EXCEPT ![j] = IF revert THEN "Reverting" ELSE "Applying"]
  /\ todo' = {f \in Touched(j) : file[f] # Version(j, ~revert)}
  /\ phase' = "Stage" /\ was' = state[j] /\ done' = {}
  /\ copies' = Others(j)
  /\ UNCHANGED <<file, old, mine, killed>>

New(f) == Version(holder, state[holder] = "Applying")
Old(f) == Version(holder, state[holder] = "Reverting")
\* The original of file 2 is no file, so there is nothing to stage for it.
Unstaged == {f \in todo : <<holder, f>> \notin copies /\ ~(f = 2 /\ New(f) = 0)}
Conflict == \E f \in todo : file[f] # Old(f)

Stage == /\ holder # 0 /\ phase = "Stage"
         /\ \E f \in Unstaged : copies' = copies \cup {<<holder, f>>}
         /\ UNCHANGED <<file, state, holder, todo, old, run, mine, killed>>
Check == /\ holder # 0 /\ phase = "Stage" /\ Unstaged = {}
         /\ Design = "Blind" \/ ~Conflict
         /\ phase' = "Write"
         /\ UNCHANGED <<file, state, holder, todo, old, was, done, copies, mine, killed>>
Write == /\ holder # 0 /\ phase = "Write"
         /\ \E f \in todo :
              /\ Design = "Blind" \/ file[f] = Old(f)
              /\ file' = [file EXCEPT ![f] = New(f)]
              /\ todo' = todo \ {f} /\ done' = done \cup {f}
              /\ copies' = copies \ {<<holder, f>>}
         /\ UNCHANGED <<state, holder, old, phase, was, mine, killed>>
Settled(s) == IF s = "Applying" THEN "Applied" ELSE "Done"
Finish == /\ holder # 0 /\ phase = "Write" /\ todo = {} /\ holder' = 0
          /\ state' = [state EXCEPT ![holder] = Settled(@)]
          /\ UNCHANGED <<file, todo, old, run, copies, mine, killed>>

\* After an update, a command that dies or fails is run again until it gets
\* through.
Unlucky == Upgrade => old
\* An edit by the user stops the command, and so may a full disk at any time.
Fail == /\ holder # 0 /\ phase # "Undo" /\ (Conflict \/ Unlucky)
        /\ IF Design = "Stop"
           THEN holder' = 0 /\ todo' = {} /\ copies' = Others(holder) /\ UNCHANGED phase
           ELSE phase' = "Undo" /\ UNCHANGED <<holder, todo, copies>>
        /\ UNCHANGED <<file, state, old, was, done, mine, killed>>
\* A file the user edited after it was replaced stays as it is.
Undo == /\ holder # 0 /\ phase = "Undo"
        /\ \E f \in done :
             /\ file' = [file EXCEPT ![f] = IF @ = New(f) THEN Old(f) ELSE @]
             /\ done' = done \ {f}
        /\ UNCHANGED <<state, holder, todo, old, phase, was, copies, mine, killed>>
Undone == /\ holder # 0 /\ phase = "Undo" /\ done = {} /\ holder' = 0 /\ todo' = {}
          /\ state' = [state EXCEPT ![holder] = was]
          /\ copies' = Others(holder)
          /\ UNCHANGED <<file, old, run, mine, killed>>

Crash == /\ holder # 0 /\ Unlucky /\ holder' = 0 /\ todo' = {} /\ killed' = TRUE
         /\ UNCHANGED <<file, state, old, run, copies, mine>>
Update == /\ old /\ holder = 0 /\ old' = FALSE
          /\ UNCHANGED <<file, state, holder, todo, run, copies, mine, killed>>
UserEdit == /\ Edits /\ mine = 0
            /\ \E f \in {1, 2} : file' = [file EXCEPT ![f] = 3] /\ mine' = f
            /\ UNCHANGED <<state, holder, todo, old, run, copies, killed>>

Work == Stage \/ Check \/ Write \/ Finish \/ Undo \/ Undone
Next == (\E j \in Jobs, r \in BOOLEAN : Begin(j, r))
        \/ Work \/ Fail \/ Crash \/ Update \/ UserEdit
\* The user keeps trying every command that is not refused.
Spec == /\ Init /\ [][Next]_vars /\ SF_vars(Update) /\ SF_vars(Work)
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
\* An edit by the user is never overwritten.
Kept == mine # 0 => file[mine] = 3
\* A command that was refused or failed changed nothing. The user's own edit is
\* the only difference there can be.
Unchanged == \A j \in Jobs :
  /\ state[j] = "Done" => \A f \in Touched(j) : file[f] # j
  /\ Base = "Same" /\ state[j] = "Applied" => \A f \in Touched(j) : f = mine \/ file[f] = j
\* Only a command that died leaves its job partway.
Settles == holder = 0 /\ ~killed => \A j \in Jobs : ~Partial(j)
\* Staged copies belong to a job that is partway, so apply or revert removes them.
Tidy == \A c \in copies : Partial(c[1])
\* Jobs entangled by an older release come apart again.
Untangles == <>[]Resolvable
=========================================================================
