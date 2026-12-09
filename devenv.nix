{ pkgs, ... }:

{
  packages = [
    pkgs.cargo-insta
    pkgs.git
    pkgs.just
    pkgs.prek
    pkgs.zizmor
  ];

  languages.rust = {
    enable = true;
    toolchainFile = ./rust-toolchain.toml;
  };

  enterTest = ''
    rustc --version
    cargo --version
    just --version
    prek --version
    zizmor --version
  '';
}
