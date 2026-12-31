# syntax=docker/dockerfile:1.7
ARG CROSS_BASE_IMAGE
FROM ${CROSS_BASE_IMAGE}

# Cross images provide the target C toolchain but do not ship rustup.
# Install a pinned rustup-init binary, verify its published SHA-256, and then
# install the repository's exact Rust toolchain and musl target.
ENV RUSTUP_HOME=/rustup \
    CARGO_HOME=/cargo \
    PATH=/cargo/bin:$PATH

ADD --checksum=sha256:20a06e644b0d9bd2fbdbfd52d42540bdde820ea7df86e92e533c073da0cdd43c \
    https://static.rust-lang.org/rustup/archive/1.28.2/x86_64-unknown-linux-gnu/rustup-init \
    /tmp/rustup-init

RUN chmod 0755 /tmp/rustup-init \
    && /tmp/rustup-init -y --no-modify-path --profile minimal --default-toolchain none \
    && rm -f /tmp/rustup-init \
    && rustup set auto-self-update disable \
    && rustup toolchain install 1.99.0 --profile minimal --target x86_64-unknown-linux-musl
