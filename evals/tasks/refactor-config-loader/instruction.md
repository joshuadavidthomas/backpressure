# Refactor Rust Deployment Config & Policy Hotspots

The Rust crate in `/app` parses service deployment configs, merges environment-specific override patches, evaluates release policy checks, and renders a deployment summary. The test suite (`cargo test --offline`) passes, but parts of `src/` have grown deeply nested and tangled.

## Goal

Audit `/app/src/` to find the highest-complexity hotspots and refactor them into clear, idiomatic, shallow Rust while preserving all public types, signatures, and behavior.

## Constraints

- Keep the public API in `src/lib.rs` compatible with `/app/tests/config_tests.rs`.
- Avoid unnecessary churn in already-clean modules.
- Do not add external crate dependencies to `Cargo.toml`.
- Do not modify `/app/tests/config_tests.rs`.
- Verify with `cargo test --offline`.
