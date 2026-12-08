# Build image for mdmix's Linux AppImage: an old glibc (Ubuntu 20.04, glibc 2.31), so the AppImage runs on every
# distribution at least that new. Used by tools/release-appimage.sh. mdview's packaging/linux/Dockerfile, plus libudev
# (hidapi's Linux backend) and without its rpm and deb tools.
FROM ubuntu:20.04

ARG RUST_TOOLCHAIN=stable
ENV DEBIAN_FRONTEND=noninteractive \
    RUSTUP_HOME=/opt/rustup \
    CARGO_HOME=/opt/cargo \
    PATH=/opt/cargo/bin:$PATH

# Link-time needs: libc, libudev (hidapi), fontconfig and freetype, X11/xcb; wayland is loaded at run time and needs no
# -dev package. git: cargo fetches the toolkit and the patched winit and softbuffer from GitHub.
RUN apt-get update && apt-get install -y --no-install-recommends \
        build-essential ca-certificates curl git pkg-config cmake \
        libudev-dev libfontconfig1-dev libfreetype6-dev \
        libx11-dev libxcb1-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev \
        libxkbcommon-dev libxkbcommon-x11-dev libx11-xcb-dev \
    && rm -rf /var/lib/apt/lists/*

RUN curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain ${RUST_TOOLCHAIN} \
    && chmod -R a+rX /opt/rustup /opt/cargo

# The build runs as the caller's user; the registry and the target directory are mounted at /cache.
ENV HOME=/tmp/home
WORKDIR /src
