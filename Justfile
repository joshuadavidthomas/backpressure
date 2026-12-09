default: check

fmt *args:
    cargo fmt --all {{args}}

lint:
    cargo clippy --all-targets --all-features -- -D warnings

test *args:
    cargo test {{args}}

check:
    just fmt --check
    just lint
    just test

bp *args:
    cargo run -- {{args}}
