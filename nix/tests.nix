{ tny, nodejs, lib, stdenv, util-linux, ast-grep, tlaplus18 }:
tny.overrideAttrs (old: {
  pname = "tny-tested";
  doCheck = true;
  nativeCheckInputs = [ nodejs ast-grep tlaplus18 ] ++ lib.optional stdenv.hostPlatform.isLinux util-linux;
  checkTarget = "test-classic lint-ast verify-completion";
})
