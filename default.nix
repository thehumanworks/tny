{ pkgs ? import <nixpkgs> { } }:
{
  tny-ui = pkgs.callPackage ./nix/rust.nix { uiOnly = true; };
  tny = pkgs.callPackage ./nix/rust.nix { };
}
