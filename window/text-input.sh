#!/bin/sh
# Blood enables Wayland input methods when it finds these optional bindings.
set -eu
xml="$(pkg-config --variable=pkgdatadir wayland-protocols)/unstable/text-input/text-input-unstable-v3.xml"
out="$1/pkg/ui/linux/third_party/text-input-unstable-v3"
wayland-scanner client-header "$xml" "$out-client-protocol.h"
wayland-scanner private-code "$xml" "$out-protocol.c"
# Blood offers its text box once, on focus, but Custard only listens for one while
# you talk. It also drops anything over 1 KB, and Custard sends up to 3 KB at once.
grep -q ti_entered "$1/pkg/ui/linux/shell_linux.h" || patch -s -d "$1" -p1 < "$(dirname "$0")/text-input.patch"
