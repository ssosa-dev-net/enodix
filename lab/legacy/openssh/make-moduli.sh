#!/bin/sh
# Prints one /etc/ssh/moduli line for a freshly generated safe prime of the
# given size in bits (generator 2). The `size` field of a moduli line is the
# bit length minus one; type 2 is "safe", tests 6 is "sieve + Miller-Rabin".
set -e
bits="$1"
hex=$(/opt/openssl/bin/openssl dhparam -2 -text -noout "$bits" 2>/dev/null \
  | awk '/prime:/ { on = 1; next } /generator:/ { on = 0 } on { print }' \
  | tr -d ' :\n' | sed 's/^00//')
printf '20200101000000 2 6 100 %s 2 %s\n' "$((bits - 1))" "$hex"
