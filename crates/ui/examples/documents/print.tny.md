---
tny: 1
---
## Print a proof
Choose a finish and quantity.

<form id="proof">
  <choice id="finish" label="Finish" value="matte">
    <option value="matte">Matte</option>
    <option value="gloss">Gloss</option>
  </choice>
  <slider id="copies" label="Copies"
    min="1" max="10" value="3" />
  <check id="rush">Express delivery</check>
  <when for="rush">
    <text tone="accent">Arrives tomorrow</text>
  </when>
  <row>
    <button action="submit">Review</button>
    <button action="reset">Reset</button>
  </row>
</form>
