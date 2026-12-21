----------------------------- MODULE Screen -----------------------------
\* Fullscreen keeps the input box and the newest transcript visible when a
\* phone keyboard changes the terminal height. RustScreen is generated from the
\* renderer's real output on a terminal that resizes like Ghostty (Rex) or tmux.
\*
\* A row is "" when blank. "S" is shell text from before the launch, "H" the
\* intro and "1", "2" answers. "R", "C", "O" and "F" are live rows: the rule,
\* the input box, a menu row and the hint. cur is the cursor row from 0.
EXTENDS Naturals, Sequences, RustScreen
CONSTANT Layout
VARIABLE s

Init == s \in {x \in Initial : x.layout = Layout}
Next == \E e \in {"Out", "Resize", "Burst", "Menu"} : s' = Step(s, e)
Spec == Init /\ [][Next]_s

Block == IF s.menu THEN <<"R", "C", "O", "F">> ELSE <<"R", "C", "F">>
Start == IF \E i \in 1..Len(s.rows) : s.rows[i] = "R"
         THEN CHOOSE i \in 1..Len(s.rows) : s.rows[i] = "R"
         ELSE Len(s.rows) + 1
Above == SubSeq(s.rows, 1, Start - 1)
Below == SubSeq(s.rows, Start + Len(Block), Len(s.rows))
Written == SubSeq(<<"S", "H", "1", "2">>, 1, s.lines + 2)
Content(row) == row # ""
Pushed == \E i \in 1..Len(s.hist) : s.hist[i] \in {"H", "1", "2"}

\* The live rows are complete and the visible cursor rests in the input box.
\* A client that lays its keyboard over the pane without resizing it sends no
\* signal. Then the cursor is the only hint of where to scroll.
BlockWhole == Start + Len(Block) - 1 <= Len(s.rows)
              /\ SubSeq(s.rows, Start, Start + Len(Block) - 1) = Block
InputVisible == s.shown /\ s.cur = Start
\* Every written line is in history or above the live rows, once and in order.
ExactlyOnce == SelectSeq(s.hist \o Above, Content) = Written
\* No blank row separates the transcript from the input box. Blank rows only
\* follow the live rows, where a shorter terminal removes them first.
Tight == /\ \A i \in 1..Len(Above) : Above[i] # ""
         /\ \A i \in 1..Len(Below) : Below[i] = ""
\* What the user saw: transcript hidden in history while blank rows fill the
\* screen above the input box.
NoBlankScreen == Pushed => \A i \in 1..Len(Above) : Above[i] # ""
\* Witness: some resize does move transcript into history.
NeverPushed == ~Pushed
=========================================================================
