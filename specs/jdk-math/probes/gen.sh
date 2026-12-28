#!/bin/sh
# gen.sh NAME : NAME.exprs (one Java expression per line; '#' lines are headings)
#               -> NAME.jsh (prelude + one p(...) call per expression)
n="$1"
{
  cat prelude.jsh
  awk '
    /^[[:space:]]*$/ { next }
    /^#/ { s=$0; gsub(/\\/,"\\\\",s); gsub(/"/,"\\\"",s); print "h(\"" s "\");"; next }
    { s=$0; gsub(/\\/,"\\\\",s); gsub(/"/,"\\\"",s); print "p(\"" s "\", () -> " $0 ");" }
  ' "$n.exprs"
  echo "/exit"
} > "$n.jsh"
