{
  description = "tny, a native terminal agent";
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  inputs.rex = {
    url = "https://pkgs.superlogical.com/rex/nix/stable/1.0.1.tar.gz";
    inputs.nixpkgs.follows = "nixpkgs";
  };
  outputs = { self, nixpkgs, rex }:
    let
      each = nixpkgs.lib.genAttrs [ "aarch64-darwin" "aarch64-linux" "x86_64-linux" ];
    in {
      overlays.default = final: _: import ./default.nix { pkgs = final; };
      packages = each (system:
        let packages = import ./default.nix { pkgs = nixpkgs.legacyPackages.${system}; };
        in packages // {
          default = packages.tny;
          release-tools = with nixpkgs.legacyPackages.${system}; buildEnv {
            name = "tny-release-tools";
            paths = [ rustc cargo pkg-config nodejs python3 ] ++ lib.optional stdenv.hostPlatform.isLinux curl.dev;
            pathsToLink = [ "/bin" "/include/curl" ];
          };
        });
      checks = each (system: {
        kernel = self.packages.${system}.tny;
        harness = nixpkgs.legacyPackages.${system}.callPackage ./nix/tests.nix {
          tny = self.packages.${system}.tny-classic;
        };
      });
      devShells = each (system: {
        default = import ./shell.nix { pkgs = nixpkgs.legacyPackages.${system}; };
        media = import ./shell.nix { pkgs = nixpkgs.legacyPackages.${system}; media = true; };
        rex = import ./shell.nix {
          pkgs = nixpkgs.legacyPackages.${system};
          rex = rex.packages.${system}.rex;
        };
      });
    };
}
