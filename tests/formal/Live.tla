----------------------------- MODULE Live -----------------------------
EXTENDS Naturals, RustLive
VARIABLES ui, violation
vars == <<ui, violation>>

\* Each revision is delivered in two chunks with arbitrary input between them.
\* Checks by version: 0 = A,B   1 = B,renamed A   2 = A only.
\* Last is a choice with a different reply in version 2. A changed payload
\* must disarm both the selected value and focus even when the ID survives.
\* Focus is a logical ID: 0 = lost, 1 = A, 2 = B, 3 = the choice.
Init == /\ ui = <<0,FALSE,FALSE,FALSE,FALSE,1>> /\ violation = FALSE
Events == {"Begin","Finish","Toggle","First","Next","Last","Resize","Duplicate"}
Apply(e) ==
  LET rust == Step(ui,e)
      version == ui[1]
      pending == ui[2]
      focused == ui[6]
      commit == pending /\ e = "Finish"
      next == IF commit THEN (version + 1) % 3 ELSE version
      wait == CASE e = "Begin" -> TRUE [] e = "Finish" -> FALSE [] OTHER -> pending
      accepted == e = "Toggle" /\ focused # 0
      a == IF accepted /\ focused = 1 THEN ~ui[3] ELSE ui[3]
      b == IF next = 2 THEN FALSE ELSE IF accepted /\ focused = 2 THEN ~ui[4] ELSE ui[4]
      changed == (next = 2) # (version = 2)
      choice == IF changed THEN FALSE ELSE IF accepted /\ focused = 3 THEN ~ui[5] ELSE ui[5]
      cycle == CASE version = 0 -> <<0,2,3,1>>
                 [] version = 1 -> <<0,3,1,2>>
                 [] OTHER -> <<0,3,0,1>>
      focus == CASE e = "First" -> IF next = 1 THEN 2 ELSE 1
                 [] e = "Last" -> 3
                 [] e = "Next" -> cycle[focused + 1]
                 [] focused = 3 /\ changed -> 0
                 [] focused = 2 /\ next = 2 -> 0
                 [] OTHER -> focused
  IN /\ ui' = rust[1]
     /\ violation' = (rust # <<<<next,wait,a,b,choice,focus>>,accepted>>)

Next == \E e \in Events : Apply(e)
Spec == Init /\ [][Next]_vars
IdentityPreserved == ~violation
NoPhantomSelection == ui[1] = 2 => (~ui[4] /\ ui[6] # 2)
========================================================================
