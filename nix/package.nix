{ lib, stdenv, curl, openssl, runtimeShell, library ? false }:
stdenv.mkDerivation {
  pname = if library then "libtny" else "tny-classic";
  version = (builtins.fromJSON (builtins.readFile ../release.json)).version;
  src = import ./source.nix { inherit lib; };
  buildInputs = [ curl ] ++ lib.optional (!library) openssl;
  strictDeps = true;
  enableParallelBuilding = true;
  makeFlags = [
    "PREFIX=$(out)"
    "HOST_SHELL=${runtimeShell}"
    "CURL_LIB=${lib.getLib curl}/lib/libcurl${stdenv.hostPlatform.extensions.sharedLibrary}"
    "LTO=-flto"
  ];
  buildFlags = [ (if library then "lib" else "classic") ];
  installTargets = [ (if library then "install-lib" else "install-classic") ];
  meta = {
    description = "Native agent harness with explicit context control";
    license = lib.licenses.mit;
    platforms = lib.platforms.linux ++ lib.platforms.darwin;
  } // lib.optionalAttrs (!library) { mainProgram = "tny"; };
}
