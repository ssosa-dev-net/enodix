#!/bin/sh
# Starts the node's sshd limited to the one legacy set ENODIX_LEGACY_SET
# names, with host keys of this container's own, and the login `enodix`
# with the password in ENODIX_LAB_PASSWORD (as the FRR node does).
#
#   group1       diffie-hellman-group1-sha1, 3des-cbc, hmac-sha1, ssh-rsa
#   gex1024      diffie-hellman-group-exchange-sha1, 1024-bit moduli only
#   gex2048      diffie-hellman-group-exchange-sha1, 2048-bit moduli only
#   dss          ssh-dss host key
#   aes128-cbc   aes128-cbc only
#   md5          hmac-md5 only (no supported MAC: the switch cannot help)
#
# Whatever the set does not name stays modern, so a refusal is about that
# set and nothing else.
set -e
if [ -z "$ENODIX_LAB_PASSWORD" ]; then
  echo "enodix-legacy: ENODIX_LAB_PASSWORD is not set" >&2
  exit 1
fi
echo "enodix:$ENODIX_LAB_PASSWORD" | chpasswd

keys=/opt/openssh/bin/ssh-keygen
for type in rsa dsa ed25519; do
  [ -f /etc/ssh/ssh_host_${type}_key ] ||
    $keys -q -t $type -N '' -f /etc/ssh/ssh_host_${type}_key
done

kex="curve25519-sha256@libssh.org,ecdh-sha2-nistp256"
hostkey_file=ed25519
hostkey=ssh-ed25519
cipher=aes256-ctr
mac=hmac-sha2-256

case "$ENODIX_LEGACY_SET" in
  group1)
    kex=diffie-hellman-group1-sha1
    hostkey_file=rsa
    hostkey=ssh-rsa
    cipher=3des-cbc
    mac=hmac-sha1
    ;;
  gex1024 | gex2048)
    kex=diffie-hellman-group-exchange-sha1
    cp /opt/moduli.${ENODIX_LEGACY_SET#gex} /etc/ssh/moduli
    ;;
  dss)
    hostkey_file=dsa
    hostkey=ssh-dss
    ;;
  aes128-cbc)
    cipher=aes128-cbc
    ;;
  md5)
    mac=hmac-md5
    ;;
  *)
    echo "enodix-legacy: ENODIX_LEGACY_SET must be group1, gex1024, gex2048, dss, aes128-cbc or md5" >&2
    exit 1
    ;;
esac

cat > /etc/ssh/sshd_config <<EOF
Port 22
HostKey /etc/ssh/ssh_host_${hostkey_file}_key
HostKeyAlgorithms ${hostkey}
KexAlgorithms ${kex}
Ciphers ${cipher}
MACs ${mac}
PasswordAuthentication yes
PermitRootLogin no
UsePAM no
UseDNS no
PrintMotd no
EOF

exec /opt/openssh/sbin/sshd -D -e -f /etc/ssh/sshd_config
