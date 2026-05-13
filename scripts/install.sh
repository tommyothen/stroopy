#!/usr/bin/env bash
# Build and install Murmur into a user-local prefix.
set -euo pipefail

ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
PREFIX="${PREFIX:-$HOME/.local}"
CUDA_MODE="auto"
FORCE=0
FETCH_MODELS=0
SPLIT_MODELS=0
INSTALL_SERVICE=1
PROFILE=""

usage() {
    cat <<'EOF'
Usage: scripts/install.sh [options]

Options:
  --cuda              Build murmurd with CUDA features.
  --no-cuda           Build CPU-only binaries.
  --prefix DIR        Install prefix (default: ~/.local).
  --profile NAME      Force desktop-gemma4, local-split, or chromebook.
  --force             Overwrite existing Murmur config/profile templates.
  --fetch-models      Download the recommended model bundle after install.
  --split-models      Include Whisper/Qwen/OCR fallback models.
  --no-service        Do not write ~/.config/systemd/user/murmurd.service.
  -h, --help          Show this help.

By default the installer auto-enables CUDA when nvidia-smi sees an NVIDIA GPU.
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --cuda)
            CUDA_MODE="on"
            shift
            ;;
        --no-cuda)
            CUDA_MODE="off"
            shift
            ;;
        --prefix)
            PREFIX="$2"
            shift 2
            ;;
        --prefix=*)
            PREFIX="${1#*=}"
            shift
            ;;
        --profile)
            PROFILE="$2"
            shift 2
            ;;
        --profile=*)
            PROFILE="${1#*=}"
            shift
            ;;
        --force)
            FORCE=1
            shift
            ;;
        --fetch-models)
            FETCH_MODELS=1
            shift
            ;;
        --split-models)
            SPLIT_MODELS=1
            shift
            ;;
        --no-service)
            INSTALL_SERVICE=0
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            echo "Unknown option: $1" >&2
            usage >&2
            exit 2
            ;;
    esac
done

case "$PREFIX" in
    /*) ;;
    *) PREFIX="$PWD/$PREFIX" ;;
esac

BIN_DIR="$PREFIX/bin"
SHARE_DIR="$PREFIX/share/murmur"
CONFIG_HOME="${XDG_CONFIG_HOME:-$HOME/.config}"
SERVICE_DIR="$CONFIG_HOME/systemd/user"
SERVICE_FILE="$SERVICE_DIR/murmurd.service"

use_cuda=0
if [[ "$CUDA_MODE" == "on" ]]; then
    use_cuda=1
elif [[ "$CUDA_MODE" == "auto" ]]; then
    if command -v nvidia-smi >/dev/null 2>&1 && nvidia-smi -L >/dev/null 2>&1; then
        use_cuda=1
    fi
fi

echo "Murmur installer"
echo "  source: $ROOT"
echo "  prefix: $PREFIX"
if [[ "$use_cuda" == "1" ]]; then
    echo "  build: CUDA"
    # Sets NVCC_PREPEND_FLAGS on hosts where the newest system GCC is too new
    # for the CUDA toolkit.
    if [[ -f "$ROOT/scripts/build-env.sh" ]]; then
        # shellcheck source=/dev/null
        source "$ROOT/scripts/build-env.sh"
    fi
else
    echo "  build: CPU-only"
fi
echo ""

build_args=(build --release -p murmurd -p murmur-overlay -p murmurctl)
if [[ "$use_cuda" == "1" ]]; then
    build_args+=(--features cuda)
fi

echo "Building release binaries..."
(cd "$ROOT" && cargo "${build_args[@]}")

echo "Installing binaries and helper scripts..."
install -d "$BIN_DIR" "$SHARE_DIR/scripts" "$SHARE_DIR/themes"
install -m 755 "$ROOT/target/release/murmurd" "$BIN_DIR/murmurd"
install -m 755 "$ROOT/target/release/murmur-overlay" "$BIN_DIR/murmur-overlay"
install -m 755 "$ROOT/target/release/murmurctl" "$BIN_DIR/murmurctl"
install -m 755 "$ROOT/scripts/fetch-models.sh" "$SHARE_DIR/scripts/fetch-models.sh"
if [[ -d "$ROOT/themes" ]]; then
    install -m 644 "$ROOT"/themes/*.toml "$SHARE_DIR/themes/" 2>/dev/null || true
fi

echo ""
echo "Writing guided config..."
init_args=(init)
if [[ "$FORCE" == "1" ]]; then
    init_args+=(--force)
fi
if [[ -n "$PROFILE" ]]; then
    init_args+=(--profile "$PROFILE")
fi
if [[ "$FETCH_MODELS" == "1" ]]; then
    init_args+=(--fetch-models)
fi
if [[ "$SPLIT_MODELS" == "1" ]]; then
    init_args+=(--split-models)
fi
"$BIN_DIR/murmurctl" "${init_args[@]}"

if [[ "$INSTALL_SERVICE" == "1" ]]; then
    echo ""
    echo "Writing user service..."
    install -d "$SERVICE_DIR"
    cat > "$SERVICE_FILE" <<EOF
[Unit]
Description=Murmur local voice typing daemon
Documentation=https://github.com/tommyothen/murmur
After=graphical-session.target

[Service]
Type=simple
ExecStart=$BIN_DIR/murmurd
Restart=on-failure
RestartSec=2
Environment=PATH=$BIN_DIR:/usr/local/bin:/usr/bin:/bin
Environment=RUST_LOG=info,murmurd=info,murmur_core=info

[Install]
WantedBy=default.target
EOF
    echo "  wrote $SERVICE_FILE"
fi

echo ""
echo "Install complete."
echo ""
echo "Next steps:"
if [[ "$FETCH_MODELS" != "1" ]]; then
    echo "  Download the model bundle printed by murmurctl init above."
    echo "  Gemma default: $BIN_DIR/murmurctl models fetch"
    echo "  Split fallback: $BIN_DIR/murmurctl models fetch --split"
fi
echo "  $BIN_DIR/murmurctl doctor"
if [[ "$INSTALL_SERVICE" == "1" ]]; then
    if command -v systemctl >/dev/null 2>&1; then
        echo "  systemctl --user daemon-reload"
        echo "  systemctl --user enable --now murmurd"
    else
        echo "  start daemon manually: $BIN_DIR/murmurd"
    fi
else
    echo "  start daemon manually: $BIN_DIR/murmurd"
fi
