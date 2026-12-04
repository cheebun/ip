# syntax=docker/dockerfile:1

# Base images are pinned by tag, not digest, on purpose: upstream security fixes flow in on rebuild.

# Cross-compile on the build host instead of under QEMU; emulated rustc is far too slow.
FROM --platform=$BUILDPLATFORM rust:1.100-slim-trixie AS build
ARG TARGETPLATFORM
WORKDIR /app

# Toolchain and cross linker first so they stay cached across source changes.
COPY rust-toolchain.toml ./
RUN set -eu; \
    case "$TARGETPLATFORM" in \
      linux/amd64)   t=x86_64-unknown-linux-gnu;      deb=amd64;   gnu=x86-64-linux-gnu ;; \
      linux/arm64)   t=aarch64-unknown-linux-gnu;     deb=arm64;   gnu=aarch64-linux-gnu ;; \
      linux/arm/v7)  t=armv7-unknown-linux-gnueabihf; deb=armhf;   gnu=arm-linux-gnueabihf ;; \
      linux/riscv64) t=riscv64gc-unknown-linux-gnu;   deb=riscv64; gnu=riscv64-linux-gnu ;; \
      linux/ppc64le) t=powerpc64le-unknown-linux-gnu; deb=ppc64el; gnu=powerpc64le-linux-gnu ;; \
      linux/s390x)   t=s390x-unknown-linux-gnu;       deb=s390x;   gnu=s390x-linux-gnu ;; \
      *) echo "unsupported TARGETPLATFORM: $TARGETPLATFORM" >&2; exit 1 ;; \
    esac; \
    rustup target add "$t"; \
    # Native build (target == host, e.g. amd64 on GitHub runners) uses the image's own gcc.
    if [ "$t" = "$(rustc -vV | sed -n 's/^host: //p')" ]; then \
      linker=gcc; \
    else \
      apt-get update; \
      apt-get install -y --no-install-recommends "gcc-$gnu" "libc6-dev-$deb-cross"; \
      rm -rf /var/lib/apt/lists/*; \
      linker="$gnu-gcc"; \
    fi; \
    echo "$t $linker" > /target

COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/app/target \
    set -eu; \
    read -r t linker < /target; \
    export "CARGO_TARGET_$(echo "$t" | tr 'a-z-' 'A-Z_')_LINKER=$linker"; \
    cargo build --release --locked --target "$t"; \
    # target/ is a cache mount and vanishes after this RUN, so copy the binary out.
    install -D "target/$t/release/ip" /out/ip

# Same Debian 13 glibc as the builder, so no GLIBC version mismatch at startup.
FROM gcr.io/distroless/cc-debian13:nonroot
COPY --from=build /out/ip /usr/local/bin/ip
USER 65532:65532
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/ip"]
