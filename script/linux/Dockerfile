# The oldest distribution the Linux packages support: the binaries need its
# glibc, GTK and libadwaita or later ones.
FROM ubuntu:24.04@sha256:168a88cc61bdd95c8f871e3903d4e0a525e340c2b28a70dadd6d1503ecc7c391
ARG RUST
RUN apt-get update && apt-get install -y --no-install-recommends \
    build-essential ca-certificates gettext libadwaita-1-dev libgtk-4-dev libtpms-dev pkg-config file rpm rustup \
    && rm -rf /var/lib/apt/lists/*
# Ubuntu's rustup cannot update itself.
RUN rustup toolchain install "$RUST" --profile minimal --no-self-update
# The project's toolchain file also names components only development needs.
ENV RUSTUP_TOOLCHAIN=$RUST
