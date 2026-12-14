use std::fmt::Write as _;
use std::sync::LazyLock;

use backpressure::dupes::sais::build_suffix_array_sais;
use backpressure::error::Error;
use backpressure::lang::LanguageRegistry;
use backpressure::lang::LanguageSlug;
use backpressure::metrics::FileMetrics;
use backpressure::metrics::RepoReport;
use backpressure::metrics::analyze_bytes;
use camino::Utf8Path;
use num_bigint::BigUint;
use proptest::prelude::*;

#[path = "support/registry.rs"]
mod support;

static REGISTRY: LazyLock<Result<LanguageRegistry, Error>> =
    LazyLock::new(support::all_packs_registry);

fn assert_file_invariants(metrics: &FileMetrics) {
    assert!(metrics.blank_lines() <= metrics.lines());
    assert!(metrics.comment_lines() <= metrics.lines());
    assert!(metrics.code_lines() <= metrics.lines());

    let one = BigUint::from(1u8);
    for func in metrics.functions() {
        assert!(func.line() >= 1);
        assert!(func.metrics().lines() >= 1);
        assert!(func.metrics().cyclomatic() >= 1);
        assert!(func.metrics().npath() >= &one);
        assert!(func.metrics().exits() >= 1);
    }
}

#[derive(Debug, Clone)]
enum Stmt {
    Assign,
    If {
        body: Vec<Stmt>,
        else_body: Option<Vec<Stmt>>,
    },
    Loop {
        body: Vec<Stmt>,
    },
    EarlyReturn,
}

fn stmt_strategy() -> impl Strategy<Value = Stmt> {
    let leaf = prop_oneof![Just(Stmt::Assign), Just(Stmt::EarlyReturn)];
    leaf.prop_recursive(4, 24, 4, |inner| {
        prop_oneof![
            (
                prop::collection::vec(inner.clone(), 1..=3),
                prop::option::of(prop::collection::vec(inner.clone(), 1..=3)),
            )
                .prop_map(|(body, else_body)| Stmt::If { body, else_body }),
            prop::collection::vec(inner, 1..=3).prop_map(|body| Stmt::Loop { body }),
        ]
    })
}

fn render_stmts(stmts: &[Stmt], indent: usize, out: &mut String) {
    let pad = " ".repeat(indent);
    for (idx, stmt) in stmts.iter().enumerate() {
        match stmt {
            Stmt::Assign => {
                out.push_str(&pad);
                out.push_str("acc += ");
                out.push_str(&idx.to_string());
                out.push_str(";\n");
            }
            Stmt::EarlyReturn => {
                out.push_str(&pad);
                out.push_str("return acc;\n");
            }
            Stmt::If { body, else_body } => {
                out.push_str(&pad);
                out.push_str("if cond {\n");
                render_stmts(body, indent + 4, out);
                if let Some(alt) = else_body {
                    out.push_str(&pad);
                    out.push_str("} else {\n");
                    render_stmts(alt, indent + 4, out);
                }
                out.push_str(&pad);
                out.push_str("}\n");
            }
            Stmt::Loop { body } => {
                out.push_str(&pad);
                out.push_str("for i in 0..n {\n");
                render_stmts(body, indent + 4, out);
                out.push_str(&pad);
                out.push_str("}\n");
            }
        }
    }
}

fn wrap_rust_fn(body: &str) -> String {
    format!(
        "fn generated(cond: bool, n: usize) -> usize {{\n    let mut acc = 0;\n{body}    acc\n}}\n"
    )
}

proptest! {
    #[test]
    fn arbitrary_bytes_never_panic_and_hold_invariants(
        lang_idx in 0usize..1024,
        bytes in prop::collection::vec(any::<u8>(), 0..=512),
    ) {
        let registry = REGISTRY.as_ref().expect("pack registry should load");
        let specs: Vec<_> = registry.iter().collect();
        assert!(
            specs.len() >= 2,
            "at least two pack languages must be loaded"
        );
        let spec = specs[lang_idx % specs.len()];
        let ext = spec.extensions().first().map_or("src", String::as_str);
        let file_name = format!("fuzz.{ext}");
        let path = Utf8Path::new(&file_name);

        let first = analyze_bytes(path, spec, &bytes).expect("analyze_bytes should succeed");
        assert_file_invariants(&first);

        // Interleave a different language on the same thread to exercise CachedParser switching,
        // then re-analyze to confirm deterministic output.
        let other_spec = specs[(lang_idx + 1) % specs.len()];
        let _ = analyze_bytes(Utf8Path::new("other.src"), other_spec, b"").expect("empty parse");

        let second = analyze_bytes(path, spec, &bytes).expect("second analyze_bytes should succeed");
        assert_eq!(first.lines(), second.lines());
        assert_eq!(first.code_lines(), second.code_lines());
        assert_eq!(first.comment_lines(), second.comment_lines());
        assert_eq!(first.blank_lines(), second.blank_lines());
        assert_eq!(first.functions().len(), second.functions().len());
        for (a, b) in first.functions().iter().zip(second.functions()) {
            assert_eq!(a.name(), b.name());
            assert_eq!(a.metrics().cognitive(), b.metrics().cognitive());
            assert_eq!(a.metrics().cyclomatic(), b.metrics().cyclomatic());
            assert_eq!(a.metrics().nesting(), b.metrics().nesting());
            assert_eq!(a.metrics().npath(), b.metrics().npath());
            assert_eq!(a.metrics().exits(), b.metrics().exits());
        }
    }

    #[test]
    fn sequential_ifs_match_exact_closed_form_across_u64_overflow(count in 0u32..=80) {
        let mut body = String::new();
        for idx in 0..count {
            writeln!(body, "    if cond {{ acc += {idx}; }}").expect("write to String");
        }
        let source = wrap_rust_fn(&body);
        let registry = REGISTRY.as_ref().expect("built-in registry should load");
        let spec = registry.get(&LanguageSlug::new("rust")).expect("rust built-in");
        let metrics = analyze_bytes(Utf8Path::new("seq.rs"), spec, source.as_bytes())
            .expect("valid Rust source");
        assert_file_invariants(&metrics);

        assert_eq!(metrics.functions().len(), 1);
        let func = &metrics.functions()[0];
        let count_u64 = u64::from(count);
        assert_eq!(func.metrics().cognitive(), count_u64);
        assert_eq!(func.metrics().cyclomatic(), count_u64 + 1);
        assert_eq!(func.metrics().nesting(), u64::from(count > 0));
        assert_eq!(func.metrics().npath(), &BigUint::from(2u8).pow(count));
        assert_eq!(func.metrics().exits(), 1);
    }

    #[test]
    fn nested_ifs_match_triangular_cognitive_and_linear_npath(depth in 1u64..=16) {
        let mut body = String::new();
        for level in 0..depth {
            let pad = " ".repeat(usize::try_from(level + 1).expect("small depth") * 4);
            writeln!(body, "{pad}if cond {{").expect("write to String");
        }
        let inner_pad = " ".repeat(usize::try_from(depth + 1).expect("small depth") * 4);
        writeln!(body, "{inner_pad}acc += 1;").expect("write to String");
        for level in (0..depth).rev() {
            let pad = " ".repeat(usize::try_from(level + 1).expect("small depth") * 4);
            writeln!(body, "{pad}}}").expect("write to String");
        }

        let source = wrap_rust_fn(&body);
        let registry = REGISTRY.as_ref().expect("built-in registry should load");
        let spec = registry.get(&LanguageSlug::new("rust")).expect("rust built-in");
        let metrics = analyze_bytes(Utf8Path::new("nested.rs"), spec, source.as_bytes())
            .expect("valid Rust source");
        assert_file_invariants(&metrics);

        assert_eq!(metrics.functions().len(), 1);
        let func = &metrics.functions()[0];
        assert_eq!(func.metrics().nesting(), depth);
        assert_eq!(func.metrics().cyclomatic(), depth + 1);
        assert_eq!(func.metrics().cognitive(), depth * (depth + 1) / 2);
        assert_eq!(func.metrics().npath(), &BigUint::from(depth + 1));
    }

    #[test]
    fn wrapping_block_in_outer_if_strictly_increases_complexity(
        stmts in prop::collection::vec(stmt_strategy(), 1..=5),
    ) {
        let mut flat_body = String::new();
        render_stmts(&stmts, 4, &mut flat_body);
        let flat_src = wrap_rust_fn(&flat_body);

        let wrapped = vec![Stmt::If {
            body: stmts,
            else_body: None,
        }];
        let mut wrapped_body = String::new();
        render_stmts(&wrapped, 4, &mut wrapped_body);
        let wrapped_src = wrap_rust_fn(&wrapped_body);

        let registry = REGISTRY.as_ref().expect("built-in registry should load");
        let spec = registry.get(&LanguageSlug::new("rust")).expect("rust built-in");
        let flat = analyze_bytes(Utf8Path::new("flat.rs"), spec, flat_src.as_bytes())
            .expect("flat Rust");
        let nested = analyze_bytes(Utf8Path::new("wrapped.rs"), spec, wrapped_src.as_bytes())
            .expect("wrapped Rust");

        assert_file_invariants(&flat);
        assert_file_invariants(&nested);

        let flat_fn = &flat.functions()[0];
        let nested_fn = &nested.functions()[0];

        assert!(nested_fn.metrics().cognitive() > flat_fn.metrics().cognitive());
        assert!(nested_fn.metrics().cyclomatic() > flat_fn.metrics().cyclomatic());
        assert!(nested_fn.metrics().nesting() > flat_fn.metrics().nesting());
        assert!(nested_fn.metrics().npath() >= flat_fn.metrics().npath());
    }

    #[test]
    fn duplication_invariants_hold_on_arbitrary_rust_pairs(
        a in prop::collection::vec(any::<u8>(), 0..=400),
        b in prop::collection::vec(any::<u8>(), 0..=400),
    ) {
        let registry = REGISTRY.as_ref().expect("built-in registry should load");
        let spec = registry.get(&LanguageSlug::new("rust")).expect("rust built-in");
        let file_a = analyze_bytes(Utf8Path::new("a.rs"), spec, &a).expect("parse a");
        let file_b = analyze_bytes(Utf8Path::new("b.rs"), spec, &b).expect("parse b");
        let report = RepoReport::from_files(vec![file_a, file_b]);
        let dup = report.duplication();

        assert_eq!(dup.clusters_count(), dup.clusters().len());
        assert!(dup.duplicated_lines() <= report.lines());
        assert!((0.0..=100.0).contains(&dup.duplication_pct()));
        for cluster in dup.clusters() {
            assert!(cluster.occurrences().len() >= 2);
            assert!(cluster.tokens() > 0);
            assert_eq!(
                cluster.duplicated_tokens(),
                (cluster.occurrences().len() - 1) * cluster.tokens()
            );
        }
    }

    #[test]
    fn sais_matches_lexicographical_suffix_order_on_arbitrary_streams(
        alphabet in 1u32..=12,
        raw in prop::collection::vec(0u32..1000, 1..=300),
    ) {
        let stream: Vec<u32> = raw.into_iter().map(|v| (v % alphabet) + 1).collect();
        let max_val = alphabet as usize;
        let mut expected: Vec<u32> = (0..u32::try_from(stream.len()).expect("small len")).collect();
        expected.sort_by(|&a, &b| stream[a as usize..].cmp(&stream[b as usize..]));

        let mut copy = stream.clone();
        let actual = build_suffix_array_sais(&mut copy, max_val);
        assert_eq!(copy, stream);
        assert_eq!(actual, expected);
    }
}
