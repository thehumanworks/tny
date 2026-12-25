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

## ChatGPT plan cache affinity

The [sign-in guide](https://developers.openai.com/siwc/token-sharing-open-source/models-and-inference)
requires streaming requests to the public Responses endpoint. It omits
cache routing details. [OpenAI's Codex client](https://github.com/openai/codex/blob/f8cc658d4616a071489aa0d2d67a04b57cb20412/codex-rs/core/src/client.rs#L906-L914)
identifies the [`session-id` header](https://github.com/openai/codex/blob/f8cc658d4616a071489aa0d2d67a04b57cb20412/codex-rs/codex-api/src/requests/headers.rs#L27-L36)
as the source of ChatGPT cache affinity. In a [public sign-in trace](https://github.com/openai/sign-in-with-chatgpt-devkit/issues/9#issuecomment-6730173506),
all 168 responses returned the header value as the cache key even when
the body specified a different key. Some continuations still missed.

For ChatGPT credentials, send the existing policy-derived `prompt_cache_key`
as `session-id` too. Use the journal's conversation ID for `thread-id`.
This keeps [workspace routing](0078-workspace-shared-prompt-cache.md)
stable across turns, tools and resumes. API keys use the body key alone.

Keep the original terminal argument strings when replaying Responses calls
to [preserve the prefix](https://developers.openai.com/api/docs/guides/keep-prefix-unchanged).
A [second client](https://github.com/openai/sign-in-with-chatgpt-devkit/issues/9#issuecomment-7540126180)
observed `prefix_mismatch` when it reserialized those strings. Older journals
fall back to encoding the recorded command.

The sign-in fixture checks four interactive Astra turns with each credential
type. It verifies outgoing headers, input history, settings and displayed
read and write counts with synthetic responses. It measures no live hit rate.

## Bounded verification

`make verify-cache` runs [Cache.tla](../../tests/formal/Cache.tla) with TLC.
Two conversations each run four Astra turns across a policy edit and a
credential switch, including a terminal call and resume. The fixture assigns
equal JSON values the same number, preserving exact strings. TLC compares
every pair of requests for routing and policy consistency. It reconstructs
each history from the prior request, the provider's reply and the next
user prompt or terminal result.

For every sequence of up to three calls drawn from twelve synthetic Responses
reports, TLC computes token totals independently and checks the Rust meter
and usage rows at 32 and 160 columns. A missing read makes the rate unknown
for the turn. A missing write hides the write total. Reads above input
invalidate both counts, while writes above the uncached remainder invalidate
only writes. The rate uses total reads divided by total input, rounded half
up to tenths of a percent. The TUI reserves 0% and 100% for exact endpoints.

## Earlier API-key verification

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
