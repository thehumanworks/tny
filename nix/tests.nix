{ tny, nodejs, lib, stdenv, util-linux }:
tny.overrideAttrs (old: {
  pname = "tny-tested";
  doCheck = true;
  nativeCheckInputs = [ nodejs ] ++ lib.optional stdenv.hostPlatform.isLinux util-linux;
  checkTarget = "test";
})
