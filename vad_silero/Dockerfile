# Compilation sur la machine Home Assistant (Raspberry Pi 5 : aarch64).
FROM rust:1-bookworm AS build
WORKDIR /src
COPY Cargo.toml ./
COPY src ./src
RUN cargo build --release \
 && mkdir -p /out \
 && cp target/release/vad-silero-ha /out/ \
 && (cp -P target/release/libonnxruntime*.so* /out/ 2>/dev/null || true)

FROM debian:bookworm-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends pulseaudio-utils libstdc++6 \
 && rm -rf /var/lib/apt/lists/*
COPY --from=build /out/ /opt/vad/
ENV LD_LIBRARY_PATH=/opt/vad
CMD ["/opt/vad/vad-silero-ha"]
