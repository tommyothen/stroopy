#!/bin/sh
# Builds the recorder and settings windows into target/release.
# Needs blood 0.0.24 (set BLOOD to its path if it isn't on PATH), clang, git and Rust.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
root=$(dirname "$here")
work="$root/target/window"
blood=${BLOOD:-blood}

# The UI package and compiler must match, and the commit is what we tested.
blood_version=0.0.24
blood_commit=41b020de0f8213cccfbd1d538d937ca0eb4b9c1a
wgpu_version=29.0.1.1
wgpu_commit=6aed50955d934ac36049ba8d002034841633ae02

case "$("$blood" --version)" in
  "blood $blood_version"*) ;;
  *) echo "need blood $blood_version, found $("$blood" --version)" >&2; exit 1 ;;
esac
mkdir -p "$work/ws" "$root/target/release"

# The official wgpu reserves about 200 MB of GPU memory for any window, so build
# our own with one setting changed.
if [ ! -d "$work/wgpu/lib" ]; then
  src="$work/wgpu-src"
  rm -rf "$src"
  git clone -q --depth 1 --branch "v$wgpu_version" --recurse-submodules --shallow-submodules \
    -c advice.detachedHead=false https://github.com/gfx-rs/wgpu-native "$src"
  [ "$(git -C "$src" rev-parse HEAD)" = "$wgpu_commit" ] || { echo "wgpu-native v$wgpu_version has moved" >&2; exit 1; }
  git -C "$src" apply "$here/wgpu-memory.patch"
  (cd "$src" && CARGO_TARGET_DIR="$src/target" cargo build --release)
  mkdir -p "$work/wgpu/include/webgpu" "$work/wgpu/lib"
  cp "$src/ffi/webgpu-headers/webgpu.h" "$src/ffi/wgpu.h" "$work/wgpu/include/webgpu/"
  cp "$src/target/release/libwgpu_native.so" "$work/wgpu/lib/"
fi

if [ ! -d "$work/ws/pkg" ]; then
  rm -rf "$work/src"
  git clone -q --depth 1 --branch "v$blood_version" --filter=blob:none --sparse \
    -c advice.detachedHead=false https://github.com/anomalyco/blood "$work/src"
  [ "$(git -C "$work/src" rev-parse HEAD)" = "$blood_commit" ] || { echo "blood v$blood_version has moved" >&2; exit 1; }
  git -C "$work/src" sparse-checkout set pkg/ui pkg/abi pkg/color pkg/gpu pkg/motion pkg/verify
  mv "$work/src/pkg" "$work/ws/pkg"
fi

# Blood only builds files inside its workspace, so copy ours in.
rm -rf "$work/ws/window"
mkdir "$work/ws/window"
cp "$here"/*.blood "$here"/*.c "$work/ws/window/"
cp "$here"/Onest-*.ttf "$here"/OFL.txt "$here"/logo.rgba "$root/target/release/"
cat > "$work/ws/workspace.blood" <<'END'
Workspace { members: ["window", "pkg/abi", "pkg/color", "pkg/gpu", "pkg/motion", "pkg/verify", "pkg/ui", "pkg/ui/authority", "pkg/ui/doc", "pkg/ui/handoff", "pkg/ui/render_plan", "pkg/ui/tokens"] }
END
cat > "$work/cc" <<END
#!/bin/sh
exec clang -DUI_LINUX_HAS_WGPU=1 -I"$work/wgpu/include" -L"$work/wgpu/lib" -Wl,-rpath,"$work/wgpu/lib" "\$@"
END
chmod +x "$work/cc"
cd "$work/ws"
export BLOOD_CC="$work/cc"
"$blood" build window.main -o "$root/target/release/stroopy-window"
trap 'rm -f pkg/ui/linux/third_party/text-input-unstable-v3-client-protocol.h pkg/ui/linux/third_party/text-input-unstable-v3-protocol.c' EXIT
sh "$here/text-input.sh" "$work/ws"
"$blood" build window.settings.main -o "$root/target/release/stroopy-settings"
