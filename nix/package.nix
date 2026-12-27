{
  lib, callPackage, rustPlatform, runCommand, makeWrapper,
  mesa, pipewire, wtype, wl-clipboard, grim, tesseract, glib,
  coreutils, libglvnd, libx11, libxext, replaceVars,
}:

let
  llama = callPackage ./llama.nix { };
  windows = callPackage ./windows.nix { };
  version = (lib.importTOML ../Cargo.toml).workspace.package.version;

  rust = rustPlatform.buildRustPackage {
    pname = "murmur-rust";
    inherit version;
    src = lib.fileset.toSource {
      root = ../.;
      fileset = lib.fileset.unions [ ../Cargo.toml ../Cargo.lock ../crates ];
    };
    cargoLock.lockFile = ../Cargo.lock;
    buildInputs = [ llama ];
  };

  tools = lib.makeBinPath [ llama pipewire wtype wl-clipboard ];

  reading = lib.makeBinPath [ grim (tesseract.override { enableLanguages = [ "eng" ]; }) ];

  # Limit probing to desktop drivers and the software fallback.
  drivers = lib.concatMapStringsSep ":"
    (name: "${mesa}/share/vulkan/icd.d/${name}_icd.x86_64.json")
    [ "intel" "intel_hasvk" "radeon" "nouveau" "lvp" ];

  nvidia = replaceVars ./nvidia.sh {
    inherit coreutils;
    libraries = lib.makeLibraryPath [ libglvnd libx11 libxext ];
  };
in
runCommand "murmur-${version}" {
  nativeBuildInputs = [ makeWrapper ];
  meta.mainProgram = "murmur";
} ''
  # On a standalone Nix installation, use Mesa's store paths in place of
  # the host ICDs, which expect libraries from the host's dynamic linker.
  # NVIDIA's is the exception, see nvidia.sh. A VK_DRIVER_FILES already set wins.
  gpu=(
    --run 'if [[ ! -d /run/opengl-driver ]]; then hostDrivers=''${VK_DRIVER_FILES-}'
    --set-default VK_DRIVER_FILES ${drivers}
    --set-default VK_IMPLICIT_LAYER_PATH ${mesa}/share/vulkan/implicit_layer.d
    --run '[[ -n $hostDrivers ]] || . ${nvidia}; fi'
  )

  # These helpers otherwise ignore help flags and open the display or start a daemon.
  usageGuard() {
    echo "if [[ \$1 == --help || \$1 == -h ]]; then echo 'Usage: $1'; exit 0; fi"
  }

  makeWrapper ${rust}/bin/murmur "$out/bin/murmur" --prefix PATH : "$out/bin:${lib.makeBinPath [ glib wl-clipboard ]}"
  makeWrapper ${rust}/bin/murmurd "$out/bin/murmurd" \
    --prefix PATH : "$out/bin:${tools}" "''${gpu[@]}" \
    --run "$(usageGuard 'murmurd')"
  makeWrapper ${rust}/bin/murmur-bonk "$out/bin/murmur-bonk" "''${gpu[@]}"
  makeWrapper ${rust}/bin/murmur-screen "$out/bin/murmur-screen" --prefix PATH : "${reading}"
  makeWrapper ${windows}/bin/murmur-window "$out/bin/murmur-window" "''${gpu[@]}" \
    --run "$(usageGuard 'murmur-window [size] [position] < events.jsonl')"
  makeWrapper ${windows}/bin/murmur-settings "$out/bin/murmur-settings" "''${gpu[@]}" \
    --run "$(usageGuard 'murmur-settings < settings.jsonl')"

  install -Dm644 ${../assets/logo.svg} "$out/share/icons/hicolor/scalable/apps/murmur.svg"
  install -Dm644 ${../LICENSE} "$out/share/licenses/murmur/LICENSE"
  install -Dm644 ${../THIRD-PARTY-NOTICES} "$out/share/licenses/murmur/THIRD-PARTY-NOTICES"
  mkdir -p "$out/share/applications"
  cat > "$out/share/applications/murmur.desktop" <<EOF
  [Desktop Entry]
  Type=Application
  Name=Custard
  Exec=$out/bin/murmur settings
  Icon=$out/share/icons/hicolor/scalable/apps/murmur.svg
  Categories=Utility;
  EOF
''
