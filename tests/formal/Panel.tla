----------------------------- MODULE Panel -----------------------------
EXTENDS Naturals, RustPanel
VARIABLES value, checked, drag, phase, replies, violation
vars == <<value, checked, drag, phase, replies, violation>>

Init == /\ value = 0 /\ checked = FALSE /\ drag = FALSE
        /\ phase = "Open" /\ replies = 0 /\ violation = FALSE

\* Drag and release cross the checkbox. Resize, blur or moving the track interrupts capture.
Events == {"Grab","Drag","Release","Tap","Resize","HomeRight",
           "Blur","Update","Move","Submit","SendTap","Cancel","CancelTap"}
Apply(e) ==
  LET rust == Step(<<value, checked, drag, phase>>, e)
      open == phase = "Open"
      submit == open /\ e \in {"Submit","SendTap"}
      cancel == open /\ e \in {"Cancel","CancelTap"}
      expected == CASE submit -> "Sent" [] cancel -> "Cancelled" [] OTHER -> "None"
      position == CASE ~open -> value
                       [] e \in {"Grab","HomeRight"} -> 1
                       [] drag /\ e \in {"Drag","Release"} -> 0
                       [] OTHER -> value
      toggled == IF open /\ e = "Tap" THEN ~checked ELSE checked
      capture == open /\ (e = "Grab" \/ (drag /\ e \in {"Drag","Update"}))
  IN /\ value' = rust[1] /\ checked' = rust[2] /\ drag' = rust[3]
     /\ phase' = IF rust[4] = "None" THEN phase ELSE rust[4]
     /\ replies' = replies + (IF rust[4] = "Sent" THEN 1 ELSE 0)
     /\ violation' = (rust # <<position,toggled,capture,expected>>)

Next == \E e \in Events : Apply(e)
Spec == Init /\ [][Next]_vars
Conforms == ~violation
OneAnswer == replies = (IF phase = "Sent" THEN 1 ELSE 0)
NoClosedDrag == drag => phase = "Open"
========================================================================
