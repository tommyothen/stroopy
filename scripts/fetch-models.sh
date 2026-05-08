#!/usr/bin/env bash
# Downloads the default Murmur model weights into $XDG_DATA_HOME/murmur/models/
set -euo pipefail

DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/murmur/models"
mkdir -p "$DATA_DIR"

WHISPER_MODEL="ggml-large-v3-turbo.bin"
WHISPER_URL="https://huggingface.co/ggerganov/whisper.cpp/resolve/main/$WHISPER_MODEL"

QWEN_MODEL="qwen2.5-7b-instruct-q4_k_m.gguf"
QWEN_URL="https://huggingface.co/Qwen/Qwen2.5-7B-Instruct-GGUF/resolve/main/$QWEN_MODEL"

echo "Downloading models to $DATA_DIR"
echo ""

if [[ ! -f "$DATA_DIR/$WHISPER_MODEL" ]]; then
    echo "→ Whisper Large v3 Turbo (~800MB)..."
    curl -L --progress-bar -o "$DATA_DIR/$WHISPER_MODEL" "$WHISPER_URL"
    echo "  ✓ $WHISPER_MODEL"
else
    echo "  ✓ $WHISPER_MODEL (already exists)"
fi

if [[ ! -f "$DATA_DIR/$QWEN_MODEL" ]]; then
    echo "→ Qwen 2.5 7B Instruct Q4_K_M (~4.5GB)..."
    curl -L --progress-bar -o "$DATA_DIR/$QWEN_MODEL" "$QWEN_URL"
    echo "  ✓ $QWEN_MODEL"
else
    echo "  ✓ $QWEN_MODEL (already exists)"
fi

echo ""
echo "Done. Run 'murmurctl models list' to verify."
