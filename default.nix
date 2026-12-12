{ pkgs ? import <nixpkgs> { } }:
rec {
  tny = pkgs.callPackage ./nix/package.nix { };
  libtny = tny.override { library = true; };
}
