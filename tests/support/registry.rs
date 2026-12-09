use backpressure::error::Error;
use backpressure::lang::LanguageDefinition;
use backpressure::lang::LanguageOrigin;
use backpressure::lang::LanguageRegistry;
use backpressure::lang::LanguageSpec;

/// Build a [`LanguageRegistry`] populated from the dev-only Tree-sitter grammars and the
/// real `.scm` query files under `langs/`, keeping tests and benchmarks 100% offline.
pub fn dev_registry() -> Result<LanguageRegistry, Error> {
    let mut registry = LanguageRegistry::new();

    let defs = [
        LanguageDefinition::new(
            String::from("rust"),
            String::from("Rust"),
            LanguageOrigin::Pack,
            tree_sitter_rust::LANGUAGE.into(),
            String::from(include_str!("../../langs/rust/rust.scm")),
        )
        .with_extensions(vec![String::from("rs")])
        .with_aliases(vec![String::from("rs")])
        .with_test_patterns(vec![
            String::from("tests/**"),
            String::from("**/tests/**"),
            String::from("*_test.rs"),
        ]),
        LanguageDefinition::new(
            String::from("typescript"),
            String::from("TypeScript"),
            LanguageOrigin::Pack,
            tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            String::from(include_str!("../../langs/typescript/typescript.scm")),
        )
        .with_extensions(vec![
            String::from("ts"),
            String::from("mts"),
            String::from("cts"),
        ])
        .with_aliases(vec![String::from("ts")])
        .with_test_patterns(vec![
            String::from("tests/**"),
            String::from("**/tests/**"),
            String::from("**/__tests__/**"),
            String::from("*.test.*"),
            String::from("*.spec.*"),
            String::from("*_test.ts"),
        ]),
        LanguageDefinition::new(
            String::from("tsx"),
            String::from("TSX"),
            LanguageOrigin::Pack,
            tree_sitter_typescript::LANGUAGE_TSX.into(),
            String::from(include_str!("../../langs/typescript/typescript.scm")),
        )
        .with_extensions(vec![String::from("tsx")])
        .with_test_patterns(vec![
            String::from("tests/**"),
            String::from("**/tests/**"),
            String::from("**/__tests__/**"),
            String::from("*.test.*"),
            String::from("*.spec.*"),
        ]),
        LanguageDefinition::new(
            String::from("javascript"),
            String::from("JavaScript"),
            LanguageOrigin::Pack,
            tree_sitter_javascript::LANGUAGE.into(),
            String::from(include_str!("../../langs/javascript/javascript.scm")),
        )
        .with_extensions(vec![
            String::from("js"),
            String::from("jsx"),
            String::from("mjs"),
            String::from("cjs"),
        ])
        .with_aliases(vec![String::from("js"), String::from("jsx")])
        .with_test_patterns(vec![
            String::from("tests/**"),
            String::from("**/tests/**"),
            String::from("**/__tests__/**"),
            String::from("*.test.*"),
            String::from("*.spec.*"),
            String::from("*_test.js"),
        ]),
        LanguageDefinition::new(
            String::from("python"),
            String::from("Python"),
            LanguageOrigin::Pack,
            tree_sitter_python::LANGUAGE.into(),
            String::from(include_str!("../../langs/python/python.scm")),
        )
        .with_extensions(vec![String::from("py"), String::from("pyi")])
        .with_aliases(vec![String::from("py")])
        .with_test_patterns(vec![
            String::from("tests/**"),
            String::from("**/tests/**"),
            String::from("test_*.py"),
            String::from("*_test.py"),
            String::from("conftest.py"),
        ]),
        LanguageDefinition::new(
            String::from("go"),
            String::from("Go"),
            LanguageOrigin::Pack,
            tree_sitter_go::LANGUAGE.into(),
            String::from(include_str!("../../langs/go/go.scm")),
        )
        .with_extensions(vec![String::from("go")])
        .with_aliases(vec![String::from("golang")])
        .with_test_patterns(vec![String::from("*_test.go")]),
        LanguageDefinition::new(
            String::from("swift"),
            String::from("Swift"),
            LanguageOrigin::Pack,
            tree_sitter_swift::LANGUAGE.into(),
            String::from(include_str!("../../langs/swift/swift.scm")),
        )
        .with_extensions(vec![String::from("swift")])
        .with_test_patterns(vec![
            String::from("Tests/**"),
            String::from("**/Tests/**"),
            String::from("*Tests.swift"),
            String::from("*Test.swift"),
        ]),
    ];

    for def in defs {
        registry.register(LanguageSpec::from_definition(def)?);
    }

    Ok(registry)
}
