# 13 — Exercise Nix on aarch64-linux

`flake.nix` declares `aarch64-linux` alongside `x86_64-linux` and
`aarch64-darwin`. In `.github/workflows/ci.yml`, `nix flake check` runs only
in the `workspace` job on `ubuntu-24.04` (x86_64). The `ubuntu-24.04-arm`
entry of the `native` job builds with the locked release tools and the system
linker, so it does not cover the Nix package or its checks.

## Work

- Run `nix flake check` and a smoke test of the Nix-built `tny` on
  `ubuntu-24.04-arm`.

## Acceptance

- A Nix-only breakage on aarch64-linux fails CI the same way it would on
  x86_64-linux.
