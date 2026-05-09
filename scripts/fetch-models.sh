#!/usr/bin/env bash
# Downloads the default Murmur model weights into $XDG_DATA_HOME/murmur/models/
set -euo pipefail

DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/murmur/models"
mkdir -p "$DATA_DIR"

WHISPER_MODEL="ggml-large-v3-turbo.bin"
WHISPER_URL="https://huggingface.co/ggerganov/whisper.cpp/resolve/main/$WHISPER_MODEL"

# Qwen 2.5 7B Q4_K_M is shipped as two shards on HF. llama.cpp auto-discovers
# shard 2 when handed shard 1, so we point Murmur at the first file.
QWEN_BASE="https://huggingface.co/Qwen/Qwen2.5-7B-Instruct-GGUF/resolve/main"
QWEN_SHARD_1="qwen2.5-7b-instruct-q4_k_m-00001-of-00002.gguf"
QWEN_SHARD_2="qwen2.5-7b-instruct-q4_k_m-00002-of-00002.gguf"

echo "Downloading models to $DATA_DIR"
echo ""

if [[ ! -f "$DATA_DIR/$WHISPER_MODEL" ]]; then
    echo "→ Whisper Large v3 Turbo (~800MB)..."
    curl -L --progress-bar -o "$DATA_DIR/$WHISPER_MODEL" "$WHISPER_URL"
    echo "  ✓ $WHISPER_MODEL"
else
    echo "  ✓ $WHISPER_MODEL (already exists)"
fi

for SHARD in "$QWEN_SHARD_1" "$QWEN_SHARD_2"; do
    if [[ ! -f "$DATA_DIR/$SHARD" ]]; then
        echo "→ Qwen 2.5 7B Instruct Q4_K_M ($SHARD)..."
        curl -L --progress-bar -o "$DATA_DIR/$SHARD" "$QWEN_BASE/$SHARD"
        echo "  ✓ $SHARD"
    else
        echo "  ✓ $SHARD (already exists)"
    fi
done

echo ""
echo "Done. Run 'murmurctl models list' to verify."
