#!/bin/sh
# Sets the password of `enodixtac` from ENODIX_LAB_PASSWORD, gives it the
# lab's test secret (ENODIX_LAB_OTP_SECRET, default the one the suite's lab
# file assumes), then runs tac_plus-ng as root (pammavis needs PAM's
# privileges).
set -e
if [ -z "$ENODIX_LAB_PASSWORD" ]; then
  echo "enodix-tacacs: ENODIX_LAB_PASSWORD is not set" >&2
  exit 1
fi
secret="${ENODIX_LAB_OTP_SECRET:-ENODIXLABTESTSEC}"

echo "enodixtac:$ENODIX_LAB_PASSWORD" | chpasswd

home=/home/enodixtac
cat > "$home/.google_authenticator" <<EOF2
$secret
" WINDOW_SIZE 3
" TOTP_AUTH
EOF2
chown enodixtac:enodixtac "$home/.google_authenticator"
chmod 400 "$home/.google_authenticator"

exec /usr/local/sbin/tac_plus-ng /etc/tac_plus-ng.cfg
