"""Open a real classic conversation through the Rust recall picker."""

import pathlib
import sys

from terminal import terminal
from workspace import BIN, put, user, workspace

with workspace() as (home, work, env, server):
    classic = pathlib.Path(sys.argv[2]).resolve()
    put(work / ".agents/skills/old/SKILL.md", "HIDDEN-SKILL")
    with terminal(classic, work, env) as t:
        t.send("!printf HIDDEN-SHELL\r")
        t.expect("shell exit 0")
        t.send("Previous result $old\r")
        t.finished(1)
        t.send("/rename Archive\r")
        t.expect("Archive")
    assert "HIDDEN-SHELL" in user(server) and "HIDDEN-SKILL" in user(server)
    log = next((home / ".tny/sessions").glob("*/*/session.json"))
    before = log.read_bytes()
    with terminal(BIN, work, env) as t:
        t.send("/recall\r")
        t.expect("Archive · classic")
        t.send("\r")
        t.expect("Assistant · FINISHED-1")
        assert len(server.requests) == 1
        t.send("Continue here\r")
        t.finished(2)
    quote = user(server)
    assert (
        "Previous result" in quote and "FINISHED-1" in quote and "HIDDEN" not in quote
    )
    assert log.read_bytes() == before
    print(
        "ok  classic recall is explicit, omits hidden context and leaves the original untouched"
    )
