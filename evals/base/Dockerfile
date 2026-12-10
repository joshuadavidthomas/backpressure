# Shared local base image for backpressure Harbor eval tasks.
# Build from the repository root:
#   ./evals/scripts/build-base.sh

FROM rust:1.99.1-bookworm AS bp-builder

WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY langs ./langs
COPY skills ./skills
COPY benches ./benches
COPY tests ./tests

RUN cargo build --release --locked --bin bp \
    && install -Dm755 target/release/bp /opt/bp/bin/bp \
    && mkdir -p /opt/bp/langs \
    && BP_LANGS_DIR=/opt/bp/langs /opt/bp/bin/bp lang add \
        --path langs/python \
        --path langs/typescript \
        --path langs/rust

FROM rust:1.99.1-bookworm

ARG NODE_VERSION=24.13.0

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        ca-certificates \
        curl \
        git \
        jq \
        python3 \
        python3-pytest \
        xz-utils \
    && rm -rf /var/lib/apt/lists/*

# Install uv for PEP 723 verifier scripts, plus Node.js and global TypeScript compiler.
COPY --from=ghcr.io/astral-sh/uv:0.13.7 /uv /uvx /usr/local/bin/

RUN ARCH="$(dpkg --print-architecture)" \
    && case "$ARCH" in \
        amd64) NODE_ARCH="x64" ;; \
        arm64) NODE_ARCH="arm64" ;; \
        *) echo "Unsupported architecture: $ARCH" >&2; exit 1 ;; \
    esac \
    && curl -fsSL "https://nodejs.org/dist/v${NODE_VERSION}/node-v${NODE_VERSION}-linux-${NODE_ARCH}.tar.xz" \
        | tar -xJ --strip-components=1 -C /usr/local \
    && npm install -g typescript@5.9.3 @types/node@24.0.0 \
    && npm cache clean --force

# Install bp and compiled language packs under /opt/bp for verifier and bp-arm use.
COPY --from=bp-builder /opt/bp /opt/bp
COPY evals/base/bp-verify-metrics.py /opt/bp/bin/bp-verify-metrics.py
COPY evals/base/bp-eval-guard-tests.sh /opt/bp/bin/bp-eval-guard-tests
COPY evals/base/bp-wrapper.sh /usr/local/bin/bp

ENV UV_CACHE_DIR=/opt/bp/uv-cache
RUN chmod 755 /opt/bp/bin/bp /opt/bp/bin/bp-verify-metrics.py /opt/bp/bin/bp-eval-guard-tests /usr/local/bin/bp \
    && /opt/bp/bin/bp-verify-metrics.py --help >/dev/null \
    && chmod -R a+rX /opt/bp/uv-cache

ENV BP_LANGS_DIR=/opt/bp/langs
ENV BP_EVAL_ENABLED=0
ENV GIT_AUTHOR_NAME="Eval Runner"
ENV GIT_AUTHOR_EMAIL="eval@backpressure.local"
ENV GIT_COMMITTER_NAME="Eval Runner"
ENV GIT_COMMITTER_EMAIL="eval@backpressure.local"

WORKDIR /app
