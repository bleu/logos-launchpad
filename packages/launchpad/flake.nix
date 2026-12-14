{
  description = "Launchpad admin, configured-sales and shared core packages";

  inputs.logos-module-builder.url = "github:logos-co/logos-module-builder/4b7998272c5ec014bcac4bf1c7dbe7602c63a3c1";

  outputs = inputs@{ logos-module-builder, ... }:
    let
      inherit (logos-module-builder.inputs.nixpkgs) lib;
      inherit (builtins.fromTOML (builtins.readFile ../../Cargo.toml)) workspace;
      coreSource = builtins.path {
        path = ./core;
        name = "launchpad-core-source";
        filter = path: type: !(builtins.elem (builtins.baseNameOf path) [
          "target" "generated" "logos-rust-sdk-src"
        ]);
      };
    in {
      packages = lib.genAttrs [ "aarch64-darwin" ] (system:
        let
          pkgs = logos-module-builder.inputs.nixpkgs.legacyPackages.${system};
          # Avoid the pinned Bash locale crash in macOS build hooks.
          builder = import ./build-locale.nix { inherit logos-module-builder system; };
          sharedWorkspace = (pkgs.formats.toml {}).generate "launchpad-shared-workspace.toml" {
            workspace = {
              inherit (workspace) package lints;
              dependencies = {
                inherit (workspace.dependencies) borsh serde;
                integer-math.path = "crates/integer-math";
              };
            };
          };
          # The builder copies only rust-lib. Stage local dependencies inside it.
          stagedCore = pkgs.runCommand "launchpad-core" {} ''
            mkdir -p $out/rust-lib/crates
            cp -r ${coreSource}/. $out/
            chmod -R u+w $out
            cp -r ${coreSource}/logic $out/rust-lib/logic
            cp -r ${../../crates/sale-policy} $out/rust-lib/crates/sale-policy
            cp -r ${../../crates/integer-math} $out/rust-lib/crates/integer-math
            substituteInPlace $out/rust-lib/logic/Cargo.toml \
              --replace-fail '[workspace]' "" \
              --replace-fail '../../../../crates/sale-policy' '../crates/sale-policy'
            substituteInPlace $out/rust-lib/Cargo.toml \
              --replace-fail 'path = "../logic"' 'path = "logic"'
            printf '\n' >> $out/rust-lib/Cargo.toml
            cat ${sharedWorkspace} >> $out/rust-lib/Cargo.toml
          '';
          core = builder.lib.mkLogosModule {
            src = stagedCore;
            configFile = ./core/metadata.json;
            flakeInputs = inputs;
          };
          mkApp = src: logos-module-builder.lib.mkLogosQmlModule {
            inherit src;
            configFile = src + "/metadata.json";
            flakeInputs = inputs // { launchpad_core = core; };
          };
          admin = mkApp ./apps/admin;
          configuredSales = mkApp ./apps/configured-sales;
        in {
          default = pkgs.symlinkJoin {
            name = "launchpad-packages";
            paths = [
              core.packages.${system}.lgx-portable
              admin.packages.${system}.lgx-portable
              configuredSales.packages.${system}.lgx-portable
            ];
          };
          core-lgx = core.packages.${system}.lgx-portable;
          admin-lgx = admin.packages.${system}.lgx-portable;
          configured-sales-lgx = configuredSales.packages.${system}.lgx-portable;
          core-lidl = core.packages.${system}.lidl;
          core-generate = core.packages.${system}.generate;
          rust-sdk-src = logos-module-builder.packages.${system}.rust-sdk-src;
        });
    };
}
