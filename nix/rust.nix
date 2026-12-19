{ lib, stdenv, cacert, rustPlatform, cmake, makeWrapper, python3, openssh, sox, wl-clipboard, xclip }:
let
  manifest = builtins.fromTOML (builtins.readFile ../Cargo.toml);
  tools = [ openssh sox ] ++ lib.optionals stdenv.hostPlatform.isLinux [ wl-clipboard xclip ];
  version = (builtins.fromJSON (builtins.readFile ../release.json)).version;
in assert manifest.workspace.package.version == version;
rustPlatform.buildRustPackage {
  pname = "tny";
  inherit version;
  src = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions [ ../Cargo.toml ../Cargo.lock ../LICENSE ../crates ];
  };
  cargoLock.lockFile = ../Cargo.lock;
  nativeBuildInputs = [ makeWrapper cmake python3 ];
  dontUseCmakeConfigure = true;
  preBuild = ''
    export HOME="$TMPDIR"
  '';
  cargoBuildFlags = [ "--workspace" ];
  cargoTestFlags = [ "--workspace" ];
  stripAllList = lib.optional stdenv.hostPlatform.isLinux "bin";
  postInstall = ''
    install -Dm644 crates/ui/src/tny.lua "$out/share/tny/tny.lua"
    install -Dm644 LICENSE "$out/share/doc/tny/LICENSE"
    cargo metadata --offline --locked --format-version 1 --filter-platform "${stdenv.hostPlatform.rust.rustcTarget}" \
      | python3 ${./notices.py} > "$out/share/doc/tny/NOTICES"
    wrapProgram "$out/bin/tny" --suffix PATH : ${lib.makeBinPath tools} \
      --set-default SSL_CERT_FILE ${cacert}/etc/ssl/certs/ca-bundle.crt
  '';
  meta = {
    description = "Programmable terminal agent";
    mainProgram = "tny";
    license = lib.licenses.mit;
    platforms = lib.platforms.linux ++ lib.platforms.darwin;
  };
}
