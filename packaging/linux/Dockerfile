# Build image for mdmix's Linux AppImage: an old glibc (Ubuntu 20.04, glibc 2.31), so the AppImage runs on every
# distribution at least that new. Used by tools/release-appimage.sh. mdview's packaging/linux/Dockerfile, plus libudev
# (hidapi's Linux backend) and without its rpm and deb tools.
FROM ubuntu:20.04@sha256:8feb4d8ca5354def3d8fce243717141ce31e2c428701f6682bd2fafe15388214

ARG RUST_TOOLCHAIN=stable
ENV DEBIAN_FRONTEND=noninteractive \
    RUSTUP_HOME=/opt/rustup \
    CARGO_HOME=/opt/cargo \
    PATH=/opt/cargo/bin:$PATH

# Link-time needs: libc, libudev (hidapi), fontconfig and freetype, X11/xcb; wayland is loaded at run time and needs no
# -dev package. git: cargo fetches the toolkit and the patched winit and softbuffer from GitHub.
RUN apt-get update && apt-get install -y --no-install-recommends \
        build-essential ca-certificates curl git pkg-config cmake python3 \
        libudev-dev libfontconfig1-dev libfreetype6-dev \
        libx11-dev libxcb1-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev \
        libxkbcommon-dev libxkbcommon-x11-dev libx11-xcb-dev \
    && rm -rf /var/lib/apt/lists/*

RUN curl -fsSL -o /tmp/rustup-init https://static.rust-lang.org/rustup/archive/1.28.2/x86_64-unknown-linux-gnu/rustup-init \
    && echo "20a06e644b0d9bd2fbdbfd52d42540bdde820ea7df86e92e533c073da0cdd43c  /tmp/rustup-init" | sha256sum -c - \
    && chmod +x /tmp/rustup-init \
    && /tmp/rustup-init -y --no-modify-path --profile minimal --default-toolchain "${RUST_TOOLCHAIN}" \
    && rm /tmp/rustup-init \
    && chmod -R a+rX /opt/rustup /opt/cargo

# The build runs as the caller's user; the registry and the target directory are mounted at /cache.
ENV HOME=/tmp/home
WORKDIR /src
