{ lib, stdenv, fetchurl, unzip, makeWrapper, autoPatchelfHook, zlib }:
let
  # The Verus driver links against a specific upstream librustc_driver.
  # Keep that sysroot private so Cargo still uses the workspace compiler.
  version = "0.2026.12.13.c2ee748";
  rustVersion = "1.100.1";
  target = stdenv.hostPlatform.rust.cargoShortTarget;
  # GitHub release asset digests and upstream Rust dist manifest (2026-11-27).
  pins = {
    x86_64-linux = {
      platform = "x86-linux";
      verus = "89abcab3d7c28414c3f6b8a438e67a5d1f45d4432e67a6f565130be60d76e865";
      rustc = "sha256-6Ojwp52iOnUmrqNPLaWeluqPUeTvXlo4MfcfQeY6SV4=";
      std = "sha256-J8b/jOfWqWjcmMdODCFKkqHnth18KwJxiQQLxkmkvcE=";
    };
    aarch64-linux = {
      platform = "arm64-linux";
      verus = "5911851bd2a2083bf4072359f14d06c57f92c31ab17237f6e75506f3d4dfc5ac";
      rustc = "sha256-HBlcZCcE4p2Qj3hOTfaz/ZC8eS+KyKGyIrHfo2yPnkA=";
      std = "sha256-DTEzSSywY+VAc0WPBdxZ1+wFqUT2lC9HhUtq73S27CY=";
    };
    aarch64-darwin = {
      platform = "arm64-macos";
      verus = "cd4dadc450ecead8bc9b52a7e14f8da43d9d38d4fc57f157a23fc06a08afa6e3";
      rustc = "sha256-SKSZZWTBq8pMwSf7bEoHT6PzClpOKFQTUkEFB92ZQgE=";
      std = "sha256-gJWhsppOqMySM1FaR6rMdwjC/3mlubkUJCzk3/Fie4Q=";
    };
  }.${stdenv.hostPlatform.system};
  archive = fetchurl {
    url = "https://github.com/verus-lang/verus/releases/download/release/${version}/verus-${version}-${pins.platform}.zip";
    sha256 = pins.verus;
  };
  component = name: hash: fetchurl {
    url = "https://static.rust-lang.org/dist/2026-11-27/${name}-${rustVersion}-${target}.tar.xz";
    inherit hash;
  };
in
stdenv.mkDerivation {
  pname = "tny-verus";
  inherit version;
  dontUnpack = true;
  dontStrip = true;
  nativeBuildInputs = [ unzip makeWrapper ] ++ lib.optional stdenv.hostPlatform.isLinux autoPatchelfHook;
  buildInputs = lib.optionals stdenv.hostPlatform.isLinux [ stdenv.cc.cc.lib zlib ];
  installPhase = ''
    mkdir -p "$out/bin"
    unzip -q ${archive}
    mv verus-${pins.platform} "$out/verus"
    tar -xJf ${component "rustc" pins.rustc} -C "$out" --strip-components=2 \
      rustc-${rustVersion}-${target}/rustc/lib
    tar -xJf ${component "rust-std" pins.std} -C "$out" --strip-components=2 \
      rust-std-${rustVersion}-${target}/rust-std-${target}/lib
    makeWrapper "$out/verus/verus" "$out/bin/verus" \
      --set VERUS_USE_RUSTUP 0 \
      --set VERUS_Z3_PATH "$out/verus/z3" \
      --prefix ${if stdenv.hostPlatform.isDarwin then "DYLD_LIBRARY_PATH" else "LD_LIBRARY_PATH"} : "$out/lib" \
      --add-flags "--sysroot=$out"
  '';
}
