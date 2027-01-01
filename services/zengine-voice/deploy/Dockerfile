# syntax=docker/dockerfile:1
# Multi-stage build for the ZEngine Voice Service (Blood).
# Build from the repository root or services/zengine-voice:
#   docker build -f services/zengine-voice/deploy/Dockerfile -t zengine-voice services/zengine-voice

FROM debian:bookworm-slim AS builder

ARG BLOOD_VERSION=0.0.29

RUN apt-get update && apt-get install -y --no-install-recommends \
        ca-certificates curl clang lld libc6-dev \
    && rm -rf /var/lib/apt/lists/*

# Install Blood toolchain (x86_64 or arm64 Linux)
RUN ARCH="$(dpkg --print-architecture)" \
    && case "$ARCH" in \
         amd64) TARGET="linux-x86_64" ;; \
         arm64) TARGET="linux-arm64" ;; \
         *) echo "Unsupported arch: $ARCH" >&2; exit 1 ;; \
       esac \
    && mkdir -p /opt/blood \
    && curl -fsSL "https://github.com/anomalyco/blood/releases/download/v${BLOOD_VERSION}/blood-${BLOOD_VERSION}-${TARGET}.tar.gz" \
       | tar -xz -C /opt/blood

ENV PATH="/opt/blood:${PATH}"
WORKDIR /src
COPY package.blood auth.blood crypto.blood main.blood protocol.blood room.blood server.blood ws.blood ./

RUN blood check --all-errors \
    && blood build --opt -o /usr/local/bin/zengine-voice

FROM debian:bookworm-slim AS runtime

RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --no-create-home --uid 10001 voice

COPY --from=builder /usr/local/bin/zengine-voice /usr/local/bin/zengine-voice

USER voice
EXPOSE 7878/udp 7879/tcp

ENV ZENGINE_VOICE_SECRET="change-me-in-production"

HEALTHCHECK --interval=15s --timeout=3s --start-period=5s --retries=3 \
    CMD curl -fsS http://127.0.0.1:7879/health || exit 1

ENTRYPOINT ["/usr/local/bin/zengine-voice"]
CMD ["--bind", "0.0.0.0", "--udp-port", "7878", "--ws-port", "7879", "--require-tokens", "--require-udp-encryption"]
