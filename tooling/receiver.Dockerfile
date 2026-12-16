# SPDX-License-Identifier: MIT
# Host architecture only. Build with this file on stdin and no source context.
FROM rust:1.98.1-slim-bookworm@sha256:ff521445a372125ed4f76e1453a1f8098f2d05332d1601d30db1c1f62757e730

RUN rm /etc/apt/sources.list.d/debian.sources \
 && echo 'deb [check-valid-until=no] https://snapshot.debian.org/archive/debian/20261201T000000Z/ bookworm main' > /etc/apt/sources.list \
 && apt-get -o Acquire::Retries=3 update -eany \
 && apt-get -o Acquire::Retries=3 install -y --no-install-recommends \
      build-essential libdbus-1-dev libopus-dev libssl-dev pkg-config python3 \
 && rm -rf /var/lib/apt/lists/*

ENV CARGO_HOME=/cache/cargo CARGO_TARGET_DIR=/cache/target \
    OPENSSL_NO_VENDOR=1 CARGO_PROFILE_DEV_DEBUG=0
WORKDIR /input
