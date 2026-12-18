--------------------------- MODULE Completion ---------------------------
EXTENDS Naturals, CompiledIndex

\* Independent observations: who owns the scan, which revision was selected,
\* whether a result is cached, and the effect returned by the compiled C.
VARIABLES phase, workspace, revision, worker, selected, cache, effectsOK
None == 2
Init == /\ phase = "EMPTY"
        /\ workspace = 0 /\ revision = 0
        /\ worker = None /\ selected = None
        /\ cache = "EMPTY" /\ effectsOK = TRUE

Handle(e) ==
    LET result == Step(phase, e)
        launch == e = "OPEN" /\ worker = None /\ cache # "READY"
        done   == e = "DONE" /\ worker # None
        error  == e = "ERROR" /\ worker # None
        reset  == e = "RESET"
        insert == done /\ worker = workspace /\ selected = revision
    IN /\ phase' = result[1]
       /\ effectsOK' = (result[2] = IF insert THEN "INSERT"
                                   ELSE IF launch THEN "LAUNCH" ELSE "NONE")
       /\ workspace' = IF reset THEN 1 - workspace ELSE workspace
       /\ revision' = IF e = "EDIT" THEN 1 - revision ELSE revision
       /\ worker' = CASE reset \/ done \/ error -> None
                      [] launch -> workspace
                      [] OTHER -> worker
       /\ selected' = CASE reset \/ done \/ error \/ e = "EDIT" -> None
                        [] e = "ACCEPT" /\ worker # None -> revision
                        [] OTHER -> selected
       /\ cache' = CASE reset \/ launch -> "EMPTY"
                     [] done -> "READY"
                     [] error -> "FAILED"
                     [] OTHER -> cache

Next == \E e \in {"OPEN", "ACCEPT", "EDIT", "DONE", "ERROR", "RESET"} : Handle(e)
Consistent == /\ phase = IF worker = None THEN cache
                           ELSE IF selected = None THEN "LOADING" ELSE "PENDING"
              /\ worker \in {None, workspace}
              /\ selected \in {None, revision}
NoLostOrStaleSelection == effectsOK
=========================================================================
