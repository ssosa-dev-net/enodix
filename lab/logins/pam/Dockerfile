# A Linux node whose SSH logins ask questions, for the containerlab suite's
# login nodes (#85, docs/dev/containerlab.md). One image, three accounts:
#
#   otp      PAM asks the password, then a one-time code (Google
#            Authenticator's PAM module, a fixed test secret)
#   expired  the password is right but has expired: PAM wants a new one
#   (and a plain `enodix` login is not here: the other lab nodes have one)
#
# Debian 12's own packages (no source builds), pinned by the image tag.
#
#   docker build -t enodix-pam:latest lab/logins/pam
#
FROM debian:12.8-slim

RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      openssh-server libpam-google-authenticator libpam-modules passwd \
 && rm -rf /var/lib/apt/lists/* \
 && mkdir -p /run/sshd \
 && useradd -m -s /bin/sh otp \
 && useradd -m -s /bin/sh expired

COPY sshd_config /etc/ssh/sshd_config.d/enodix.conf
COPY pam-sshd /etc/pam.d/sshd
COPY start.sh /usr/local/bin/enodix-start
RUN chmod +x /usr/local/bin/enodix-start

ENTRYPOINT ["/usr/local/bin/enodix-start"]
