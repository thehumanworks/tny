# 0229 — OpenAI prompt prefix

2026-12-20. Amends the placement of the transient hint in
[0228](0228-context-budget.md) for OpenAI Responses on GPT-6.2 and later.

On these models, [OpenAI appends top-level instructions after the cacheable
input](https://developers.openai.com/api/docs/guides/prompt-caching).
Tiny put its terminal guide, UI guide and `AGENTS.md` in that field. Even a
long request could fall short of the 1,024-token minimum for a cacheable prefix.

Put the terminal and UI guides, workspace information and project
instructions in the first developer message. Send the current display width,
session ID, context estimate and Lua controller guidance in top-level `instructions`.
That lets the next request extend the previous input without replacing a
trailing hint. Reload project instructions each turn. Deliberate changes to
the active history or instructions can still change the prefix.

ChatGPT sign-in and API keys use the same OpenAI endpoint. Keep the existing
layout for other endpoints, earlier models and the hosted video inspection
step. Continue sending the active history with `store: false`.

## Policy boundary

The implicit write normally ends at the latest user message or tool result.
Two fresh conversations with different first prompts can share the policy
without sharing that ending. Mark the first developer `input_text` block
with `prompt_cache_breakpoint` in explicit mode and keep implicit caching
enabled for later messages. If HTTP 400 identifies that parameter, retry
once with the plain developer message. Keep the same policy key and tools.
OpenAI still determines eligibility and reuse.

The terminal fixture sends four turns through each credential path and
checks the actual request prefix, settings, encrypted replay and displayed
usage. It simulates read and write counts independently. A reported zero
read can accompany a write or no write. Missing counts stay unknown.

## Verification

A live API-key check used `gpt-6.3-astra` at low effort, a synthetic catalog
in `AGENTS.md`, and three turns in a saved session. The middle turn ran one
`printf` command. Each CLI result matched the sums of the API's
`usage.input_tokens_details.cached_tokens` and `usage.input_tokens` for that
turn. The table shows cached tokens divided by total input tokens.

| Turn | Tiny 1.0.2 | With the developer message |
| --- | ---: | ---: |
| First request | 0 / 7,082 | 0 / 7,084 |
| Command and follow-up | 0 / 14,269 | 14,159 / 14,273 |
| Resume and recall the output | 0 / 7,181 | 7,133 / 7,183 |

The first request wrote 7,063 tokens after the change. A write only counts
as a hit when a later request reads it. This sample checks reuse for one
workload. The [sign-in fixture](../../tests/signin.mjs) checks the request
layout offline.
