# A TACACS+ server (tac_plus-ng) whose logins PAM decides, for the
# containerlab suite's `ceos-tacacs` node (#85, docs/dev/containerlab.md):
# the user `enodixtac` logs in with the lab's password and a one-time code
# (Google Authenticator's PAM module, the same fixed test secret as the PAM
# node's `otp`). tac_plus-ng asks one question, "Password+OTP: ", and takes
# the password with the six-digit code behind it (`forward_pass`); its own
# multi-factor support is a push to a phone, not a typed second code, so a
# separate "code" question is not something this server can ask.
#
# tac_plus-ng comes from one commit of its repository, downloaded over
# HTTPS and checked against the SHA-256 of that commit's archive before
# anything is built.
#
#   docker build -t enodix-tacacs:latest lab/logins/tacacs
#
FROM debian:12.8-slim AS build

RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      build-essential ca-certificates curl perl zlib1g-dev libpcre2-dev \
      libssl-dev libc-ares-dev libpam0g-dev \
 && rm -rf /var/lib/apt/lists/*

WORKDIR /src

# 352a170f2fa9555b540996edff09bed55bd04847 is the master of 2026-12-02.
RUN curl -fsSLo eds.tar.gz https://github.com/MarcJHuber/event-driven-servers/archive/352a170f2fa9555b540996edff09bed55bd04847.tar.gz \
 && echo "d4233a0005a4460ddda641f129870ac4ccc0563853a4771bde65b0cadc49085d  eds.tar.gz" | sha256sum -c - \
 && tar xzf eds.tar.gz \
 && cd event-driven-servers-* \
 && ./configure --with-pam tac_plus-ng \
 && make \
 && make install

FROM debian:12.8-slim

RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      libpam-google-authenticator libpam-modules passwd perl \
      libpcre2-8-0 libssl3 libc-ares2 libpam0g zlib1g \
 && rm -rf /var/lib/apt/lists/* \
 && useradd -m -s /usr/sbin/nologin enodixtac

COPY --from=build /usr/local /usr/local
COPY tac_plus-ng.cfg /etc/tac_plus-ng.cfg
COPY pam-enodix-tacacs /etc/pam.d/enodix-tacacs
COPY start.sh /usr/local/bin/enodix-start
RUN chmod +x /usr/local/bin/enodix-start

EXPOSE 49
ENTRYPOINT ["/usr/local/bin/enodix-start"]
