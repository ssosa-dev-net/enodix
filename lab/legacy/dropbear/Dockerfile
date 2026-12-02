# Dropbear 2022.83 servers for the containerlab suite's legacy nodes (#82,
# docs/dev/containerlab.md). Dropbear's algorithms are chosen when it is
# built, so this image holds one build per legacy set (localoptions.h-*) and
# the node's ENODIX_LEGACY_SET picks the one to run (see start.sh). The
# source is checked against its published SHA-256 before it is built.
#
#   docker build -t enodix-legacy-dropbear:2022.83 lab/legacy/dropbear
#
FROM debian:12.8-slim AS build

RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      build-essential bzip2 ca-certificates curl \
 && rm -rf /var/lib/apt/lists/*

WORKDIR /src

RUN curl -fsSLO https://matt.ucc.asn.au/dropbear/releases/dropbear-2022.83.tar.bz2 \
 && echo "bc5a121ffbc94b5171ad5ebe01be42746d50aa797c9549a4639894a16749443b  dropbear-2022.83.tar.bz2" | sha256sum -c -

COPY localoptions.h-group1 localoptions.h-dss localoptions.h-aes128-cbc /src/

# One build per set, each with its own localoptions.h.
RUN for set in group1 dss aes128-cbc; do \
      mkdir "build-$set" \
   && tar xjf dropbear-2022.83.tar.bz2 -C "build-$set" --strip-components=1 \
   && cp "localoptions.h-$set" "build-$set/localoptions.h" \
   && ( cd "build-$set" \
        && ./configure --disable-zlib --disable-pam --disable-lastlog \
             --disable-utmp --disable-wtmp --disable-pututline --disable-pututxline \
        && make PROGRAMS="dropbear dropbearkey" ) \
   && mkdir -p "/opt/dropbear/$set" \
   && cp "build-$set/dropbear" "build-$set/dropbearkey" "/opt/dropbear/$set/" \
   || exit 1; \
    done

FROM debian:12.8-slim

RUN useradd -m -s /bin/sh enodix \
 && mkdir -p /etc/dropbear

COPY --from=build /opt/dropbear /opt/dropbear
COPY start.sh /usr/local/bin/enodix-start
RUN chmod +x /usr/local/bin/enodix-start

EXPOSE 22
ENTRYPOINT ["/usr/local/bin/enodix-start"]
