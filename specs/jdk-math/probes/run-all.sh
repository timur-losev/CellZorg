#!/bin/sh
# run-all.sh : regenerates the .jsh files from the .exprs files and runs every probe.
# Requires the JDK bundled with the Elasticsearch 9.6.0 distribution (path in run.sh).
# jshell runs with --execution local (no JDI socket).
cd "$(dirname "$0")"
for e in *.exprs; do ./gen.sh "${e%.exprs}"; done
for j in *.jsh; do
  case "$j" in prelude.jsh) continue;; esac
  ./run.sh "${j%.jsh}"
done
