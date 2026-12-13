# 0227 — Remote ChatGPT sign-in

Accepted 2026-12-12. Updates [0225](0225-interactive-cli.md) and replaces the
`--device` rejection in [0186](0186-sign-in-with-chatgpt-openai-provider.md).

A browser on a phone redirects to the phone's loopback interface. Let the
user carry the callback URL back to the machine running tny. `login --device`
skips the browser launcher and accepts the URL on standard input. Interactive
login accepts it alongside the loopback listener.

Keep one OAuth authorization-code flow with PKCE. A paste must match this
attempt's exact redirect URI and state. Both inputs use the same query
decoder, client binding, token exchange and identity verification. The
terminal hides the paste and restores its settings when the wait ends.

[Sign-in tests](../../tests/signin.mjs) complete registration and reconnect
by paste, reject malformed and stale callbacks, and exercise the TUI and
loopback listener in the same session.
