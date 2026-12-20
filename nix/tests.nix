{ tny, runtimeShell, runCommand, nodejs, git, util-linux, ast-grep, lib, stdenv }:
runCommand "tny-tested-${tny.version}" {
  nativeBuildInputs = [ nodejs git ast-grep ] ++ lib.optional stdenv.hostPlatform.isLinux util-linux;
} ''
  export SHELL=${runtimeShell}
  cp ${../release.json} release.json
  cp ${../sgconfig.yml} sgconfig.yml
  cp -R ${../ast-grep} ast-grep
  cp -R ${../crates} crates
  ast-grep test --skip-snapshot-tests
  ast-grep scan crates
  ${tny}/bin/tny-ui render < crates/ui/src/demo.json | grep -q "Night train"
  node ${../tests/harness.mjs} ${tny}/bin
  node ${../tests/signin.mjs} ${tny}/bin
  export SSL_CERT_FILE="$PWD/missing-ca-bundle"
  ${tny}/bin/tny --ephemeral harness show >/dev/null
  cmp ${tny}/share/tny/tny.lua <(${tny}/bin/tny rex)
  touch "$out"
''
