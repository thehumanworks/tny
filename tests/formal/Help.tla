------------------------------- MODULE Help -------------------------------
EXTENDS Naturals, Sequences, RustHelp

\* Paths is the independent CLI inventory. Each probe records argv and the
\* observable result of running the binary without HOME. Reaching startup
\* would fail before config, credentials, stdin, or a command can be used.
VARIABLES probe, remaining, path
vars == <<probe, remaining, path>>
Init == /\ probe \in DOMAIN Probes
        /\ remaining = Probes[probe].argv
        /\ path = <<>>

Token == Head(remaining)
Help == Token \in {"-h", "--help"}
Finished == IF remaining = <<>> THEN TRUE ELSE Help \/ Token = "--"
Next ==
    IF Finished THEN UNCHANGED vars
    ELSE /\ UNCHANGED probe
         /\ IF Token \in {"--cwd", "--model", "--provider", "--witness"}
               THEN /\ remaining' = Tail(Tail(remaining))
                    /\ UNCHANGED path
               ELSE /\ remaining' = Tail(remaining)
                    /\ path' = IF Append(path, Token) \in Paths
                                  THEN Append(path, Token) ELSE path

Screen == Probes[probe]
Showing == Finished /\ remaining # <<>> /\ Help
EarlyExit == Finished => IF Showing THEN Screen.success ELSE Screen.startup
RelevantUsage == Showing => Screen.usage = path
Children == {p[Len(p)] : p \in {q \in Paths : Len(q) = Len(path) + 1
                                  /\ SubSeq(q, 1, Len(path)) = path}}
Navigation == Showing => Screen.children = Children \ {"harness", "__worker"}

\* The root is the complete reference. Check representative inherited
\* options and ensure flags with a narrow scope stay on their own pages.
Scope == path # <<>> /\ Showing =>
    LET group == path[1]
        flags == Screen.flags
        install == path = <<"mcp", "install">>
    IN /\ "--help" \in flags
       \* Installing takes server options only after "--", where --cwd belongs too.
       /\ ("--cwd" \in flags <=> ~install)
       /\ ("--dry-run" \in flags <=> install)
       /\ (install => "--agent" \in flags)
       /\ ("--device" \in flags <=> group = "login")
       /\ ("--forget" \in flags <=> group = "logout")
       /\ (\A f \in {"--background", "--witness"} : (f \in flags <=> group \in {"ask","delegate"}))
       /\ (\A f \in {"--http", "--host", "--port"} : (f \in flags <=> path = <<"mcp">>))
       /\ ("--pcm" \in flags <=> group = "voice")
       /\ ("--ui" \in flags <=> group = "ask")
       /\ ("--continue" \in flags <=> "--resume" \in flags)
       /\ (group \in {"ask", "voice"} => "--resume" \in flags)
       /\ ("--project" \in flags <=> (group \in {"agent", "harness"}
                               /\ (Len(path) = 1 \/ path[2] \in {"save", "define"}))
                               \/ (group = "mcp" /\ Len(path) = 2 /\ ~install))
       /\ (group \in {"ask", "voice", "delegate"} \/ path \in {<<"mcp">>, <<"goals","run">>, <<"goals","serve">>}
           => {"--provider", "--model", "--permission-mode"} \subseteq flags)
=============================================================================
