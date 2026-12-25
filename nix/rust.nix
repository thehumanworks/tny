{ lib, stdenv, cacert, rustPlatform, cmake, makeWrapper, python3, git, openssh, sox, wl-clipboard, xclip, uiOnly ? false }:
let
  pname = if uiOnly then "tny-ui" else "tny";
  flags = if uiOnly then [ "-p" "tny-ui" ] else [ "--workspace" ];
  manifest = builtins.fromTOML (builtins.readFile ../Cargo.toml);
  tools = [ git openssh ] ++ lib.optionals stdenv.hostPlatform.isLinux [ sox wl-clipboard xclip ];
  tinyVersion = (builtins.fromJSON (builtins.readFile ../release.json)).version;
  uiVersion = (builtins.fromTOML (builtins.readFile ../crates/ui/Cargo.toml)).package.version;
  version = if uiOnly then uiVersion else tinyVersion;
in assert manifest.workspace.package.version == tinyVersion;
rustPlatform.buildRustPackage {
  inherit pname version;
  src = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions [ ../Cargo.toml ../Cargo.lock ../LICENSE ../crates ];
  };
  cargoLock.lockFile = ../Cargo.lock;
  nativeBuildInputs = [ python3 ] ++ lib.optionals (!uiOnly) [ makeWrapper cmake ];
  dontUseCmakeConfigure = true;
  preBuild = ''
    export HOME="$TMPDIR"
  '';
  cargoBuildFlags = flags;
  cargoTestFlags = flags;
  stripAllList = lib.optional stdenv.hostPlatform.isLinux "bin";
  postInstall = ''
    install -Dm644 LICENSE "$out/share/doc/${pname}/LICENSE"
    cargo metadata --offline --locked --format-version 1 --filter-platform "${stdenv.hostPlatform.rust.rustcTarget}" \
      | python3 ${./notices.py} > "$out/share/doc/${pname}/NOTICES"
  '' + lib.optionalString (!uiOnly) ''
    install -Dm644 crates/tny/src/rex/tny.lua "$out/share/tny/tny.lua"
    wrapProgram "$out/bin/tny" --suffix PATH : ${lib.makeBinPath tools} \
      --set-default SSL_CERT_FILE ${cacert}/etc/ssl/certs/ca-bundle.crt
  '';
  meta = {
    description = if uiOnly then "Interactive terminal cards and MCP tool" else "Programmable terminal agent";
    mainProgram = pname;
    license = lib.licenses.mit;
    platforms = lib.platforms.linux ++ lib.platforms.darwin;
  };
}
