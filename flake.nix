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
            paths = [ rustc cargo nodejs python3 gnumake cmake tmux ];
            pathsToLink = [ "/bin" ];
          };
        });
      checks = each (system: {
        kernel = self.packages.${system}.tny;
        ui = self.packages.${system}.tny-ui;
        harness = nixpkgs.legacyPackages.${system}.callPackage ./nix/tests.nix {
          inherit (self.packages.${system}) tny;
        };
      });
      devShells = each (system: {
        default = import ./shell.nix { pkgs = nixpkgs.legacyPackages.${system}; };
        media = import ./shell.nix { pkgs = nixpkgs.legacyPackages.${system}; media = true; };
        rex = import ./shell.nix {
          pkgs = nixpkgs.legacyPackages.${system};
          rex = rex.packages.${system}.rex;
        };
      } // nixpkgs.lib.optionalAttrs (system == "x86_64-linux") {
        # Isolate the full browser and emulator test dependencies from
        # ordinary development, the Rust packages and their consumers.
        ui = let pkgs = nixpkgs.legacyPackages.${system}; in pkgs.mkShell {
          inputsFrom = [ self.devShells.${system}.default ];
          packages = with pkgs; [ chromium kitty xterm xvfb-run xdotool imagemagick ];
          UI_TEST_GL = pkgs.lib.makeLibraryPath [ pkgs.libglvnd pkgs.mesa ];
          UI_TEST_DRI = "${pkgs.mesa}/lib/dri";
          UI_TEST_FONTS = pkgs.makeFontsConf { fontDirectories = [ pkgs.dejavu_fonts ]; };
        };
      });
    };
}
