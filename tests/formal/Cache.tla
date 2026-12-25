------------------------------ MODULE Cache ------------------------------
\* The provider can miss on any request. Only its usage report determines
\* a hit. Routes and RustCache are generated from the loopback client and
\* from the Responses meter and terminal renderer respectively.
EXTENDS Integers, Sequences, TLC, Routes, RustCache

\* All pairs of observed requests, including a change of credentials, a
\* fresh thread, a resume and a policy edit. Zero means absent on the wire.
VARIABLES i, j
a == Requests[i]
b == Requests[j]
Routing ==
    /\ a.key # 0 /\ a.journal # 0 /\ a.tools # 0 /\ a.prefix # 0
    /\ a.session = (IF a.login THEN a.key ELSE 0)
    /\ a.thread = (IF a.login THEN a.journal ELSE 0)
    /\ (a.lane = b.lane) <=> (a.journal = b.journal)
Policy ==
    /\ (a.policy = b.policy) <=> (a.prefix = b.prefix)
    /\ (a.prefix = b.prefix) <=> (a.key = b.key)
    /\ a.tools = b.tools
\* Reconstruct each request from the previous request in its thread,
\* the provider's original reasoning and reply (including argument text),
\* and exactly one new user prompt or tool result.
Replay ==
    LET earlier == {k \in 1..(i-1) : Requests[k].lane = a.lane}
        last == CHOOSE k \in earlier : \A n \in earlier : n <= k
        prior == IF earlier = {} THEN <<>> ELSE Requests[last].history \o Requests[last].reply
    IN a.history = Append(prior, a.prompt)

\* Explore every sequence of up to Depth provider calls within a turn.
\* The node is the one-based index of the Rust observation in breadth-first
\* order. A new turn always starts at the root, even after resume.
VARIABLES node, calls, input, reads, writes
Missing == -1
StartTurn == /\ node = 1 /\ calls = <<>>
             /\ input = 0 /\ reads = 0 /\ writes = 0

Receive(k) ==
    LET r == Reports[k]
        n == r[1]
        h == r[2]
        w == r[3]
    IN /\ calls' = Append(calls, r)
       /\ node' = (node - 1) * Len(Reports) + 1 + k
       /\ input' = input + IF n >= 0 THEN n ELSE 0
       /\ reads' = IF reads >= 0 /\ 0 <= h /\ h <= n THEN reads + h ELSE Missing
       /\ writes' = IF writes >= 0 /\ 0 <= w /\ w <= n /\ (h < 0 \/ h + w <= n)
                    THEN writes + w ELSE Missing

\* Check all request pairs initially. The accounting tree is independent
\* of routing, so explore it once, from the first pair.
Init == i \in DOMAIN Requests /\ j \in DOMAIN Requests /\ StartTurn
Next == /\ UNCHANGED <<i, j>>
        /\ IF i = 1 /\ j = 1 /\ Len(calls) < Depth
           THEN \E k \in DOMAIN Reports : Receive(k)
           ELSE UNCHANGED <<node, calls, input, reads, writes>>

\* Tenths of a percent, half up. Derive the complement after rounding.
\* Only exact zero and full reuse may be labelled 0% and 100%.
Percent(t) == ToString(t \div 10) \o
    (IF t % 10 = 0 THEN "" ELSE "." \o ToString(t % 10)) \o "%"
Rate ==
    IF calls = <<>> \/ reads = Missing \/ input = 0 THEN "n/a"
    ELSE LET t == (2000 * reads + input) \div (2 * input)
         IN CASE t = 0 /\ reads > 0 -> "<0.1% hit >99.9% miss"
              [] t = 1000 /\ reads < input -> ">99.9% hit <0.1% miss"
              [] OTHER -> Percent(t) \o " hit " \o Percent(1000 - t) \o " miss"
Written == IF calls = <<>> \/ writes = Missing THEN ""
           ELSE " · " \o ToString(writes) \o " written"

Counts ==
    /\ Observed[node][1] = input
    /\ Observed[node][2] = (IF calls = <<>> THEN Missing ELSE reads)
    /\ Observed[node][3] = (IF calls = <<>> \/ reads = Missing THEN Missing ELSE input - reads)
    /\ Observed[node][4] = (IF calls = <<>> THEN Missing ELSE writes)
Display == Observed[node][5] = Rate \o Written
=============================================================================
