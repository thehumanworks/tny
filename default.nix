{ pkgs ? import <nixpkgs> { } }:
{
  tny = pkgs.callPackage ./nix/rust.nix { };
}
