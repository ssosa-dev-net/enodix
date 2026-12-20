# An old OpenSSH server (7.5p1, 2017) linked against OpenSSL 1.0.2u, for the
# containerlab suite's legacy nodes (#82, docs/dev/containerlab.md): one
# image, and the node's ENODIX_LEGACY_SET picks the one legacy set its sshd
# is limited to (see start.sh). Both sources are downloaded over HTTPS and
# checked against their published SHA-256 before anything is built.
#
#   docker build -t enodix-legacy-openssh:7.5p1 lab/legacy/openssh
#
FROM debian:12.8-slim AS build

RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      build-essential ca-certificates curl perl zlib1g-dev \
 && rm -rf /var/lib/apt/lists/*

WORKDIR /src

# OpenSSL 1.0.2u (static: nothing else on the image uses it). `install_sw`
# skips the manual pages, which 1.0.2's build cannot generate with a modern
# Perl.
RUN curl -fsSLO https://www.openssl.org/source/old/1.0.2/openssl-1.0.2u.tar.gz \
 && echo "ecd0c6ffb493dd06707d38b14bb4d8c2288bb7033735606569d8f90f89669d16  openssl-1.0.2u.tar.gz" | sha256sum -c - \
 && tar xzf openssl-1.0.2u.tar.gz \
 && cd openssl-1.0.2u \
 && ./config --prefix=/opt/openssl no-shared no-asm -fPIC -fcommon \
 && make \
 && make install_sw

# sshd 7.5 offers rsa-sha2-512 and rsa-sha2-256 beside ssh-rsa for any RSA
# host key, whatever HostKeyAlgorithms says (sshd.c, list_hostkey_types), so
# the group1 node would never sign with SHA-1. Dropping that one line makes
# it offer ssh-rsa alone, as servers before 7.2 do (checked on the lab,
# 2026-12-20). Only group1 uses the RSA host key.
RUN curl -fsSLO https://cdn.openbsd.org/pub/OpenBSD/OpenSSH/portable/openssh-7.5p1.tar.gz \
 && echo "9846e3c5fab9f0547400b4d2c017992f914222b3fd1f8eee6c7dc6bc5e59f9f0  openssh-7.5p1.tar.gz" | sha256sum -c - \
 && tar xzf openssh-7.5p1.tar.gz \
 && cd openssh-7.5p1 \
 && grep -q 'p = ",rsa-sha2-512,rsa-sha2-256";' sshd.c \
 && sed -i 's/p = ",rsa-sha2-512,rsa-sha2-256";/p = "";/' sshd.c \
 && CFLAGS="-O2 -fcommon" LIBS=-ldl ./configure --prefix=/opt/openssh --sysconfdir=/etc/ssh \
      --with-ssl-dir=/opt/openssl --with-privsep-path=/var/empty \
      --with-sandbox=no --without-pam \
 && make \
 && make install-nokeys

# The group exchange moduli: one file of 1024-bit safe primes and one of
# 2048-bit ones, so a node can be limited to either (generated here, with
# the OpenSSL just built; a 2048-bit prime takes a few minutes).
COPY make-moduli.sh /src/make-moduli.sh
RUN bash /src/make-moduli.sh 1024 > /opt/moduli.1024 \
 && bash /src/make-moduli.sh 2048 > /opt/moduli.2048

FROM debian:12.8-slim

RUN apt-get update \
 && apt-get install -y --no-install-recommends libcrypt1 zlib1g \
 && rm -rf /var/lib/apt/lists/* \
 && mkdir -p /var/empty /etc/ssh \
 && useradd -r -d /var/empty -s /usr/sbin/nologin sshd \
 && useradd -m -s /bin/sh enodix

COPY --from=build /opt/openssh /opt/openssh
COPY --from=build /opt/moduli.1024 /opt/moduli.1024
COPY --from=build /opt/moduli.2048 /opt/moduli.2048
COPY start.sh /usr/local/bin/enodix-start
RUN chmod +x /usr/local/bin/enodix-start

EXPOSE 22
ENTRYPOINT ["/usr/local/bin/enodix-start"]
