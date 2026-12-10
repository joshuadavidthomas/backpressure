set unstable

# List all available commands
[private]
default:
    @just --list

# Format Rust sources
fmt *ARGS:
    cargo fmt --all {{ ARGS }}

# Run Clippy across all targets, features, and benches
clippy *ARGS:
    cargo clippy --all-targets --all-features --benches {{ ARGS }} -- -D warnings

# Run all repository hooks (prek)
lint *ARGS:
    prek run --all-files {{ ARGS }}

# Run the test suite
test *ARGS:
    cargo test --all-targets --all-features {{ ARGS }}

# Run divan benchmarks
bench *ARGS:
    cargo bench {{ ARGS }}

# Run fmt check, clippy, and tests
check:
    just fmt --check
    just clippy
    just test

# Regenerate README and evals README output with cog (`just cog --check` verifies it)
cog *ARGS:
    cargo build -q
    BP_LANGS_DIR="${BP_LANGS_DIR:-target/test-langs}" cargo run -q -- lang add --path langs/go --path langs/python --path langs/rust --path langs/swift --path langs/typescript > /dev/null
    uvx --from cogapp==3.6.1 cog {{ if ARGS == "" { "-r" } else { ARGS } }} README.md evals/README.md

# Run the bp CLI
bp *ARGS:
    cargo run -- {{ ARGS }}
