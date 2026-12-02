#!/bin/sh
# Sets the accounts' passwords from ENODIX_LAB_PASSWORD, gives `otp` the
# test secret of the lab (ENODIX_LAB_OTP_SECRET, default the one the
# suite's lab file assumes), expires `expired`'s password, then runs sshd.
set -e
if [ -z "$ENODIX_LAB_PASSWORD" ]; then
  echo "enodix-pam: ENODIX_LAB_PASSWORD is not set" >&2
  exit 1
fi
secret="${ENODIX_LAB_OTP_SECRET:-ENODIXLABTESTSEC}"

echo "otp:$ENODIX_LAB_PASSWORD" | chpasswd
echo "expired:$ENODIX_LAB_PASSWORD" | chpasswd
# The password is right and has expired: the next login must change it.
chage -d 0 expired

# A TOTP secret, six digits, 30 s steps, any code of the time window
# accepted again (no DISALLOW_REUSE: the suite logs in twice in a step),
# no rate limit of the module's own (the lockout is pam_faillock's).
home=/home/otp
cat > "$home/.google_authenticator" <<EOF2
$secret
" WINDOW_SIZE 3
" TOTP_AUTH
EOF2
chown otp:otp "$home/.google_authenticator"
chmod 400 "$home/.google_authenticator"

ssh-keygen -A
exec /usr/sbin/sshd -D -e
