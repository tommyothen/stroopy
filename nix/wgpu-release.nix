{ stdenv, fetchurl, unzip, vulkan-loader, lib }:

stdenv.mkDerivation {
  pname = "wgpu-native";
  version = "29.0.1.1";
  src = fetchurl {
    url = "https://github.com/gfx-rs/wgpu-native/releases/download/v29.0.1.1/wgpu-linux-x86_64-release.zip";
    hash = "sha256-laTZDAcQBamNA+qzSL6qawfhbrANHc25+DSPdeuX7Fo=";
  };
  nativeBuildInputs = [ unzip ];
  sourceRoot = ".";
  installPhase = ''
    mkdir -p "$out"
    cp -r include "$out"/include
    install -Dm755 lib/libwgpu_native.so -t "$out/lib"
  '';
  postFixup = ''
    patchelf --set-rpath "${lib.makeLibraryPath [ vulkan-loader stdenv.cc.cc ]}" "$out/lib/libwgpu_native.so"
  '';
}
