FROM ghcr.io/cross-rs/x86_64-unknown-linux-musl:0.2.5

# Keep the host and container compiler on the repository's pinned toolchain.
RUN rustup toolchain install 1.99.0 --profile minimal --target x86_64-unknown-linux-musl
