{ pkgs ? import <nixpkgs> { } }:
pkgs.mkShell {
  packages = with pkgs; [
    nodejs clang-tools curl.dev openssl.dev git gnumake python3 openssh
    ast-grep tlaplus18 tmux actionlint ruff shellcheck
  ] ++ lib.optionals stdenv.hostPlatform.isLinux [ util-linux valgrind tini ];
  CURL_LIB = "${pkgs.lib.getLib pkgs.curl}/lib/libcurl${pkgs.stdenv.hostPlatform.extensions.sharedLibrary}";
}
