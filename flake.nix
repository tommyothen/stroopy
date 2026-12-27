{
  description = "Murmur voice typing for Wayland";
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs = { nixpkgs, ... }:
    let
      pkgs = nixpkgs.legacyPackages.x86_64-linux;
      murmur = pkgs.callPackage ./nix/package.nix { };
    in {
      packages.x86_64-linux.default = murmur;
      homeManagerModules.default = import ./nix/home-manager.nix murmur;
    };
}
