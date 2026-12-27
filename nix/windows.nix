{
  stdenvNoCC, stdenv, lib, fetchurl, fetchFromGitHub, clang, patchelf, pkg-config,
  wayland-scanner, wayland-protocols,
  callPackage, wayland, libxkbcommon, libxcb, harfbuzz, fontconfig, freetype,
}:

let
  version = "0.0.24";
  blood = fetchurl {
    url = "https://github.com/anomalyco/blood/releases/download/v${version}/blood-${version}-linux-x86_64.tar.gz";
    hash = "sha256-4XqHNlnY77yLdypQ/f2l1MqjSRjwPWm3u8UZAorO2pQ=";
  };
  ui = fetchFromGitHub {
    owner = "anomalyco";
    repo = "blood";
    rev = "41b020de0f8213cccfbd1d538d937ca0eb4b9c1a";
    hash = "sha256-iLFovwUeOrIohBL1ucCvyhvwCU0q/QbEeVhTmy5f83M=";
  };
  # Switch to ./wgpu-release.nix to use the unpatched upstream zip.
  wgpu = callPackage ./wgpu.nix { };
in
stdenvNoCC.mkDerivation {
  pname = "stroopy-windows";
  version = (lib.importTOML ../Cargo.toml).workspace.package.version;
  src = lib.fileset.toSource { root = ../.; fileset = ../window; };

  nativeBuildInputs = [ clang patchelf pkg-config wayland-scanner ];
  buildInputs = [ wayland wayland-protocols libxkbcommon libxcb harfbuzz fontconfig freetype ];

  buildPhase = ''
    runHook preBuild
    export HOME="$TMPDIR"
    mkdir toolchain
    tar xf ${blood} -C toolchain
    export BLOOD="$PWD/toolchain/blood"
    patchelf --set-interpreter ${stdenv.cc.bintools.dynamicLinker} "$BLOOD"

    # Populate build.sh's cache so it never invokes git or curl.
    mkdir -p target/window/ws/pkg
    cp -r ${ui}/pkg/{abi,color,gpu,motion,verify,ui} target/window/ws/pkg/
    chmod -R u+w target/window/ws/pkg
    substituteInPlace window/build.sh \
      --replace-fail '$work/wgpu/lib' '${wgpu}/lib' \
      --replace-fail '$work/wgpu/include' '${lib.getDev wgpu}/include'
    export NIX_CFLAGS_COMPILE="$NIX_CFLAGS_COMPILE $(pkg-config --cflags freetype2 harfbuzz)"
    sh window/build.sh
    runHook postBuild
  '';

  installPhase = ''
    runHook preInstall
    install -Dm755 target/release/stroopy-* -t "$out/bin"
    # The settings window looks for them next to itself.
    install -Dm644 target/release/Onest-*.ttf target/release/logo.rgba -t "$out/bin"
    runHook postInstall
  '';
}
