#!/bin/sh
# run.sh NAME [jshell options] : runs NAME.jsh with the ES-bundled jshell, writes NAME.out.txt (LF)
J=/g/Proj/CellZorg/sources/es-dist/elasticsearch-9.6.0/jdk/bin/jshell.exe
n="$1"; shift
"$J" -q --execution local "$@" "$n.jsh" 2>&1 | tr -d '\r' > "$n.out.txt"
