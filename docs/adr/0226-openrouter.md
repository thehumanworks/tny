# 0226 — OpenRouter defaults on the native HTTP client

Accepted 2026-12-12. Updates the generic OpenRouter profile in
[0152](0152-native-http-only-providers.md).

Use the existing CLI profile settings for OpenRouter. Supply its public
API root, the OpenAI default model prefixed with `openai/`, and Responses
as defaults. Keep other custom profiles on Chat Completions. Do not guess
the protocol from the model name or retry on another endpoint. A live
`gpt-6.2-sol` tool call through OpenAI succeeded with Responses while
OpenAI rejected tools with this model on Chat Completions.

[OpenRouter Responses](https://openrouter.ai/docs/api_reference/responses/overview)
is stateless. Send the active view with `store: false` on each request.
On Chat Completions, preserve the ordered
[reasoning details](https://openrouter.ai/docs/guides/best-practices/reasoning-tokens)
with their assistant message. The [provider tests](../../tests/harness.mjs)
check both tool-result round trips, resume, protocol overrides and key selection.
