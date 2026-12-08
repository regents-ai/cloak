# The guest's kernel and root come from pinned Debian packages: the base image
# by digest, packages from a fixed snapshot of the Debian archive. bash,
# bubblewrap, torsocks and the CA certificates are the reference wrapper's
# (reference/wrapper/sandbox); curl is for the agent's tools, through
# torsocks like everything else in the sandbox; cryptsetup and e2fsprogs
# open and make the payment disk (guest/image/pay-disk).
FROM debian:trixie-slim@sha256:f6b08b09a05725f9431502d3b5714f5c4576e82c1a84fa1debe0c24a7e0c3ec4 AS packages
RUN rm -f /etc/apt/sources.list.d/debian.sources \
 && echo 'deb http://snapshot.debian.org/archive/debian/20261028T000000Z trixie main' > /etc/apt/sources.list \
 && apt-get -o Acquire::Check-Valid-Until=false -o Acquire::Retries=5 update \
 && apt-get -o Acquire::Retries=5 install -y --no-install-recommends "linux-image-$(dpkg --print-architecture)" busybox-static cpio xz-utils bubblewrap torsocks ca-certificates curl \
    cryptsetup-bin e2fsprogs \
 && rm -rf /var/lib/apt/lists/*

# LinuxKernelDirect takes an ELF kernel. Debian's amd64 boot image wraps it
# in zstd. The Apple silicon boot loader takes the arm64 Image as packaged.
FROM packages AS guest-amd64
RUN apt-get -o Acquire::Check-Valid-Until=false -o Acquire::Retries=5 update \
 && apt-get -o Acquire::Retries=5 install -y --no-install-recommends zstd binutils \
 && rm -rf /var/lib/apt/lists/*
# The x64 archive from the same Node release pinned in reference/sources.json.
ADD --checksum=sha256:48cc0e21e048790e54c0cf5749c2725005313d652651c40b7a21feb9697aaf75 https://nodejs.org/dist/v24.22.2/node-v24.22.2-linux-x64.tar.xz /node-amd64/node-v24.22.2-linux-x64.tar.xz

FROM packages AS guest-arm64
