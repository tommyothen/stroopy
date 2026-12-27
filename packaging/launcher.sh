#!/bin/sh
# bin/stroopy and bin/stroopyd. Runs the program of the same name from lib/stroopy,
# with that folder first on PATH so it finds its helpers and llama-server.
self=$(readlink -f "$0")
bin=${self%/*}
lib=${bin%/*}/lib/stroopy
export PATH="$lib:$PATH"
exec "$lib/${self##*/}" "$@"
