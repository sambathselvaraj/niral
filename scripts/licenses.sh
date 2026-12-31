#!/bin/sh
# Prints the licenses of the crates in the server. Run it where Cargo has downloaded them.
set -eu
echo "# Licenses of the crates in the Niral server"
cargo tree --locked -p reporter-server -e normal --prefix none --format '{p}|{l}' |
  sed -e 's/ (\*)$//' -e 's/ (proc-macro)|/|/' | grep -v ' (/' | sort -u |
  while IFS='|' read -r crate license; do
    name=${crate% v*}
    version=${crate##* v}
    printf '\n## %s %s\n\n%s. Source: https://crates.io/crates/%s/%s\n' "$name" "$version" "$license" "$name" "$version"
    find "${CARGO_HOME:-$HOME/.cargo}"/registry/src/*/"$name-$version" -maxdepth 1 -type f \
      \( -iname 'licen[sc]e*' -o -iname 'copying*' -o -iname 'notice*' -o -iname 'unlicense*' \) | sort |
      while read -r file; do
        printf '\n'
        cat "$file"
      done
  done
