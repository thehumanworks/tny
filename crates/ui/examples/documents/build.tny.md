---
tny: 1
---
## Build report
<stack gap="1">
  <box title="Release checks">
    <progress label="Tests" value="75" />
    <divider />
    <text tone="muted">3 of 4 suites passed.</text>
  </box>
  <form id="retry">
    <slider id="jobs" label="Parallel jobs"
      min="1" max="8" value="2" />
    <row>
      <text>Requested workers</text>
      <output for="jobs" />
    </row>
    <button action="submit">Stage retry</button>
  </form>
</stack>
