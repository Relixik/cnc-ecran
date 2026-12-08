# Compilation croisée pour le BTT CB1 (Armbian / Debian 12 bookworm, aarch64).
# Même Debian que la carte => même glibc et mêmes bibliothèques.
FROM rust:1-bookworm
RUN dpkg --add-architecture arm64 \
 && apt-get update \
 && apt-get install -y --no-install-recommends \
      gcc-aarch64-linux-gnu libc6-dev-arm64-cross pkg-config \
      libinput-dev:arm64 libudev-dev:arm64 libxkbcommon-dev:arm64 \
      libfontconfig-dev:arm64 libfreetype-dev:arm64 \
 && rm -rf /var/lib/apt/lists/*
RUN rustup target add aarch64-unknown-linux-gnu
ENV CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc \
    PKG_CONFIG_ALLOW_CROSS=1 \
    PKG_CONFIG_LIBDIR=/usr/lib/aarch64-linux-gnu/pkgconfig:/usr/share/pkgconfig \
    PKG_CONFIG_SYSROOT_DIR=/
