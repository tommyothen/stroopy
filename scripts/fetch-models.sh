#!/usr/bin/env bash
# Downloads Murmur model weights into $XDG_DATA_HOME/murmur/models/.
set -euo pipefail

DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/murmur/models"
FETCH_SPLIT="${MURMUR_FETCH_SPLIT:-0}"

usage() {
    cat <<'EOF'
Usage: scripts/fetch-models.sh [options]

Options:
  --split           Also fetch Whisper/Qwen/OCR fallback models.
  --data-dir DIR    Download into DIR instead of $XDG_DATA_HOME/murmur/models.
  -h, --help        Show this help.

Environment overrides:
  MURMUR_GEMMA4_REPO
  MURMUR_GEMMA4_MODEL
  MURMUR_GEMMA4_MMPROJ
  MURMUR_FETCH_SPLIT=1
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --split)
            FETCH_SPLIT=1
            shift
            ;;
        --data-dir)
            DATA_DIR="$2"
            shift 2
            ;;
        --data-dir=*)
            DATA_DIR="${1#*=}"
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

mkdir -p "$DATA_DIR"

download() {
    local label="$1"
    local file="$2"
    local url="$3"

    if [[ -f "$DATA_DIR/$file" ]]; then
        echo "  ✓ $file (already exists)"
        return
    fi

    echo "→ $label..."
    curl -L --fail --progress-bar -o "$DATA_DIR/$file" "$url"
    echo "  ✓ $file"
}

echo "Downloading models to $DATA_DIR"
echo ""

# Default path: one llama.cpp MTMD Gemma 4 model handles audio + window screenshot.
# The official Google collection hosts source weights; Murmur needs a GGUF plus
# matching mmproj for llama.cpp. Override these names to point at another GGUF repo.
GEMMA_REPO="${MURMUR_GEMMA4_REPO:-mradermacher/gemma-4-E4B-it-GGUF}"
GEMMA_BASE="https://huggingface.co/$GEMMA_REPO/resolve/main"
GEMMA_MODEL="${MURMUR_GEMMA4_MODEL:-gemma-4-E4B-it.Q4_K_M.gguf}"
GEMMA_MMPROJ="${MURMUR_GEMMA4_MMPROJ:-gemma-4-E4B-it.mmproj-Q8_0.gguf}"

download "Gemma 4 E4B GGUF ($GEMMA_REPO)" "$GEMMA_MODEL" "$GEMMA_BASE/$GEMMA_MODEL"
download "Gemma 4 E4B mmproj ($GEMMA_REPO)" "$GEMMA_MMPROJ" "$GEMMA_BASE/$GEMMA_MMPROJ"

if [[ "$FETCH_SPLIT" == "1" ]]; then
    echo ""
    echo "Fetching split-pipeline fallback models..."

    WHISPER_MODEL="ggml-large-v3-turbo.bin"
    WHISPER_URL="https://huggingface.co/ggerganov/whisper.cpp/resolve/main/$WHISPER_MODEL"
    download "Whisper Large v3 Turbo" "$WHISPER_MODEL" "$WHISPER_URL"

    WHISPER_BASE_MODEL="ggml-base.en.bin"
    WHISPER_BASE_URL="https://huggingface.co/ggerganov/whisper.cpp/resolve/main/$WHISPER_BASE_MODEL"
    download "Whisper Base English" "$WHISPER_BASE_MODEL" "$WHISPER_BASE_URL"

    # Qwen 2.5 7B Q4_K_M is shipped as two shards on HF. llama.cpp auto-discovers
    # shard 2 when handed shard 1, so the split profile points at the first file.
    QWEN_BASE="https://huggingface.co/Qwen/Qwen2.5-7B-Instruct-GGUF/resolve/main"
    QWEN_SHARD_1="qwen2.5-7b-instruct-q4_k_m-00001-of-00002.gguf"
    QWEN_SHARD_2="qwen2.5-7b-instruct-q4_k_m-00002-of-00002.gguf"
    download "Qwen 2.5 7B Instruct Q4_K_M shard 1" "$QWEN_SHARD_1" "$QWEN_BASE/$QWEN_SHARD_1"
    download "Qwen 2.5 7B Instruct Q4_K_M shard 2" "$QWEN_SHARD_2" "$QWEN_BASE/$QWEN_SHARD_2"

    QWEN_TINY_BASE="https://huggingface.co/Qwen/Qwen2.5-0.5B-Instruct-GGUF/resolve/main"
    QWEN_TINY="qwen2.5-0.5b-instruct-q4_k_m.gguf"
    download "Qwen 2.5 0.5B Instruct Q4_K_M" "$QWEN_TINY" "$QWEN_TINY_BASE/$QWEN_TINY"

    # OCR is optional on Wayland because capture/recognition quality varies by
    # compositor and target app. Split fallback profiles use it when available.
    OCRS_BASE="https://ocrs-models.s3-accelerate.amazonaws.com"
    download "ocrs text detection model" "text-detection.rten" "$OCRS_BASE/text-detection.rten"
    download "ocrs text recognition model" "text-recognition.rten" "$OCRS_BASE/text-recognition.rten"
else
    echo ""
    echo "Split Whisper/Qwen/OCR models were skipped."
    echo "Run with --split to fetch the weaker-machine fallback pipeline."
fi

echo ""
echo "Done. Run 'murmurctl models list' to verify."
