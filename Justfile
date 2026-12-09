default: check

fmt *args:
    cargo fmt --all {{args}}

lint:
    cargo clippy --all-targets --all-features --benches -- -D warnings

test *args:
    cargo test {{args}}

bench *args:
    cargo bench {{args}}

check:
    just fmt --check
    just lint
    just test

bp *args:
    cargo run -- {{args}}
