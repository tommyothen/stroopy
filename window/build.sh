#!/bin/sh
# Builds the recorder window into target/release/murmur-window.
# Needs blood 0.0.24 (set BLOOD to its path if it isn't on PATH), clang, git and unzip.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
root=$(dirname "$here")
work="$root/target/window"
blood=${BLOOD:-blood}

# The UI package and compiler must match, and the commit is what we tested.
blood_version=0.0.24
blood_commit=41b020de0f8213cccfbd1d538d937ca0eb4b9c1a
wgpu_url=https://github.com/gfx-rs/wgpu-native/releases/download/v29.0.1.1/wgpu-linux-x86_64-release.zip
wgpu_sha256=95a4d90c071005a98d03eab348beaa6b07e16eb00d1dcdb9f8348f75eb97ec5a

case "$("$blood" --version)" in
  "blood $blood_version"*) ;;
  *) echo "need blood $blood_version, found $("$blood" --version)" >&2; exit 1 ;;
esac
mkdir -p "$work/ws" "$root/target/release"

if [ ! -d "$work/wgpu/lib" ]; then
  curl -fsSL -o "$work/wgpu.zip" "$wgpu_url"
  echo "$wgpu_sha256  $work/wgpu.zip" | sha256sum -c --quiet
  unzip -qo "$work/wgpu.zip" -d "$work/wgpu"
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
cp "$here"/*.blood "$work/ws/window/"
cat > "$work/ws/workspace.blood" <<'END'
Workspace { members: ["window", "pkg/abi", "pkg/color", "pkg/gpu", "pkg/motion", "pkg/verify", "pkg/ui", "pkg/ui/authority", "pkg/ui/doc", "pkg/ui/handoff", "pkg/ui/render_plan", "pkg/ui/tokens"] }
END
cat > "$work/cc" <<END
#!/bin/sh
exec clang -DUI_LINUX_HAS_WGPU=1 -I"$work/wgpu/include" -L"$work/wgpu/lib" -Wl,-rpath,"$work/wgpu/lib" "\$@"
END
chmod +x "$work/cc"
cd "$work/ws"
BLOOD_CC="$work/cc" "$blood" build window.main -o "$root/target/release/murmur-window"
