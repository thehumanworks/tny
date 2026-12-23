# Architecture decision records

These records define the current architecture.

| ADR | Decision |
| --- | --- |
| [0224](0224-one-terminal.md) | One terminal and an agent-owned view of history |
| [0225](0225-interactive-cli.md) | A small terminal UI and ChatGPT sign-in |
| [0226](0226-openrouter.md) | OpenRouter defaults on the native HTTP client |
| [0227](0227-remote-sign-in.md) | Remote ChatGPT sign-in |
| [0228](0228-context-budget.md) | Context budget |
| [0229](0229-openai-prompt-prefix.md) | OpenAI prompt prefix |
| [0230](0230-steering.md) | Steer the running turn or queue the next one |

Numbered and append-only. A decision that changes an earlier one gets a new
record that names what it changes.

Records 0001 to 0223 described the harness before 1.0 and were removed on
2026-12-23. A number without a link refers to one of them. Read them with
`git show f587323a:docs/adr/README.md`.
