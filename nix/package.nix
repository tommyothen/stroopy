{
  lib, callPackage, rustPlatform, runCommand, makeWrapper,
  mesa, pipewire, wtype, wl-clipboard, curl, grim, tesseract, glib,
  coreutils, libglvnd, libx11, libxext, replaceVars,
}:

let
  llama = callPackage ./llama.nix { };
  windows = callPackage ./windows.nix { };
  version = (lib.importTOML ../Cargo.toml).workspace.package.version;

  rust = rustPlatform.buildRustPackage {
    pname = "stroopy-rust";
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
runCommand "stroopy-${version}" {
  nativeBuildInputs = [ makeWrapper ];
  meta.mainProgram = "stroopy";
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

  makeWrapper ${rust}/bin/stroopy "$out/bin/stroopy" --prefix PATH : "$out/bin:${lib.makeBinPath [ coreutils curl glib wl-clipboard ]}"
  makeWrapper ${rust}/bin/stroopyd "$out/bin/stroopyd" \
    --prefix PATH : "$out/bin:${tools}" "''${gpu[@]}" \
    --run "$(usageGuard 'stroopyd')"
  makeWrapper ${rust}/bin/stroopy-bonk "$out/bin/stroopy-bonk" "''${gpu[@]}"
  makeWrapper ${rust}/bin/stroopy-screen "$out/bin/stroopy-screen" --prefix PATH : "${reading}"
  makeWrapper ${windows}/bin/stroopy-window "$out/bin/stroopy-window" "''${gpu[@]}" \
    --run "$(usageGuard 'stroopy-window [size] [position] < events.jsonl')"
  makeWrapper ${windows}/bin/stroopy-settings "$out/bin/stroopy-settings" "''${gpu[@]}" \
    --run "$(usageGuard 'stroopy-settings < settings.jsonl')"

  install -Dm644 ${../assets/logo.svg} "$out/share/icons/hicolor/scalable/apps/stroopy.svg"
  install -Dm644 ${../LICENSE} "$out/share/licenses/stroopy/LICENSE"
  install -Dm644 ${../THIRD-PARTY-NOTICES} "$out/share/licenses/stroopy/THIRD-PARTY-NOTICES"
  mkdir -p "$out/share/applications"
  cat > "$out/share/applications/stroopy.desktop" <<EOF
  [Desktop Entry]
  Type=Application
  Name=Stroopy
  Exec=$out/bin/stroopy settings
  Icon=$out/share/icons/hicolor/scalable/apps/stroopy.svg
  Categories=Utility;
  EOF
''
