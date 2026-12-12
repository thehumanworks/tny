{ pkgs ? import <nixpkgs> { } }:
pkgs.mkShell {
  packages = [ pkgs.nodejs pkgs.clang-tools pkgs.curl.dev pkgs.openssl.dev ]
    ++ pkgs.lib.optional pkgs.stdenv.hostPlatform.isLinux pkgs.util-linux;
  CURL_LIB = "${pkgs.lib.getLib pkgs.curl}/lib/libcurl${pkgs.stdenv.hostPlatform.extensions.sharedLibrary}";
}
