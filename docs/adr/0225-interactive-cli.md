# 0225 — A small terminal UI and ChatGPT sign-in

Accepted 2026-12-12. Amends [0224](0224-one-terminal.md) for the interactive
CLI and updates the OpenAI login in
[0186](0186-sign-in-with-chatgpt-openai-provider.md).

## Decision

Keep the two human entry points requested by the owner. People can open tny,
sign in with ChatGPT and see the active session, commands and streamed output.
ANSI scrolling regions and terminal line editing suffice. Batch and interactive
requests use the same turn loop. Neither feature adds a model tool, changes
instructions or chooses what stays in context.

Use OpenAI's [public agent sign-in flow](https://developers.openai.com/siwc/token-sharing-open-source/sign-in)
with a loopback callback, PKCE and the public Responses endpoint. OpenSSL 3
verifies ID token signatures against the issuer's public keys. The CLI never
puts tokens in the browser command or printed URL. Reauthorization reuses the
issued client ID and checks the subject. Store accounts separately and serialize
token rotation. Keep API keys authoritative for callers that supply them.
The library and model tool schema stay independent of the terminal UI and login.

## Evidence

[The loopback tests](../../tests/signin.mjs) exercise a signed login, reject
invalid identities, check scope and endpoint boundaries, race two refreshes
and check revocation. On Linux a pseudo-terminal starts signed out, completes
`/login`, runs a command, receives a streamed answer, changes sessions and exits.
The issuer and model in these tests are fixtures. Only the CLI links libcrypto.
