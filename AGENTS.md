Keep Tiny small. Expose only terminal. Keep context changes explicit and saved turns single-writer.
Preserve the public C ABI. Embedding never enables shell execution.
Use one build per worktree. Run `nix develop -c make quality test-workspace leaks leaks-workspace valgrind` on Linux.
Run `nix flake check` for packaging. `make test-intent` uses paid OpenAI requests and needs authorization.
