{
  inputs.flake-utils.url = "github:numtide/flake-utils";
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  inputs.rust-overlay = {
    url = "github:oxalica/rust-overlay";
    inputs.nixpkgs.follows = "nixpkgs";
  };
  inputs.crane.url = "github:ipetkov/crane";
  inputs.nix2container = {
    url = "github:nlewo/nix2container";
    inputs.nixpkgs.follows = "nixpkgs";
  };

  outputs = {
    self,
    nixpkgs,
    flake-utils,
    rust-overlay,
    crane,
    nix2container,
  }:
    flake-utils.lib.eachSystem ["x86_64-linux" "aarch64-linux" "aarch64-darwin"] (
      system: let
        pkgs = import nixpkgs {
          inherit system;
          overlays = [(import rust-overlay)];
          config = {
            allowUnfree = true;
          };
        };
        # Same toolchain as rustup users
        rust = pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml;
        # Same channel, without clippy/rust-analyzer/rust-src: the build only needs rustc + cargo
        channel = (builtins.fromTOML (builtins.readFile ./rust-toolchain.toml)).toolchain.channel;
        craneLib = (crane.mkLib pkgs).overrideToolchain (p:
          p.rust-bin.fromRustupToolchain {
            inherit channel;
            profile = "minimal";
          });
        commonArgs = {
          # Cargo.toml, Cargo.lock and *.rs only, so README or hook edits don't rebuild
          src = craneLib.cleanCargoSource ./.;
          strictDeps = true;
          # Tests run in checks.tests; fmt and clippy only in the pre-commit hook (.githooks/pre-commit)
          doCheck = false;
          # Two rustc at a time, locally and in CI: the build pod has 3Gi
          CARGO_BUILD_JOBS = "2";
        };
        # Dependencies in their own derivation, so source changes don't rebuild them (once cached)
        cargoArtifacts = craneLib.buildDepsOnly commonArgs;
        artifluxync = craneLib.buildPackage (commonArgs // {inherit cargoArtifacts;});
      in {
        # CI runs `nix flake check` on Linux: the publish tests (rename, symlinks) run there too
        checks.tests = craneLib.cargoTest (commonArgs
          // {
            inherit cargoArtifacts;
            # commonArgs turns it off for the package build; without this the check runs no tests
            doCheck = true;
            # fetch's tests serve HTTP on 127.0.0.1
            __darwinAllowLocalNetworking = true;
          });

        packages =
          {
            default = artifluxync;
          }
          // pkgs.lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux {
            image = nix2container.packages.${system}.nix2container.buildImage {
              name = "artifluxync";
              # Separate layers per store path
              maxLayers = 100;
              config = {
                # No shell or CA bundle: kube trusts only the service account's ca.crt,
                # and source-controller is plain HTTP checked by digest.
                Entrypoint = ["${artifluxync}/bin/artifluxync"];
                User = "65532:65532";
                # Links the ghcr package to the repo; the version lives in the tag, set by release.yaml
                Labels = {
                  "org.opencontainers.image.source" = "https://github.com/dnnnvx/artifluxync";
                  "org.opencontainers.image.licenses" = "Apache-2.0";
                };
              };
            };
          };

        devShells.default = pkgs.mkShell {
          __darwinAllowLocalNetworking = true;
          shellHook = ''
            echo "Hello!"
            git config core.hooksPath .githooks
          '';
          packages = with pkgs; [
            rust
          ];
        };
      }
    );
}
