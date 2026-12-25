"""Launch the Swift client against the bundled CLI and a local provider."""

import subprocess
import sys
from pathlib import Path

from programmable import BIN, service

client = Path(sys.argv[2]).resolve()
requests = []


def respond(h):
    requests.append(h.body())
    text = (
        """Ready?
~~~tny-md
---
tny: 1
---
<form id="review">
  <input id="name" label="Name" required />
  <button action="submit">Review</button>
</form>
~~~
"""
        if len(requests) == 1
        else "agreed"
    )
    h.events(
        {"type": "response.output_text.delta", "delta": text},
        {"type": "response.completed", "response": {"status": "completed"}},
    )


with service(respond) as (workspace, env):
    subprocess.run([client, BIN], cwd=workspace, env=env, check=True, timeout=45)
    assert len(requests) == 2
    assert [m["content"] for m in requests[-1]["input"] if m.get("role") == "user"] == [
        "What should I do?",
        "Name = Café",
    ]
    assert all(r["tools"] == [] for r in requests)
