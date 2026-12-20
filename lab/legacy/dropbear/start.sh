#!/bin/sh
# Starts the Dropbear build for the legacy set ENODIX_LEGACY_SET names
# (group1, dss or aes128-cbc: see the localoptions.h-* files), with a host
# key of this container's own, and the login `enodix` with the password in
# ENODIX_LAB_PASSWORD (as the FRR node does).
set -e
if [ -z "$ENODIX_LAB_PASSWORD" ]; then
  echo "enodix-legacy: ENODIX_LAB_PASSWORD is not set" >&2
  exit 1
fi
echo "enodix:$ENODIX_LAB_PASSWORD" | chpasswd

case "$ENODIX_LEGACY_SET" in
  group1) type=rsa ;;
  dss) type=dss ;;
  aes128-cbc) type=ed25519 ;;
  *)
    echo "enodix-legacy: ENODIX_LEGACY_SET must be group1, dss or aes128-cbc" >&2
    exit 1
    ;;
esac

dir=/opt/dropbear/$ENODIX_LEGACY_SET
key=/etc/dropbear/host_key
[ -f "$key" ] || "$dir/dropbearkey" -t "$type" -f "$key" > /dev/null

# -F stays in the foreground, -E logs to stderr, -w refuses root.
exec "$dir/dropbear" -F -E -w -p 22 -r "$key"
