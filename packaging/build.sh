#!/bin/bash
# Builds stroopy-x86_64-linux.tar.gz and its checksum: packaging/build.sh [folder]
# They land in packaging/out unless you name another folder.
#
# Only needs Docker. It runs itself again inside Debian 12, so your machine and CI
# build the same thing, and it works on anything with glibc 2.36 or newer.
# Never touches target/. The next build is quicker thanks to the stroopy-release
# volume; run `docker volume rm stroopy-release` to start clean.
set -euo pipefail

image=debian:12@sha256:b67460dbc208490b4a9bc304fbf64bdbba683ac535343686e2fe5639eeffd9e6

# The versions nix/ builds with. Change them together: flake.lock picks Rust,
# llama.cpp and the Vulkan headers, nix/windows.nix picks Blood.
rust_version=1.100.1
llama_version=1.2.0
llama_commit=7b923e60af99239b876f33c192b736623ab573cf
llama_build=13368
vulkan_headers_version=1.4.363
vulkan_headers_commit=6802bb4733b63ed5efd3adb308a6c885ef180ea1
blood_version=0.0.24
blood_sha256=e17a873659d8efbc8b772a50fdfda5d4caa34918f03d69b7bbc519028aceda94
rustup_version=1.29.4
rustup_sha256=dd881cd289f588cae10e098b675fe77e2dc66cba7246a2ef2381f33a0f363c13

name=stroopy-x86_64-linux.tar.gz

if [[ ${1-} != --in-container ]]; then
  root=$(cd "$(dirname "$0")/.." && pwd)
  out=${1:-$root/packaging/out}
  mkdir -p "$out"
  exec docker run --rm --init \
    -v "$root:/checkout:ro" -v "$(cd "$out" && pwd):/out" -v stroopy-release:/work \
    -e OWNER="$(id -u):$(id -g)" \
    "$image" bash /checkout/packaging/build.sh --in-container
fi

export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
apt-get install -y -qq --no-install-recommends \
  build-essential ca-certificates clang-19 cmake curl git libclang-19-dev lld-19 ninja-build patch patchelf pkg-config \
  libfontconfig-dev libfreetype-dev libharfbuzz-dev libvulkan-dev libwayland-dev libxcb-randr0-dev \
  libxcb1-dev libxkbcommon-dev wayland-protocols >/dev/null
# Blood needs Clang 16 or newer, and Debian's plain `clang` is 14.
export PATH=/usr/lib/llvm-19/bin:$PATH

# fetch <url> <sha256> <file>
fetch() {
  [[ -e $3 ]] || curl -fsSL "$1" -o "$3"
  echo "$2  $3" | sha256sum --check --quiet
}

# clone <repository> <tag> <commit> <folder>
clone() {
  [[ -d $4 ]] || git clone -q --depth 1 --branch "$2" -c advice.detachedHead=false "$1" "$4"
  [[ $(git -C "$4" rev-parse HEAD) == "$3" ]] || { echo "$1 $2 has moved" >&2; exit 1; }
}

echo "== Toolchains"
mkdir -p /work/downloads
export RUSTUP_HOME=/work/rustup CARGO_HOME=/work/cargo PATH=/work/cargo/bin:$PATH
rustup_init=/work/downloads/rustup-init-$rustup_version
fetch "https://static.rust-lang.org/rustup/archive/$rustup_version/x86_64-unknown-linux-gnu/rustup-init" \
  "$rustup_sha256" "$rustup_init"
chmod +x "$rustup_init"
"$rustup_init" -y -q --no-modify-path --profile minimal --default-toolchain "$rust_version"
# wgpu-native names an older Rust of its own. Nix doesn't use that one either.
export RUSTUP_TOOLCHAIN=$rust_version

blood=/work/blood-$blood_version
fetch "https://github.com/anomalyco/blood/releases/download/v$blood_version/blood-$blood_version-linux-x86_64.tar.gz" \
  "$blood_sha256" "/work/downloads/blood-$blood_version.tar.gz"
mkdir -p "$blood"
tar -xf "/work/downloads/blood-$blood_version.tar.gz" -C "$blood"

echo "== llama.cpp"
llama=/work/llama-$llama_version
headers=/work/vulkan-headers-$vulkan_headers_version
clone https://github.com/ggml-org/llama.cpp "v$llama_version" "$llama_commit" "$llama"
# Debian's are too old for the shaders that newer cards can run.
clone https://github.com/KhronosGroup/Vulkan-Headers "v$vulkan_headers_version" "$vulkan_headers_commit" "$headers"
# The backends load at runtime, so it picks the best one for the CPU and still
# starts without Vulkan. No OpenMP or OpenSSL, so there is less to install.
cmake -S "$llama" -B "$llama/build" -G Ninja -DCMAKE_BUILD_TYPE=Release \
  -DVulkan_INCLUDE_DIR="$headers/include" \
  -DCMAKE_INSTALL_RPATH='$ORIGIN' -DCMAKE_BUILD_WITH_INSTALL_RPATH=ON \
  -DGGML_NATIVE=OFF -DGGML_BACKEND_DL=ON -DGGML_CPU_ALL_VARIANTS=ON -DGGML_VULKAN=ON -DGGML_OPENMP=OFF \
  -DLLAMA_OPENSSL=OFF -DLLAMA_BUILD_IS_DEV=OFF -DLLAMA_BUILD_APP=OFF -DLLAMA_BUILD_EXAMPLES=OFF \
  -DLLAMA_BUILD_TESTS=OFF -DLLAMA_USE_PREBUILT_UI=OFF \
  -DLLAMA_BUILD_NUMBER="$llama_build" -DLLAMA_BUILD_COMMIT="${llama_commit:0:7}"
cmake --build "$llama/build" --target llama-server

echo "== Stroopy"
# Work on a copy, as window/build.sh writes next to its sources.
src=/work/src
mkdir -p "$src"
rm -rf "${src:?}"/{assets,crates,window}
cp -r /checkout/{Cargo.toml,Cargo.lock,LICENSE,THIRD-PARTY-NOTICES,assets,crates,window} "$src/"
packaging=/checkout/packaging
cd "$src"
C_INCLUDE_PATH=$llama/include:$llama/ggml/include:$llama/tools/mtmd LIBRARY_PATH=$llama/build/bin \
  cargo build --release --locked
BLOOD=$blood/blood sh window/build.sh

echo "== Packing"
stage=/work/stage
rm -rf "${stage:?}"
lib=$stage/lib/stroopy
share=$stage/share
mkdir -p "$lib" "$stage/bin"
for program in stroopy stroopyd; do install -m755 "$packaging/launcher.sh" "$stage/bin/$program"; done
install -m755 target/release/stroopy{,d,-bonk,-screen,-window,-settings} "$llama/build/bin/llama-server" "$lib/"
install -m755 target/window/wgpu/lib/libwgpu_native.so "$lib/"
# The one library the windows need that a desktop may not have.
install -m755 /usr/lib/x86_64-linux-gnu/libxcb-randr.so.0 "$lib/"
find "$llama/build/bin" -maxdepth 1 -type f -name '*.so*' | while read -r file; do
  soname=$(patchelf --print-soname "$file")
  # llama.cpp looks for its backends by their plain names.
  case $soname in libggml-cpu* | libggml-vulkan*) soname=${soname%%.so*}.so ;; esac
  install -m755 "$file" "$lib/$soname"
done
strip --strip-unneeded "$lib"/*
for file in "$lib"/{stroopy-{bonk,window,settings},libwgpu_native.so}; do
  patchelf --set-rpath '$ORIGIN' "$file"
done
# The settings window looks for these next to itself.
install -m644 window/{Onest-Medium.ttf,Onest-Regular.ttf,logo.rgba} "$lib/"

install -Dm644 "$packaging/stroopy.desktop" -t "$share/applications"
install -Dm644 "$packaging/stroopyd.service" -t "$share/systemd/user"
install -Dm644 assets/logo.svg "$share/icons/hicolor/scalable/apps/stroopy.svg"

licences=$share/licenses/stroopy
install -Dm644 LICENSE THIRD-PARTY-NOTICES -t "$licences"
install -Dm644 "$blood"/{LICENSE,THIRD-PARTY-NOTICES.md,UNICODE-LICENSE.txt} -t "$licences/blood"
install -Dm644 "$(rustc --print sysroot)"/share/doc/rust/{COPYRIGHT-library.html,licenses/*} -t "$licences/rust"
install -Dm644 /usr/share/doc/libxcb-randr0/copyright "$licences/libxcb/copyright"
# The windows have Wayland protocol code compiled in, each with its notice at the top.
mkdir -p "$licences/wayland"
for file in target/window/ws/pkg/ui/linux/{protocols,third_party}/*-protocol.c; do
  protocol=$(basename "$file" -protocol.c)
  sed -n '/^\/\*$/,/^ \*\/$/p' "$file" >"$licences/wayland/$protocol"
  grep -q Permission "$licences/wayland/$protocol"
done
install -m644 /usr/share/doc/wayland-protocols/copyright "$licences/wayland/wayland-protocols"
install -Dm644 "$llama/LICENSE" "$llama"/licenses/* -t "$licences/llama.cpp"
for part in cpp-httplib wuffs hash/rotate-bits hash/sha256 hash/xxhash; do
  install -Dm644 "$llama/vendor/$part"/LICENSE* -t "$licences/llama.cpp/${part##*/}"
done
# This one keeps its licence at the top of the source.
mkdir -p "$licences/llama.cpp/llamafile"
sed -n '/^\/\/ Copyright/,/SOFTWARE\.$/p' "$llama/ggml/src/ggml-cpu/llamafile/sgemm.cpp" \
  >"$licences/llama.cpp/llamafile/LICENSE"
grep -q "Permission is hereby granted" "$licences/llama.cpp/llamafile/LICENSE"
install -Dm644 "$headers/LICENSE.md" "$headers"/LICENSES/* -t "$licences/vulkan-headers"

# The crates inside libwgpu_native.so.
wgpu=target/window/wgpu-src
install -Dm644 "$wgpu"/LICENSE.* -t "$licences/wgpu-native"
(cd "$wgpu" && cargo tree --locked -e normal --target x86_64-unknown-linux-gnu --prefix none --no-dedupe --format '{p}|{l}|{r}') |
  sort -u | while IFS='|' read -r crate licence repository; do
  [[ -z $crate || $crate == wgpu-native* ]] && continue
  crate=${crate/ v/-}
  crate=${crate%% *}
  mapfile -t files < <(find "$CARGO_HOME"/registry/src/*/"$crate" -maxdepth 1 -type f \
    -iregex '.*/\(licen[cs]e\|copying\|notice\|unlicense\|copyright\)[^/]*')
  if ((${#files[@]})); then
    install -Dm644 "${files[@]}" -t "$licences/wgpu-native/$crate"
  else
    echo "$crate has no licence file of its own. It is used under $licence. $repository" >>"$licences/wgpu-native/OTHERS"
  fi
done

echo "== Checking"
# Anything outside this list would be one more thing for people to install.
host=" ld-linux-x86-64.so.2 libc.so.6 libdl.so.2 libgcc_s.so.1 libm.so.6 libpthread.so.0 libstdc++.so.6 \
libfontconfig.so.1 libfreetype.so.6 libharfbuzz.so.0 libvulkan.so.1 libwayland-client.so.0 libxcb.so.1 libxkbcommon.so.0 "
for file in "$lib"/*; do
  [[ -x $file ]] || continue
  for needed in $(patchelf --print-needed "$file"); do
    [[ -e $lib/$needed || $host == *" $needed "* ]] ||
      { echo "${file##*/} needs $needed, which isn't bundled or expected on a desktop" >&2; exit 1; }
  done
done
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml)
home=$(mktemp -d)
[[ $(HOME=$home "$stage/bin/stroopy" --version) == "stroopy $version" ]]
HOME=$home "$stage/bin/stroopy" config >/dev/null
"$lib/llama-server" --version

# Files only: folder entries would change the permissions of the ones in ~/.local.
cd "$stage"
find bin lib share -type f | LC_ALL=C sort |
  tar -cf - --owner=0 --group=0 --numeric-owner --mtime=@0 -T - | gzip -9n >"/out/$name"
cd /out
sha256sum "$name" >"$name.sha256"
chown "$OWNER" "$name" "$name.sha256"
ls -lh "$name"
