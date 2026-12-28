#!/bin/sh
# run.sh NAME : runs NAME.jsh with the ES-bundled jshell, writes NAME.out.txt (LF)
J=/g/Proj/CellZorg/sources/es-dist/elasticsearch-9.6.0/jdk/bin/jshell.exe
"$J" -q --execution local -J-Xmx3g "$1.jsh" 2>&1 | tr -d '\r' > "$1.out.txt"
