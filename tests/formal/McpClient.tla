--------------------------- MODULE McpClient ---------------------------
EXTENDS Naturals, RustMcp
CONSTANT Design
\* One project name. A definition identifies its file, content and endpoint.
\* 0 means absent. A connection is scoped to one turn. Each dispatch reads a
\* new snapshot. An edit cannot change a command already in flight.
VARIABLES config, trusted, token, connection, phase, sent, snapshot, auth, allowed
vars == <<config, trusted, token, connection, phase, sent, snapshot, auth, allowed>>
Definitions == {1,2}
Init == /\ config = 1 /\ trusted = 0 /\ token = 0 /\ connection = <<0,0>>
        /\ phase = "ready" /\ sent = 0 /\ snapshot = 0 /\ auth = 0 /\ allowed = FALSE
Edit == /\ phase = "ready" /\ config' \in Definitions \cup {0}
        /\ UNCHANGED <<trusted, token, connection, phase, sent, snapshot, auth, allowed>>
Approve == /\ phase = "ready" /\ config \in Definitions /\ trusted' = config
           /\ UNCHANGED <<config, token, connection, phase, sent, snapshot, auth, allowed>>
Login == /\ phase = "ready" /\ config \in Definitions /\ config = trusted
         /\ token' = config /\ UNCHANGED <<config, trusted, connection, phase, sent, snapshot, auth, allowed>>
Logout == /\ phase = "ready" /\ token' = 0
          /\ UNCHANGED <<config, trusted, connection, phase, sent, snapshot, auth, allowed>>
Dispatch ==
    /\ phase = "ready" /\ config \in Definitions
    /\ (<<trusted,config>> \in ApprovedPairs \/ (Design = "name" /\ trusted # 0))
    /\ allowed' \in BOOLEAN /\ (allowed' \/ Design = "bypass")
    /\ snapshot' = config
    /\ auth' = IF <<token,config>> \in TokenPairs \/ Design = "leak" THEN token ELSE 0
    /\ LET requested == <<config,auth'>>
           reuse == <<connection,requested>> \in ReusePairs
                    \/ (Design = "reuse" /\ connection[1] # 0)
                    \/ (Design = "logout" /\ connection[1] = config)
       IN connection' = IF reuse THEN connection ELSE requested
    /\ phase' = "running" /\ sent' = 1
    /\ UNCHANGED <<config, trusted, token>>
Disconnect ==
    /\ phase = "running" /\ phase' = "uncertain" /\ connection' = <<0,0>>
    /\ sent' = IF Design = "retry" THEN sent + 1 ELSE sent
    /\ UNCHANGED <<config, trusted, token, snapshot, auth, allowed>>
Finish == /\ phase \in {"running", "uncertain"} /\ phase' = "ready"
          /\ sent' = 0 /\ snapshot' = 0 /\ auth' = 0 /\ allowed' = FALSE
          /\ UNCHANGED <<config, trusted, token, connection>>
Next == Edit \/ Approve \/ Login \/ Logout \/ Dispatch \/ Disconnect \/ Finish
Spec == Init /\ [][Next]_vars
Approved == phase = "running" => snapshot = trusted
Permission == phase = "running" => allowed
Bound == auth # 0 => auth = snapshot
Current == phase = "running" => connection[1] = snapshot
FreshAuth == phase = "running" => connection[2] = auth
AtMostOnce == sent <= 1
=============================================================================
