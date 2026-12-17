{
  pkgs,
  inputs,
  ...
}:

let
  rustPkgs = pkgs.extend inputs.rust-overlay.overlays.default;
  nightlyRustfmt = rustPkgs.rust-bin.nightly."2026-10-13".rustfmt;
in
{
  # Use pinned nightly rustfmt for unstable import-grouping options in .rustfmt.toml.
  env.RUSTFMT = "${nightlyRustfmt}/bin/rustfmt";

  packages = [
    pkgs.cargo-insta
    pkgs.deno
    pkgs.git
    pkgs.just
    pkgs.prek
    pkgs.uv
    pkgs.zizmor
  ];

  languages.rust = {
    enable = true;
    toolchainFile = ./rust-toolchain.toml;
  };

  enterTest = ''
    rustc --version
    cargo --version
    deno --version
    "$RUSTFMT" --version
    just --version
    prek --version
    uv --version
    zizmor --version
  '';
}
