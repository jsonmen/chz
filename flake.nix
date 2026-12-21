{
  description = "Nix flake for chz";

  inputs = {
    nixpkgs.url = "github:nixos/nixpkgs/nixos-unstable";
    flake-utils.url = "github:numtide/flake-utils";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    {
      self,
      nixpkgs,
      flake-utils,
      rust-overlay,
    }:
    flake-utils.lib.eachDefaultSystem (
      system:
      let
        pkgs = import nixpkgs {
          inherit system;
          overlays = [ (import rust-overlay) ];
        };

        rustToolchain = pkgs.rust-bin.stable.latest.default.override {
          extensions = [
            "rust-src"
            "clippy"
            "rust-analyzer"
          ];
        };

        rustPlatform = pkgs.makeRustPlatform {
          cargo = rustToolchain;
          rustc = rustToolchain;
        };

        readVersion =
          path:
          let
            toml = builtins.fromTOML (builtins.readFile (toString path));
          in
          toml.package.version or toml.workspace.package.version or "0.0.0-dev";

        cargoToml = builtins.fromTOML (builtins.readFile ./Cargo.toml);
        pkgName = cargoToml.package.name or "chz";
        pkgVersion = readVersion ./Cargo.toml;

        chz = rustPlatform.buildRustPackage {
          pname = pkgName;
          version = pkgVersion;
          src = ./.;

          cargoLock.lockFile = ./Cargo.lock;

          nativeBuildInputs = with pkgs; [
            pkg-config
          ];

          buildInputs = with pkgs; [
            openssl
            zstd
          ];

          meta = with pkgs.lib; {
            description = "Minimalist CLI and TUI harness for chryzantema";
            homepage = "https://github.com/jsonmen/chz";
            mainProgram = "chz";
            platforms = platforms.unix;
          };
        };
      in
      {
        packages = {
          default = chz;
          chz = chz;
        };

        apps = {
          default = flake-utils.lib.mkApp { drv = chz; };
          chz = flake-utils.lib.mkApp { drv = chz; };
        };

        checks = {
          build = chz;

          clippy = rustPlatform.buildRustPackage {
            pname = "${pkgName}-clippy";
            version = pkgVersion;
            src = ./.;

            cargoLock.lockFile = ./Cargo.lock;

            nativeBuildInputs = with pkgs; [
              pkg-config
              rustToolchain
            ];

            buildInputs = with pkgs; [
              openssl
              zstd
            ];

            doCheck = false;

            buildPhase = ''
              runHook preBuild
              cargo clippy --workspace --all-targets -- -D warnings
              runHook postBuild
            '';

            installPhase = "touch $out";
          };

          fmt = pkgs.stdenv.mkDerivation {
            name = "${pkgName}-fmt-check";
            src = ./.;
            nativeBuildInputs = [ rustToolchain ];
            buildPhase = "cargo fmt --all -- --check";
            installPhase = "touch $out";
          };
        };

        devShells.default = pkgs.mkShell {
          nativeBuildInputs = with pkgs; [
            rustToolchain
            pkg-config
          ];

          buildInputs = with pkgs; [
            openssl
            zstd
          ];

          CC = "gcc";
          CXX = "g++";
          RUST_SRC_PATH = "${rustToolchain}/lib/rustlib/src/rust/library";
        };
      }
    )
    // {
      overlays.default = final: _prev: {
        chz = self.packages.${final.stdenv.hostPlatform.system}.chz;
      };

      nixosModules.default =
        {
          config,
          lib,
          pkgs,
          ...
        }:
        let
          cfg = config.programs.chz;
          sys = pkgs.stdenv.hostPlatform.system;
          pkgSet = self.packages.${sys};
          tomlFormat = pkgs.formats.toml { };
        in
        {
          options.programs.chz = {
            enable = lib.mkEnableOption "chz CLI/TUI harness for chryzantema";

            package = lib.mkOption {
              type = lib.types.package;
              default = pkgSet.chz;
              defaultText = lib.literalExpression "self.packages.\${pkgs.stdenv.hostPlatform.system}.chz";
              description = "The chz package to install.";
            };

            settings = lib.mkOption {
              type = tomlFormat.type;
              default = { };
              description = "Configuration written to chz.toml (under XDG config / chz config dir).";
            };
          };

          config = lib.mkIf cfg.enable {
            environment.systemPackages = [ cfg.package ];
          };
        };
      homeManagerModules.default =
        {
          config,
          lib,
          pkgs,
          ...
        }:
        let
          cfg = config.programs.chz;
          sys = pkgs.stdenv.hostPlatform.system;
          tomlFormat = pkgs.formats.toml { };
        in
        {
          options.programs.chz = {
            enable = lib.mkEnableOption "chz CLI/TUI harness for chryzantema";
            package = lib.mkOption {
              type = lib.types.package;
              default = self.packages.${sys}.chz;
            };
            settings = lib.mkOption {
              type = tomlFormat.type;
              default = { };
            };
          };

          config = lib.mkIf cfg.enable {
            home.packages = [ cfg.package ];
            xdg.configFile."chz/chz.toml" = lib.mkIf (cfg.settings != { }) {
              source = tomlFormat.generate "chz.toml" cfg.settings;
            };
          };
        };
    };
}
