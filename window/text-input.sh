#!/bin/sh
# Blood enables Wayland input methods when it finds these optional bindings.
set -eu
xml="$(pkg-config --variable=pkgdatadir wayland-protocols)/unstable/text-input/text-input-unstable-v3.xml"
out="$1/pkg/ui/linux/third_party/text-input-unstable-v3"
wayland-scanner client-header "$xml" "$out-client-protocol.h"
wayland-scanner private-code "$xml" "$out-protocol.c"
