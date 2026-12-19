{ pkgs ? import <nixpkgs> { }, media ? false, rex ? null }:
pkgs.mkShell {
  packages = with pkgs; [
    nodejs git gnumake cmake python3 openssh
    ast-grep tlaplus18 tmux actionlint ruff shellcheck
    rustc cargo rustfmt clippy sox lua5_1
  ] ++ lib.optional (rex != null) rex
    ++ lib.optionals media [ espeak-ng ffmpeg-headless ]
    ++ lib.optionals stdenv.hostPlatform.isLinux [ util-linux valgrind tini wl-clipboard xclip ];
}
