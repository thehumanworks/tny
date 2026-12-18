{ lib }:
lib.fileset.toSource {
  root = ../.;
  fileset = lib.fileset.unions [
    ../src
    ../third_party/yyjson
    ../include
    ../abi
    ../Makefile
    ../release.json
    ../libtny.pc.in
    ../tests
    ../sgconfig.yml
    ../ast-grep
  ];
}
