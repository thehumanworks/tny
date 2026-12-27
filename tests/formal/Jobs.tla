------------------------------ MODULE Jobs ------------------------------
\* Applying and reverting the edits of two background jobs. A command stages a
\* copy of every new version, checks every file, then swaps one file at a time
\* with its copy and compares what came out. The old files stay as copies until
\* all are replaced. If anything fails it puts back what it replaced. It may die
\* between any two steps. The outcomes of every command, of replacing one file
\* and of putting files back are generated from Rust as RustJobs.
\*
\* Job 1 changes file 1 and adds file 2. Job 2 changes file 1. A file holds 0
\* for its original version, the number of the job that wrote it or 3 for an
\* edit by the user. Job 2 started from the original files ("Same") or from
\* job 1's result ("Chain").
EXTENDS Naturals, RustJobs
CONSTANTS Design, Base, Upgrade, Edits
VARIABLES file, state, holder, todo, old,
  phase,   \* What the running command does: "Stage", "Write" or "Undo".
  was,     \* The record to restore if it fails.
  done,    \* The files it has replaced.
  busy,    \* The file it has swapped but not compared yet, or 0.
  copy,    \* What copy[job][file] on disk holds, Part of a version or None.
  mine,    \* The file the user edited, or 0.
  killed   \* Whether any command died.
run == <<phase, was, done, busy>>
vars == <<file, state, holder, todo, old, run, copy, mine, killed>>

Jobs == {1, 2}
Part == 8
None == 9
NoCopies == [f \in {1, 2} |-> None]
\* The original of file 2 is no file.
Absent(f, v) == f = 2 /\ v = 0
Touched(j) == IF j = 1 THEN {1, 2} ELSE {1}
Version(j, after) == IF after THEN j ELSE IF j = 2 /\ Base = "Chain" THEN 1 ELSE 0
Partial(j) == state[j] \in {"Applying", "Reverting"}

\* With Upgrade, releases without the guard may have used the workspace first.
Init == /\ file = IF Base = "Chain" THEN <<1, 1>> ELSE <<0, 0>>
        /\ state = <<IF Base = "Chain" THEN "Applied" ELSE "Done", "Done">>
        /\ holder = 0 /\ todo = {} /\ old = Upgrade
        /\ phase = "Stage" /\ was = "Done" /\ done = {} /\ busy = 0
        /\ copy = [j \in Jobs |-> NoCopies] /\ mine = 0 /\ killed = FALSE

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

\* Any other copy may be an edit that was swapped out just before a crash.
Ours(j) == \A f \in Touched(j) :
  copy[j][f] \in {None, Part, Version(j, TRUE), Version(j, FALSE)}
Begin(j, revert) ==
  /\ holder = 0 /\ Allowed(j, revert) /\ holder' = j
  /\ Design = "Careless" \/ Ours(j)
  /\ state' = [state EXCEPT ![j] = IF revert THEN "Reverting" ELSE "Applying"]
  /\ todo' = {f \in Touched(j) : file[f] # Version(j, ~revert)}
  /\ phase' = "Stage" /\ was' = state[j] /\ done' = {} /\ busy' = 0
  /\ copy' = [copy EXCEPT ![j] = NoCopies]
  /\ UNCHANGED <<file, old, mine, killed>>

Reverts == state[holder] = "Reverting"
New(f) == Version(holder, ~Reverts)
Old(f) == Version(holder, Reverts)
Unstaged == {f \in todo : copy[holder][f] # New(f) /\ ~Absent(f, New(f))}
Conflict == busy = 0 /\ \E f \in todo : file[f] # Old(f)

Stage == /\ holder # 0 /\ phase = "Stage"
         /\ \E f \in Unstaged :
              copy' = [copy EXCEPT ![holder][f] = IF @ = None THEN Part ELSE New(f)]
         /\ UNCHANGED <<file, state, holder, todo, old, run, mine, killed>>
Check == /\ holder # 0 /\ phase = "Stage" /\ Unstaged = {} /\ ~Conflict
         /\ phase' = "Write"
         /\ UNCHANGED <<file, state, holder, todo, old, was, done, busy, copy, mine, killed>>
\* The user can edit the file at any time before this, also after a last check.
\* The swap itself only fails if a file is missing or in the way.
Swap == /\ holder # 0 /\ phase = "Write" /\ busy = 0
        /\ \E f \in todo :
             /\ Absent(f, file[f]) <=> Absent(f, Old(f))
             /\ file' = [file EXCEPT ![f] = New(f)]
             /\ copy' = [copy EXCEPT ![holder][f] = IF Absent(f, Old(f)) THEN None ELSE file[f]]
             /\ busy' = f
        /\ UNCHANGED <<state, holder, todo, old, phase, was, done, mine, killed>>
Compare ==
  /\ holder # 0 /\ busy # 0 /\ busy' = 0
  /\ LET out == copy[holder][busy] IN
     IF Design = "Blind" \/ out \in {None, Old(busy)}
     THEN /\ todo' = todo \ {busy} /\ done' = done \cup {busy}
          /\ UNCHANGED <<file, copy, phase>>
     ELSE /\ file' = [file EXCEPT ![busy] = out]
          /\ copy' = [copy EXCEPT ![holder][busy] = IF Absent(busy, New(busy)) THEN None ELSE New(busy)]
          /\ phase' = "Undo" /\ UNCHANGED <<todo, done>>
  /\ UNCHANGED <<state, holder, old, was, mine, killed>>
Discard == /\ holder # 0 /\ phase = "Write" /\ busy = 0 /\ todo = {}
           /\ copy[holder] # NoCopies /\ copy' = [copy EXCEPT ![holder] = NoCopies]
           /\ UNCHANGED <<file, state, holder, todo, old, run, mine, killed>>
Settled(s) == IF s = "Applying" THEN "Applied" ELSE "Done"
Finish == /\ holder # 0 /\ phase = "Write" /\ busy = 0 /\ todo = {}
          /\ copy[holder] = NoCopies /\ holder' = 0
          /\ state' = [state EXCEPT ![holder] = Settled(@)]
          /\ UNCHANGED <<file, todo, old, run, copy, mine, killed>>

\* After an update, a command that dies or fails is run again until it gets
\* through.
Unlucky == Upgrade => old
\* An edit by the user stops the command, and so may a full disk at any time.
\* Failing to swap an edit back counts the file as replaced.
Fail == /\ holder # 0 /\ phase # "Undo" /\ (Conflict \/ Unlucky)
        /\ busy' = 0 /\ done' = IF busy = 0 THEN done ELSE done \cup {busy}
        /\ IF Design = "Stop"
           THEN /\ holder' = 0 /\ todo' = {} /\ UNCHANGED phase
                /\ copy' = [copy EXCEPT ![holder] = NoCopies]
           ELSE phase' = "Undo" /\ UNCHANGED <<holder, todo, copy>>
        /\ UNCHANGED <<file, state, old, was, mine, killed>>
\* The old file is put back from its copy, or written again if that is gone. A
\* file the user edited after it was replaced stays as it is.
Undo == /\ holder # 0 /\ phase = "Undo"
        /\ \E f \in done :
             /\ done' = done \ {f}
             /\ IF file[f] # New(f) THEN UNCHANGED <<file, copy>>
                ELSE /\ file' = [file EXCEPT ![f] =
                          IF copy[holder][f] = None THEN Old(f) ELSE copy[holder][f]]
                     /\ copy' = [copy EXCEPT ![holder][f] = None]
        /\ UNCHANGED <<state, holder, todo, old, phase, was, busy, mine, killed>>
Undone == /\ holder # 0 /\ phase = "Undo" /\ done = {} /\ holder' = 0 /\ todo' = {}
          /\ state' = [state EXCEPT ![holder] = was]
          /\ copy' = [copy EXCEPT ![holder] = NoCopies]
          /\ UNCHANGED <<file, old, run, mine, killed>>

Crash == /\ holder # 0 /\ Unlucky /\ holder' = 0 /\ todo' = {} /\ killed' = TRUE
         /\ UNCHANGED <<file, state, old, run, copy, mine>>
Update == /\ old /\ holder = 0 /\ old' = FALSE
          /\ UNCHANGED <<file, state, holder, todo, run, copy, mine, killed>>
UserEdit == /\ Edits /\ mine = 0
            /\ \E f \in {1, 2} : file' = [file EXCEPT ![f] = 3] /\ mine' = f
            /\ UNCHANGED <<state, holder, todo, old, run, copy, killed>>

Work == Stage \/ Check \/ Swap \/ Compare \/ Discard \/ Finish \/ Undo \/ Undone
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

\* Replacing a file either puts the new version in place or changes nothing.
Replaces == holder # 0 /\ phase = "Write" /\ busy = 0 => \A f \in todo :
  Swapped(Base, holder, Reverts, f, file[f]) =
    IF file[f] = Old(f) THEN <<New(f), TRUE>> ELSE <<file[f], FALSE>>
\* Putting files back changes only those that still hold the new version.
Restores == holder # 0 /\ phase = "Undo" /\ (\A f \in done : copy[holder][f] \in {None, Old(f)}) =>
  Restored(Base, holder, Reverts, done, file) =
    [f \in {1, 2} |-> IF f \in done /\ file[f] = New(f) THEN Old(f) ELSE file[f]]

\* A job that stopped partway can always be finished or undone.
Resolvable == holder = 0 => \A j \in Jobs : Partial(j) => Allowed(j, TRUE) /\ Allowed(j, FALSE)
\* Separate jobs never overwrite each other's applied files.
Whole == Base = "Same" =>
  \A j \in Jobs : state[j] = "Applied" => \A f \in Touched(j) : file[f] = j
\* An edit by the user is never overwritten. It can be in the copy while a
\* command runs, and only a crash can leave it there.
Kept == mine # 0 => \/ file[mine] = 3
                    \/ (holder # 0 \/ killed) /\ \E j \in Jobs : copy[j][mine] = 3
\* A command that was refused or failed changed nothing. The user's own edit is
\* the only difference there can be.
Unchanged == \A j \in Jobs :
  /\ state[j] = "Done" => \A f \in Touched(j) : file[f] # j
  /\ Base = "Same" /\ state[j] = "Applied" => \A f \in Touched(j) : f = mine \/ file[f] = j
\* Only a command that died leaves its job partway.
Settles == holder = 0 /\ ~killed => \A j \in Jobs : ~Partial(j)
\* Copies belong to a job that is partway, so apply or revert removes them. Only
\* an edit by the user can make one that they refuse to remove.
Tidy == \A j \in Jobs : (copy[j] # NoCopies => Partial(j)) /\ (mine = 0 => Ours(j))
\* Jobs entangled by an older release come apart again.
Untangles == <>[]Resolvable
=========================================================================
