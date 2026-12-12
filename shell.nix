{ pkgs ? import <nixpkgs> { } }:
pkgs.mkShell {
  packages = [ pkgs.nodejs pkgs.clang-tools pkgs.curl.dev ];
  CURL_LIB = "${pkgs.lib.getLib pkgs.curl}/lib/libcurl${pkgs.stdenv.hostPlatform.extensions.sharedLibrary}";
}
