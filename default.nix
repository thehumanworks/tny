{ pkgs ? import <nixpkgs> { } }:
rec {
  tny = pkgs.callPackage ./nix/rust.nix { };
  tny-classic = pkgs.callPackage ./nix/package.nix { };
  libtny = tny-classic.override { library = true; };
}
