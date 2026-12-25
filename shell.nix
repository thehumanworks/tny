{ pkgs ? import <nixpkgs> { }, media ? false, rex ? null }:
pkgs.mkShell {
  packages = with pkgs; [
    nodejs git gnumake cmake python3 openssh
    ast-grep tlaplus18 tmux actionlint ruff shellcheck
    (pkgs.callPackage ./nix/verus.nix { })
    rustc cargo rustfmt clippy lua5_1
  ] ++ lib.optional (rex != null) rex
    ++ lib.optionals media [ espeak-ng ffmpeg-headless ]
    ++ lib.optionals stdenv.hostPlatform.isLinux [ sox util-linux valgrind tini wl-clipboard xclip ];
}
