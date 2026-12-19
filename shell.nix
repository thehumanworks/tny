{ pkgs ? import <nixpkgs> { }, media ? false, rex ? null }:
pkgs.mkShell {
  packages = with pkgs; [
    nodejs clang-tools curl.dev openssl.dev git gnumake python3 openssh
    ast-grep tlaplus18 tmux actionlint ruff shellcheck
    rustc cargo rustfmt clippy pkg-config sox lua5_1
  ] ++ lib.optional (rex != null) rex
    ++ lib.optionals media [ espeak-ng ffmpeg-headless ]
    ++ lib.optionals stdenv.hostPlatform.isLinux [ util-linux valgrind tini wl-clipboard xclip ];
  CURL_LIB = "${pkgs.lib.getLib pkgs.curl}/lib/libcurl${pkgs.stdenv.hostPlatform.extensions.sharedLibrary}";
}
