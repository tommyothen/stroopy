#!/usr/bin/env bash
# Source this before building murmurd to use a CUDA-compatible toolchain.
#
#   source scripts/build-env.sh
#   cargo run -p murmurd --features cuda
#
# CUDA 13.x does not support GCC 16 (the current Arch default).
# We point nvcc at a compatible host compiler via NVCC_PREPEND_FLAGS.

# Pick the newest installed GCC that CUDA supports (try 15 first, fall back to 14).
for v in 15 14 13; do
    if [[ -x "/usr/bin/g++-$v" ]]; then
        export CUDA_HOST_GCC_VERSION="$v"
        export NVCC_PREPEND_FLAGS="-ccbin=/usr/bin/g++-$v"
        break
    fi
done

if [[ -z "${CUDA_HOST_GCC_VERSION:-}" ]]; then
    echo "warning: no compatible host GCC found (need 13/14/15). Install: sudo pacman -S gcc14"
fi

export PATH="/opt/cuda/bin:$PATH"

echo "→ CUDA build env ready"
echo "  PATH includes /opt/cuda/bin"
echo "  build with: cargo build -p murmurd --features cuda"
[[ -n "${NVCC_PREPEND_FLAGS:-}" ]] && echo "  nvcc -ccbin: /usr/bin/g++-$CUDA_HOST_GCC_VERSION"
