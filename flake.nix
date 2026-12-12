{
  description = "tny, a native terminal agent";
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  outputs = { self, nixpkgs }:
    let
      each = nixpkgs.lib.genAttrs [ "aarch64-darwin" "aarch64-linux" "x86_64-linux" ];
    in {
      overlays.default = final: _: import ./default.nix { pkgs = final; };
      packages = each (system:
        let packages = import ./default.nix { pkgs = nixpkgs.legacyPackages.${system}; };
        in packages // { default = packages.tny; });
      checks = each (system: {
        harness = nixpkgs.legacyPackages.${system}.callPackage ./nix/tests.nix {
          inherit (self.packages.${system}) tny;
        };
      });
      devShells = each (system: {
        default = import ./shell.nix { pkgs = nixpkgs.legacyPackages.${system}; };
      });
    };
}
