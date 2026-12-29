use std::collections::HashSet;
use std::fmt::Write as _;
use std::sync::LazyLock;

use backpressure::config::apply_config_file;
use backpressure::config::load_config;
use backpressure::dupes::DuplicationConfig;
use backpressure::dupes::TokenNormalization;
use backpressure::error::Error;
use backpressure::explain::ExplainTarget;
use backpressure::explain::explain_bytes_for_target_in_registry;
use backpressure::lang::LanguageRegistry;
use backpressure::lang::LanguageSlug;
use backpressure::metrics::FileMetrics;
use backpressure::metrics::FunctionMetrics;
use backpressure::metrics::MetricKind;
use backpressure::metrics::RepoReport;
use backpressure::metrics::TokenExtraction;
use backpressure::metrics::WorstFunction;
use backpressure::metrics::analyze_bytes;
use backpressure::metrics::analyze_bytes_in_registry;
use backpressure::metrics::analyze_source;
use backpressure::metrics::analyze_source_in_registry;
use backpressure::pack::Catalog;
use backpressure::render;
use backpressure::render::ColorPreference;
use backpressure::render::OutputFormat;
use backpressure::render::RenderOptions;
use backpressure::render::ViewMode;
use backpressure::walk::WalkOptions;
use backpressure::walk::analyze_paths;
use camino::Utf8Path;
use camino::Utf8PathBuf;
use num_bigint::BigUint;

#[path = "support/registry.rs"]
mod support;

static ALL_PACKS: LazyLock<Result<LanguageRegistry, Error>> =
    LazyLock::new(support::all_packs_registry);

#[expect(clippy::expect_used, reason = "Integration test helper")]
fn registry() -> &'static LanguageRegistry {
    ALL_PACKS
        .as_ref()
        .expect("all official language packs should install and load")
}

#[expect(clippy::expect_used, reason = "Integration test helper")]
fn analyze(path: &str, slug: &str, source: &str) -> FileMetrics {
    let spec = registry()
        .get(&LanguageSlug::new(slug))
        .expect("pack language should exist");
    analyze_source(Utf8Path::new(path), spec, source).expect("sample should parse")
}

/// Each boundary example's bad/good pair scores cognitive 9 / nesting 3, then 4 / 1.
fn assert_boundary_cost_pair(file: &FileMetrics, names: Option<[&str; 2]>) {
    if let Some(names) = names {
        let actual: Vec<&str> = file.functions().iter().map(FunctionMetrics::name).collect();
        assert_eq!(actual, names);
    }
    let scores: Vec<(u64, u64)> = file
        .functions()
        .iter()
        .map(|func| (func.metrics().cognitive(), func.metrics().nesting()))
        .collect();
    assert_eq!(scores, [(9, 3), (4, 1)]);
}

#[test]
fn all_catalog_pack_queries_compile() {
    let reg = registry();
    let mut compiled_count = 0usize;
    for spec in reg.iter() {
        let compiled = spec.compiled().unwrap_or_else(|err| {
            panic!(
                "pack language `{}` should dlopen and compile its query: {err}",
                spec.slug()
            )
        });
        assert!(compiled.ts_language().abi_version() > 0);
        compiled_count += 1;
    }
    assert!(
        compiled_count >= Catalog::embedded().packs().len(),
        "expected at least {} compiled pack languages, got {compiled_count}",
        Catalog::embedded().packs().len()
    );
}

#[test]
fn boundary_cognitive_example_rust() {
    let source = r"
fn cost_bad(paid: bool, in_stock: bool, express: bool) -> i32 {
    if paid {
        if in_stock {
            if express {
                20
            } else {
                5
            }
        } else {
            0
        }
    } else {
        0
    }
}

fn cost_good(paid: bool, in_stock: bool, express: bool) -> i32 {
    if !paid || !in_stock {
        return 0;
    }
    if express {
        20
    } else {
        5
    }
}
";
    let file = analyze("cost.rs", "rust", source);
    assert_eq!(file.functions().len(), 2);

    let bad = &file.functions()[0];
    assert_eq!(bad.name(), "cost_bad");
    assert_eq!(bad.metrics().cognitive(), 9);
    assert_eq!(bad.metrics().cyclomatic(), 4);
    assert_eq!(bad.metrics().nesting(), 3);
    assert_eq!(bad.metrics().exits(), 1);

    let good = &file.functions()[1];
    assert_eq!(good.name(), "cost_good");
    assert_eq!(good.metrics().cognitive(), 4);
    assert_eq!(good.metrics().cyclomatic(), 4);
    assert_eq!(good.metrics().nesting(), 1);
    assert_eq!(good.metrics().exits(), 2);
}

#[test]
fn boundary_cognitive_example_typescript() {
    let source = r"
function costBad(paid: boolean, inStock: boolean, express: boolean): number {
  if (paid) {
    if (inStock) {
      if (express) {
        return 20;
      } else {
        return 5;
      }
    } else {
      return 0;
    }
  } else {
    return 0;
  }
}

const costGood = (paid: boolean, inStock: boolean, express: boolean): number => {
  if (!paid || !inStock) {
    return 0;
  }
  if (express) {
    return 20;
  } else {
    return 5;
  }
};
";
    let file = analyze("cost.ts", "typescript", source);
    assert_boundary_cost_pair(&file, Some(["costBad", "costGood"]));
}

#[test]
fn boundary_cognitive_example_python() {
    let source = r"
def cost_bad(paid: bool, in_stock: bool, express: bool) -> int:
    if paid:
        if in_stock:
            if express:
                return 20
            else:
                return 5
        else:
            return 0
    else:
        return 0

def cost_good(paid: bool, in_stock: bool, express: bool) -> int:
    if not paid or not in_stock:
        return 0
    if express:
        return 20
    else:
        return 5
";
    let file = analyze("cost.py", "python", source);
    assert_boundary_cost_pair(&file, None);
}

#[test]
fn boundary_cognitive_example_go() {
    let source = r"
package cost

func costBad(paid, inStock, express bool) int {
	if paid {
		if inStock {
			if express {
				return 20
			} else {
				return 5
			}
		} else {
			return 0
		}
	} else {
		return 0
	}
}

func costGood(paid, inStock, express bool) int {
	if !paid || !inStock {
		return 0
	}
	if express {
		return 20
	} else {
		return 5
	}
}
";
    let file = analyze("cost.go", "go", source);
    assert_boundary_cost_pair(&file, None);
}

#[test]
fn boundary_cognitive_example_swift() {
    let source = r"
func costBad(paid: Bool, inStock: Bool, express: Bool) -> Int {
    if paid {
        if inStock {
            if express {
                return 20
            } else {
                return 5
            }
        } else {
            return 0
        }
    } else {
        return 0
    }
}

func costGood(paid: Bool, inStock: Bool, express: Bool) -> Int {
    if !paid || !inStock {
        return 0
    }
    if express {
        return 20
    } else {
        return 5
    }
}
";
    let file = analyze("Cost.swift", "swift", source);
    assert_boundary_cost_pair(&file, Some(["costBad", "costGood"]));
}

#[test]
fn else_if_chains_do_not_double_nest_across_languages() {
    let rust = r"
fn classify(x: i32) -> i32 {
    if x < 0 {
        -1
    } else if x == 0 {
        0
    } else {
        1
    }
}
";
    let ts = r"
function classify(x: number): number {
  if (x < 0) {
    return -1;
  } else if (x === 0) {
    return 0;
  } else {
    return 1;
  }
}
";
    let py = r"
def classify(x: int) -> int:
    if x < 0:
        return -1
    elif x == 0:
        return 0
    else:
        return 1
";
    let go = r"
package p
func classify(x int) int {
	if x < 0 {
		return -1
	} else if x == 0 {
		return 0
	} else {
		return 1
	}
}
";
    let swift = r"
func classify(_ x: Int) -> Int {
    if x < 0 {
        return -1
    } else if x == 0 {
        return 0
    } else {
        return 1
    }
}
";
    let wgsl = r"
fn classify(x: i32) -> i32 {
    if x < 0 {
        return -1;
    } else if x == 0 {
        return 0;
    } else {
        return 1;
    }
}
";
    let glsl = r"
int classify(int x) {
    if (x < 0) {
        return -1;
    } else if (x == 0) {
        return 0;
    } else {
        return 1;
    }
}
";
    for (path, slug, src) in [
        ("c.rs", "rust", rust),
        ("c.ts", "typescript", ts),
        ("c.py", "python", py),
        ("c.go", "go", go),
        ("c.swift", "swift", swift),
        ("c.wgsl", "wgsl", wgsl),
        ("c.glsl", "glsl", glsl),
        ("c.hlsl", "hlsl", glsl),
        ("c.slang", "slang", glsl),
    ] {
        let file = analyze(path, slug, src);
        let func = &file.functions()[0];
        assert_eq!(func.metrics().cognitive(), 3, "cognitive for {path}");
        assert_eq!(func.metrics().nesting(), 1, "nesting for {path}");
        assert_eq!(
            func.metrics().npath(),
            &BigUint::from(3u8),
            "npath for {path}"
        );
    }
}

#[test]
fn godot_else_if_chains_do_not_double_nest() {
    let gdscript = r"
func classify(x: int) -> int:
    if x < 0:
        return -1
    elif x == 0:
        return 0
    else:
        return 1
";
    let gdshader = r"
int classify(int x) {
    if (x < 0) {
        return -1;
    } else if (x == 0) {
        return 0;
    } else {
        return 1;
    }
}
";
    for (path, slug, src) in [
        ("c.gd", "gdscript", gdscript),
        ("c.gdshader", "gdshader", gdshader),
    ] {
        let file = analyze(path, slug, src);
        let func = &file.functions()[0];
        assert_eq!(func.metrics().cognitive(), 3, "cognitive for {path}");
        assert_eq!(func.metrics().nesting(), 1, "nesting for {path}");
        assert_eq!(
            func.metrics().npath(),
            &BigUint::from(3u8),
            "npath for {path}"
        );
    }
}

#[test]
fn npath_multiplies_sequential_ifs_and_handles_u64_overflow() {
    let mut source = String::from("fn huge(x: i32) -> i32 {\n    let mut n = 0;\n");
    for i in 0..70 {
        writeln!(source, "    if x == {i} {{ n += 1; }}").expect("string write");
    }
    source.push_str("    n\n}\n");

    let file = analyze("huge.rs", "rust", &source);
    let expected = BigUint::from(1u8) << 70usize;
    assert_eq!(file.functions()[0].metrics().npath(), &expected);
}

#[test]
fn npath_sequential_three_ifs_vs_functional_pipeline() {
    let source = r"
fn imperative(items: &[i32]) -> i32 {
    let mut sum = 0;
    if items.len() > 0 { sum += 1; }
    if items.len() > 1 { sum += 2; }
    if items.len() > 2 { sum += 4; }
    sum
}

fn functional(items: &[i32]) -> i32 {
    items.iter().copied().filter(|x| *x > 0).map(|x| x * 2).sum()
}
";
    let file = analyze("pipe.rs", "rust", source);
    assert_eq!(file.functions()[0].metrics().npath(), &BigUint::from(8u8));
    assert_eq!(file.functions()[1].metrics().npath(), &BigUint::from(1u8));
    assert_eq!(file.functions()[1].metrics().cognitive(), 0);
}

#[test]
fn logical_operator_sequences_follow_sonar_rules() {
    let source = r"
fn same_ops(a: bool, b: bool, c: bool) -> bool {
    a && b && c
}

fn mixed_ops(a: bool, b: bool, c: bool) -> bool {
    a && b || c
}
";
    let file = analyze("logic.rs", "rust", source);
    assert_eq!(file.functions()[0].metrics().cognitive(), 1);
    assert_eq!(file.functions()[1].metrics().cognitive(), 2);
}

#[test]
fn match_counts_once_for_cognitive_complexity() {
    let source = r#"
fn label(n: u8) -> &'static str {
    match n {
        0 => "a",
        1 => "b",
        2 => "c",
        _ => "d",
    }
}
"#;
    let file = analyze("m.rs", "rust", source);
    assert_eq!(file.functions()[0].metrics().cognitive(), 1);
    assert_eq!(file.functions()[0].metrics().cyclomatic(), 4);
    assert_eq!(file.functions()[0].metrics().npath(), &BigUint::from(4u8));
}

fn assert_default_arms_ignored(cases: &[(&str, &str, &str)]) {
    for &(path, slug, src) in cases {
        let file = analyze(path, slug, src);
        assert!(!file.functions().is_empty(), "functions for {path}");
        for func in file.functions() {
            let name = func.name();
            assert_eq!(
                func.metrics().cognitive(),
                1,
                "cognitive for {name} in {path}"
            );
            assert_eq!(
                func.metrics().cyclomatic(),
                3,
                "cyclomatic for {name} in {path}"
            );
            assert_eq!(
                func.metrics().npath(),
                &BigUint::from(3u8),
                "npath for {name} in {path}"
            );
        }
    }
}

#[test]
fn default_arms_do_not_count_as_decisions_across_languages() {
    let c = r"
int label(int n) {
    switch (n) {
        case 0: return 0;
        case 1: return 1;
        default: return 2;
    }
}
";
    let java = r"
class Labels {
    int label(int n) {
        switch (n) {
            case 0: return 0;
            case 1: return 1;
            default: return 2;
        }
    }

    int arrow(int n) {
        return switch (n) {
            case 0 -> 0;
            case 1 -> 1;
            default -> 2;
        };
    }
}
";
    let zig = r"
fn label(n: u8) u8 {
    return switch (n) {
        0 => 0,
        1 => 1,
        else => 2,
    };
}

fn inline_label(n: u8) u8 {
    return switch (n) {
        0 => 0,
        1 => 1,
        inline else => 2,
    };
}
";
    let py = r"
def label(n):
    match n:
        case 0:
            return 0
        case 1:
            return 1
        case _:  # anything else
            return 2

def inline_suite(n):
    match n:
        case 0: return 0
        case 1: return 1
        case _: return 2
";
    let gd = r"
func label(n: int) -> int:
    match n:
        0:
            return 0
        1:
            return 1
        _:
            return 2
";
    assert_default_arms_ignored(&[
        ("d.c", "c", c),
        ("D.java", "java", java),
        ("d.zig", "zig", zig),
        ("d.py", "python", py),
        ("d.gd", "gdscript", gd),
    ]);
}

#[test]
fn shader_default_arms_do_not_count_as_decisions() {
    let wgsl = r"
fn label(n: u32) -> u32 {
    switch n {
        case 0u: { return 0u; }
        case 1u: { return 1u; }
        default: { return 2u; }
    }
}

fn case_default(n: u32) -> u32 {
    switch n {
        case 0u: { return 0u; }
        case 1u: { return 1u; }
        case default: { return 2u; }
    }
}
";
    let c_like = r"
int label(int n) {
    switch (n) {
        case 0: return 0;
        case 1: return 1;
        default: return 2;
    }
}
";
    assert_default_arms_ignored(&[
        ("d.wgsl", "wgsl", wgsl),
        ("d.glsl", "glsl", c_like),
        ("d.hlsl", "hlsl", c_like),
        ("d.slang", "slang", c_like),
        ("d.gdshader", "gdshader", c_like),
    ]);
}

#[test]
fn gdscript_counts_constructors_matches_lambdas_and_control_flow() {
    let source = r"
extends Node

#region helpers
class Inner:
    static func clamp_sign(x: int) -> int:
        return 1 if x > 0 else -1
#endregion

func _init(n: int) -> void:
    match n:
        0:
            pass
        1, _:
            pass
        _, 2:
            pass
        _ when n < 0:
            pass
        _:
            pass

func check(x: int, active: bool) -> int:
    if x < 0 or not active:
        return -1
    elif x == 0 && active:
        return 0
    for i in range(x):
        while i > 2 and active:
            return i
    return 1

func filter_positive(items: Array) -> Array:
    return items.filter(func(v):
        if v > 0:
            return true
        return false
    )
";
    let file = analyze("sample.gd", "gdscript", source);
    let names: Vec<&str> = file.functions().iter().map(FunctionMetrics::name).collect();
    assert_eq!(names, ["clamp_sign", "_init", "check", "filter_positive"]);

    // Inner static helper with ternary conditional_expression
    let helper = &file.functions()[0];
    assert_eq!(helper.metrics().cognitive(), 1);
    assert_eq!(helper.metrics().cyclomatic(), 2);
    assert_eq!(helper.metrics().exits(), 1);

    // _init match: `0:`, `1, _:`, `_, 2:`, `_ when n < 0:` (arm + guard); bare `_:` adds nothing.
    let init = &file.functions()[1];
    // match (+1) + nested `when` guard (+2) = 3
    assert_eq!(init.metrics().cognitive(), 3);
    // 1 + 4 arms + 1 guard = 6
    assert_eq!(init.metrics().cyclomatic(), 6);
    assert_eq!(init.metrics().nesting(), 2);

    // check: if (+1) + or (+1) + elif (+1) + && (+1) + for (+1) + while (+2) + and (+1) = 8
    let check = &file.functions()[2];
    assert_eq!(check.metrics().cognitive(), 8);
    // 1 + if + or + elif + && + for + while + and = 8
    assert_eq!(check.metrics().cyclomatic(), 8);
    assert_eq!(check.metrics().nesting(), 2);
    assert_eq!(check.metrics().exits(), 4);

    // filter_positive: lambda increases nesting without adding cyclomatic to outer fn.
    let filter = &file.functions()[3];
    // if inside lambda at depth 2 -> +2
    assert_eq!(filter.metrics().cognitive(), 2);
    assert_eq!(filter.metrics().cyclomatic(), 2);
    assert_eq!(filter.metrics().nesting(), 2);
}

#[test]
fn gdscript_counts_inline_property_accessors() {
    let source = r"
var road: Node:
    set(value):
        if road:
            road.queue_free()
        road = value
        if road:
            road.show()

var closed: bool:
    get:
        return curve != null and curve.closed
    set(value):
        if curve:
            curve.closed = value

var delegated: int: set = _set_delegated

func _set_delegated(v: int) -> void:
    delegated = v
";
    let file = analyze("props.gd", "gdscript", source);
    let names: Vec<&str> = file.functions().iter().map(FunctionMetrics::name).collect();
    assert_eq!(names, ["road", "closed", "closed", "_set_delegated"]);

    let road_set = &file.functions()[0];
    assert_eq!(road_set.metrics().cognitive(), 2);
    assert_eq!(road_set.metrics().cyclomatic(), 3);

    let closed_get = &file.functions()[1];
    assert_eq!(closed_get.metrics().cognitive(), 1);
    assert_eq!(closed_get.metrics().cyclomatic(), 2);
    assert_eq!(closed_get.metrics().exits(), 1);

    let closed_set = &file.functions()[2];
    assert_eq!(closed_set.metrics().cognitive(), 1);
    assert_eq!(closed_set.metrics().cyclomatic(), 2);

    let delegated = &file.functions()[3];
    assert_eq!(delegated.metrics().cognitive(), 0);
    assert_eq!(delegated.metrics().cyclomatic(), 1);
}

/// Names with cognitive and cyclomatic scores, in source order.
fn function_scores(file: &FileMetrics) -> Vec<(&str, u64, u64)> {
    file.functions()
        .iter()
        .map(|func| {
            (
                func.name(),
                func.metrics().cognitive(),
                func.metrics().cyclomatic(),
            )
        })
        .collect()
}

#[test]
fn csharp_and_razor_count_property_accessors_with_bodies() {
    let members = r"
    public int Auto { get; set; }
    public int InitOnly { get; init; }
    public int Seeded { get; } = 3;
    public int Arrow => ready ? 1 : 2;
    public int Block
    {
        get { if (ready) return 1; return 2; }
        set { if (value > 0 && ready) count = value; }
    }
    public int Expr { get => ready ? 1 : 2; init => count = value > 0 ? value : 0; }
    public int this[int i] { get { return i > 0 ? 1 : 0; } }
    public int this[string s] => s == null ? 0 : 1;
";
    let csharp = format!(
        "class C {{{members}}}\ninterface I {{ int P {{ get; set; }} }}\n\
         abstract class K {{ public abstract int Q {{ get; }} }}\n"
    );
    let razor = format!("<p>@Arrow</p>\n@code {{{members}}}\n");
    let expected = [
        ("Arrow", 1, 2),
        ("Block", 1, 2),
        ("Block", 2, 3),
        ("Expr", 1, 2),
        ("Expr", 1, 2),
        ("this", 1, 2),
        ("this", 1, 2),
    ];
    for (path, slug, source) in [("C.cs", "csharp", &csharp), ("C.razor", "razor", &razor)] {
        let file = analyze(path, slug, source);
        assert_eq!(function_scores(&file), expected, "{slug}");
    }
}

#[test]
fn kotlin_counts_property_accessors_with_bodies() {
    let source = r"
abstract class C {
    val stored: Int = 1
    abstract val pending: Int
    var hidden: Int = 0
        private set
    val Int.doubled: Int get() = if (this > 0) this * 2 else 0
    var guarded: Int
        get() {
            if (ready) return 1
            return 2
        }
        set(value) {
            if (value > 0 && ready) field = value
        }
}
";
    let file = analyze("C.kt", "kotlin", source);
    assert_eq!(
        function_scores(&file),
        [("doubled", 2, 2), ("guarded", 1, 2), ("guarded", 2, 3)]
    );
}

#[test]
fn swift_counts_computed_properties_and_observers() {
    let source = r"
protocol P { var required: Int { get set } }
struct S {
    var stored: Int = 1
    var implicit: Int { if ready { return 1 }; return 2 }
    var explicit: Int {
        get { if ready { return 1 }; return 2 }
        set { if newValue > 0 && ready { count = newValue } }
    }
    var observed: Int = 0 {
        willSet { if newValue > 0 { log(newValue) } }
        didSet { log(oldValue) }
    }
    subscript(i: Int) -> Int { i > 0 ? 1 : 0 }
}
";
    let file = analyze("S.swift", "swift", source);
    assert_eq!(
        function_scores(&file),
        [
            ("implicit", 1, 2),
            ("explicit", 1, 2),
            ("explicit", 2, 3),
            ("observed", 1, 2),
            ("observed", 0, 1),
            ("subscript", 1, 2),
        ]
    );
}

#[test]
fn gdshader_counts_discard_ternary_and_control_flow() {
    let source = r"
shader_type spatial;
render_mode unshaded;

uniform float cutoff : hint_range(0.0, 1.0) = 0.1;

float pick(float a, float b, bool flag) {
    return flag ? a : b;
}

void fragment() {
    if (ALPHA < cutoff || !FRONT_FACING) {
        discard;
    }
    float sum = 0.0;
    int i = 0;
    while (i < 4) {
        if (i > 2 && FRONT_FACING) {
            sum += 1.0;
        }
        i++;
    }
    ALBEDO = vec3(pick(sum, 0.0, true));
}
";
    let file = analyze("shade.gdshader", "gdshader", source);
    let names: Vec<&str> = file.functions().iter().map(FunctionMetrics::name).collect();
    assert_eq!(names, ["pick", "fragment"]);

    let pick = &file.functions()[0];
    assert_eq!(pick.metrics().cognitive(), 1);
    assert_eq!(pick.metrics().cyclomatic(), 2);
    assert_eq!(pick.metrics().exits(), 1);

    let frag = &file.functions()[1];
    // if (+1) + || (+1) + while (+1) + nested if (+2) + && (+1) = 6
    assert_eq!(frag.metrics().cognitive(), 6);
    // 1 + if + || + while + if + && = 6
    assert_eq!(frag.metrics().cyclomatic(), 6);
    assert_eq!(frag.metrics().nesting(), 2);
    // discard (early exit) + implicit fallthrough return = 2
    assert_eq!(frag.metrics().exits(), 2);

    // Also verify `.gdshaderinc` extension and `for` loop parsing.
    // Upstream tree-sitter-gdshader v0.4.0 parses a `for` loop's `{ ... }` body as a sibling
    // compound_statement (`prec.left` + `optional($.statement)`), so cyclomatic/exits are exact
    // while cognitive/nesting do not nest the body under `for`.
    let for_src = r"
vec4 shade(float alpha, bool active, int n) {
    if (alpha < 0.1 || !active) {
        discard;
    }
    float sum = 0.0;
    for (int i = 0; i < n; i++) {
        if (i > 2) {
            sum += 1.0;
        }
    }
    return vec4(sum, 0.0, 0.0, 1.0);
}
";
    let inc_file = analyze("shade.gdshaderinc", "gdshader", for_src);
    assert_eq!(inc_file.functions().len(), 1);
    let shade = &inc_file.functions()[0];
    assert_eq!(shade.metrics().cyclomatic(), 5);
    assert_eq!(shade.metrics().exits(), 2);
    assert_eq!(shade.metrics().cognitive(), 4);
    assert_eq!(shade.metrics().nesting(), 1);
}

#[test]
fn powershell_default_arm_does_not_count_as_decision() {
    let source = r"
function Get-Label {
    param([int]$N)
    switch ($N) {
        0 { return 0 }
        1 { return 1 }
        Default { return 2 }
    }
}
";
    assert_default_arms_ignored(&[("d.ps1", "powershell", source)]);

    let string_default = r#"
function Get-Kind {
    param([string]$Name)
    switch ($Name) {
        "a" { return 1 }
        "default" { return 2 }
        default { return 0 }
    }
}
"#;
    let file = analyze("k.ps1", "powershell", string_default);
    assert_eq!(file.functions().len(), 1);
    let func = &file.functions()[0];
    assert_eq!(func.name(), "Get-Kind");
    // switch (+1) cognitive; 1 + "a" + "default" = 3 cyclomatic (bare default ignored)
    assert_eq!(func.metrics().cognitive(), 1);
    assert_eq!(func.metrics().cyclomatic(), 3);
}

#[test]
fn powershell_measures_control_flow_and_errors() {
    let source = r#"
<#
.SYNOPSIS
    Sample PowerShell metrics test.
#>
function Test-ElseIfChain {
    [CmdletBinding()]
    param([int]$Code, [switch]$Strict)
    if ($Code -eq 1 -and -not $Strict) {
        return "one"
    }
    elseif ($Code -eq 2 -or $Code -eq 3) {
        return "two-or-three"
    }
    elseif ($Code -eq 4 -AND $Strict) {
        return "four"
    }
    else {
        throw "unexpected"
    }
}

function Test-LoopsAndLabels {
    param([int[]]$Items)
    $sum = 0
    for ($i = 0; $i -lt $Items.Length; $i++) { $sum += $Items[$i] }
    :outer foreach ($item in $Items) {
        $j = 0
        while ($j -lt $item) {
            if ($j -eq 5) { break :outer }
            $j++
        }
    }
    do { $sum-- } until ($sum -le 0)
    return $sum
}

function Test-TryCatchTrap {
    trap [System.IO.IOException] { return "trapped" }
    try { Get-Content "missing.txt" -ErrorAction Stop }
    catch [System.IO.FileNotFoundException] { return "not-found" }
    catch { exit 1 }
    finally {
        # cleanup comment
        Write-Verbose "done"
    }
}
"#;
    let file = analyze("flow.psm1", "powershell", source);
    let names: Vec<&str> = file.functions().iter().map(FunctionMetrics::name).collect();
    assert_eq!(
        names,
        [
            "Test-ElseIfChain",
            "Test-LoopsAndLabels",
            "Test-TryCatchTrap"
        ]
    );
    // Block comment (4 lines) + inline comment (1 line)
    assert_eq!(file.comment_lines(), 5);

    let elseif_fn = &file.functions()[0];
    // if (1) + -and (1) + elseif (1) + -or (1) + elseif (1) + -AND (1) + else (1) = 7
    assert_eq!(elseif_fn.metrics().cognitive(), 7);
    assert_eq!(elseif_fn.metrics().cyclomatic(), 7);
    // elseif chain must not double-nest
    assert_eq!(elseif_fn.metrics().nesting(), 1);
    assert_eq!(elseif_fn.metrics().exits(), 5);

    let loops_fn = &file.functions()[1];
    // for (1) + foreach (1) + while (2) + if (3) + labeled break (1) + do..until (1) = 9
    assert_eq!(loops_fn.metrics().cognitive(), 9);
    assert_eq!(loops_fn.metrics().cyclomatic(), 6);
    assert_eq!(loops_fn.metrics().nesting(), 3);

    let try_fn = &file.functions()[2];
    // trap (1) + typed catch (1) + bare catch (1) = 3; finally ignored
    assert_eq!(try_fn.metrics().cognitive(), 3);
    assert_eq!(try_fn.metrics().cyclomatic(), 4);
    assert_eq!(try_fn.metrics().nesting(), 1);
    assert_eq!(try_fn.metrics().exits(), 4);
}

#[test]
fn powershell_measures_logical_ops_filters_and_classes() {
    let source = r"
function Test-LogicalOps {
    param($Obj, $A, $B, $C)
    $x = $A -and $B -and $C
    $y = $A -and $B -or $C
    $Obj.Check($A -and $B -or $C)
    $z = $A -xor $B
    return $x
}

filter Select-Positive {
    if ($_ -gt 0) { $_ }
}

class Greeter {
    [string]$Name

    Greeter([string]$name) {
        $this.Name = $name
    }

    [string] Greet([bool]$Loud) {
        if ($Loud) { return $this.Name.ToUpper() }
        return $this.Name
    }
}
";
    let file = analyze("types.psm1", "powershell", source);
    let names: Vec<&str> = file.functions().iter().map(FunctionMetrics::name).collect();
    assert_eq!(
        names,
        ["Test-LogicalOps", "Select-Positive", "Greeter", "Greet"]
    );

    let logical_fn = &file.functions()[0];
    // ($A -and $B -and $C): cog 1, cyc 2
    // ($A -and $B -or $C): cog 2, cyc 2
    // $Obj.Check($A -and $B -or $C): cog 2, cyc 2
    // -xor ignored
    assert_eq!(logical_fn.metrics().cognitive(), 5);
    assert_eq!(logical_fn.metrics().cyclomatic(), 7);

    let filter_fn = &file.functions()[1];
    assert_eq!(filter_fn.metrics().cognitive(), 1);
    assert_eq!(filter_fn.metrics().cyclomatic(), 2);

    let ctor = &file.functions()[2];
    assert_eq!(ctor.metrics().cognitive(), 0);
    assert_eq!(ctor.metrics().cyclomatic(), 1);

    let greet = &file.functions()[3];
    assert_eq!(greet.metrics().cognitive(), 1);
    assert_eq!(greet.metrics().cyclomatic(), 2);
}

#[test]
fn shader_languages_count_discard_and_control_flow() {
    let wgsl = r"
@fragment
fn shade(alpha: f32, active: bool, n: i32) -> vec4f {
    if alpha < 0.1 || !active {
        discard;
    }
    var sum = 0.0;
    for (var i = 0; i < n; i++) {
        if i > 2 {
            sum += 1.0;
        }
    }
    return vec4f(sum, 0.0, 0.0, 1.0);
}
";
    let glsl = r"
#version 450
vec4 shade(float alpha, bool active, int n) {
    if (alpha < 0.1 || !active) {
        discard;
    }
    float sum = 0.0;
    for (int i = 0; i < n; i++) {
        if (i > 2) {
            sum += 1.0;
        }
    }
    return vec4(sum, 0.0, 0.0, 1.0);
}
";
    let hlsl = r"
float4 shade(float alpha, bool active, int n) : SV_Target {
    if (alpha < 0.1 || !active) {
        discard;
    }
    float sum = 0.0;
    for (int i = 0; i < n; i++) {
        if (i > 2) {
            sum += 1.0;
        }
    }
    return float4(sum, 0.0, 0.0, 1.0);
}
";
    for (path, slug, src) in [
        ("shade.wgsl", "wgsl", wgsl),
        ("shade.frag", "glsl", glsl),
        ("shade.hlsl", "hlsl", hlsl),
        ("shade.slang", "slang", hlsl),
    ] {
        let file = analyze(path, slug, src);
        assert_eq!(file.functions().len(), 1, "functions for {path}");
        let func = &file.functions()[0];
        assert_eq!(func.name(), "shade", "name for {path}");
        // if (+1) + || (+1) + for (+1) + nested if (+2) = 5
        assert_eq!(func.metrics().cognitive(), 5, "cognitive for {path}");
        // 1 + if + || + for + if = 5
        assert_eq!(func.metrics().cyclomatic(), 5, "cyclomatic for {path}");
        assert_eq!(func.metrics().nesting(), 2, "nesting for {path}");
        // discard + return = 2
        assert_eq!(func.metrics().exits(), 2, "exits for {path}");
    }
}

#[test]
fn python_wildcard_with_guard_or_siblings_is_not_a_default_arm() {
    let source = r"
def guarded(n):
    match n:
        case _ if n > 0:
            return 1
        case _:
            return 0

def sequence(p):
    match p:
        case 1, _:
            return 1
        case _:
            return 0

def wildcard_first_sequence(p):
    match p:
        case _, 1:
            return 1
        case _:
            return 0

def singleton_sequence(p):
    match p:
        case _,:
            return 1
        case _:
            return 0
";
    let file = analyze("w.py", "python", source);
    // The guarded wildcard is an arm plus its `if` guard; the bare `_` adds nothing.
    assert_eq!(file.functions()[0].metrics().cyclomatic(), 3);
    // `case 1, _:` matches a two-item sequence, so it is a real arm.
    assert_eq!(file.functions()[1].metrics().cyclomatic(), 2);
    // `case _, 1:` starts with `_` but still matches a two-item sequence.
    assert_eq!(file.functions()[2].metrics().cyclomatic(), 2);
    // `case _,:` (trailing comma) matches a one-item sequence, not arbitrary values.
    assert_eq!(file.functions()[3].metrics().cyclomatic(), 2);
}

/// Each sample has a `guarded` function whose `_` arm has a guard and a `plain` function
/// whose `_` arm has none. Only the guarded wildcard is a decision: 3 vs 2 cyclomatic.
fn assert_guarded_wildcard_is_an_arm(cases: &[(&str, &str, &str)]) {
    for &(path, slug, src) in cases {
        let file = analyze(path, slug, src);
        let scores: Vec<u64> = file
            .functions()
            .iter()
            .map(|func| func.metrics().cyclomatic())
            .collect();
        assert_eq!(scores, [3, 2], "guarded, plain cyclomatic in {path}");
        let names: Vec<&str> = file.functions().iter().map(FunctionMetrics::name).collect();
        assert_eq!(names, ["guarded", "plain"], "function names in {path}");
    }
}

#[test]
fn guarded_wildcard_arms_are_not_default_arms_rust_scala_baml() {
    let rust = r"
fn guarded(n: i32) -> i32 {
    match n {
        0 => 0,
        _ if n > 0 => 1,
        _ => 2,
    }
}

fn plain(n: i32) -> i32 {
    match n {
        0 => 0,
        _ => 2,
    }
}
";
    let scala = r"
object Labels {
  def guarded(n: Int): Int = n match {
    case 0 => 0
    case _ if n > 0 => 1
    case _ => 2
  }

  def plain(n: Int): Int = n match {
    case 0 => 0
    case _ => 2
  }
}
";
    let scala_indented = r"
object Labels:
  def guarded(n: Int): Int = n match
    case 0 => 0
    case _ if n > 0 => 1
    case _ => 2

  def plain(n: Int): Int = n match
    case 0 => 0
    case _ => 2
";
    let baml = r"
function guarded(n: int) -> int {
  match (n) {
    0 => 0,
    _ if n > 0 => 1,
    _ => 2,
  }
}

function plain(n: int) -> int {
  match (n) {
    0 => 0,
    _ => 2,
  }
}
";
    assert_guarded_wildcard_is_an_arm(&[
        ("g.rs", "rust", rust),
        ("g.scala", "scala", scala),
        ("gi.scala", "scala", scala_indented),
        ("g.baml", "baml", baml),
    ]);
}

#[test]
fn guarded_wildcard_arms_are_not_default_arms_ocaml_haskell() {
    let ocaml = r"
let guarded n = match n with
  | 0 -> 0
  | _ when n > 0 -> 1
  | _ -> 2

let plain n = match n with
  | 0 -> 0
  | _ -> 2
";
    let ocaml_function = r"
let guarded = function
  | 0 -> 0
  | _ when true -> 1
  | _ -> 2

let plain = function
  | 0 -> 0
  | _ -> 2
";
    let haskell = r"
guarded n = case n of
  0 -> 0
  _ | n > 0 -> 1
  _ -> 2

plain n = case n of
  0 -> 0
  _ | otherwise -> 2
";
    assert_guarded_wildcard_is_an_arm(&[
        ("g.ml", "ocaml", ocaml),
        ("gf.ml", "ocaml", ocaml_function),
        ("G.hs", "haskell", haskell),
    ]);
}

#[test]
fn guarded_wildcard_arms_are_not_default_arms_csharp_razor_dart() {
    let csharp = r"
class Labels {
    int guarded(int n) => n switch {
        0 => 0,
        _ when n > 0 => 1,
        _ => 2,
    };

    int plain(int n) => n switch {
        0 => 0,
        _ => 2,
    };
}
";
    let razor = r"
@code {
    int guarded(int n) => n switch {
        0 => 0,
        _ when n > 0 => 1,
        _ => 2,
    };

    int plain(int n) => n switch {
        0 => 0,
        _ => 2,
    };
}
";
    let dart = r"
int guarded(int n) => switch (n) {
  0 => 0,
  _ when n > 0 => 1,
  _ => 2,
};

int plain(int n) => switch (n) {
  0 => 0,
  _ => 2,
};
";
    assert_guarded_wildcard_is_an_arm(&[
        ("G.cs", "csharp", csharp),
        ("G.razor", "razor", razor),
        ("g.dart", "dart", dart),
    ]);
}

#[test]
fn rust_cfg_test_module_functions_are_analyzed_like_other_functions() {
    let source = r"
fn prod(x: i32) -> i32 {
    if x > 0 { x } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn complicated_test() {
        for i in 0..10 {
            if i % 2 == 0 {
                if i > 4 {
                    assert!(prod(i) > 0);
                }
            }
        }
    }
}
";
    let file = analyze("src/lib.rs", "rust", source);
    let report = RepoReport::from_files(vec![file]);
    assert_eq!(report.functions(), 2);
    assert_eq!(report.cognitive().max(), "6");
}

#[test]
fn config_can_override_pack_language_query() {
    let dir = tempfile::tempdir().expect("tempdir");
    let query_path = dir.path().join("custom-rust.scm");
    std::fs::write(
        &query_path,
        "(function_item name: (identifier) @function.name) @function\n",
    )
    .expect("write query");

    // A mixed-case key still names the installed `rust` language.
    let config_path = dir.path().join(".bp.toml");
    std::fs::write(
        &config_path,
        "[languages.Rust]\nquery = \"custom-rust.scm\"\n",
    )
    .expect("write config");

    let mut reg = support::pack_registry(&["rust"]).expect("rust pack");
    let cfg_utf8 = camino::Utf8PathBuf::from_path_buf(config_path).expect("utf8 path");
    apply_config_file(&mut reg, &cfg_utf8).expect("config override should succeed");

    let spec = reg
        .get(&LanguageSlug::new("rust"))
        .expect("rust still registered");
    let file = analyze_source(
        Utf8Path::new("x.rs"),
        spec,
        "fn f(x: i32) -> i32 { if x > 0 { 1 } else { 0 } }",
    )
    .expect("parse");
    // Custom minimal query has no branch captures, proving the override took effect.
    assert_eq!(file.functions().len(), 1);
    assert_eq!(file.functions()[0].metrics().cognitive(), 0);
}

#[test]
fn overview_and_json_rendering_format_cleanly() {
    let source = r"
fn alpha(x: i32) -> i32 {
    if x > 0 {
        if x > 10 {
            return x;
        }
    }
    0
}
";
    let file = analyze("src/alpha.rs", "rust", source);
    let report = RepoReport::from_files(vec![file]);
    let empty = RepoReport::from_files(Vec::new());

    let render_to_string = |report: &RepoReport, view: ViewMode, format: OutputFormat| {
        let mut out = Vec::new();
        render::report(
            report,
            RenderOptions::new(view, format, MetricKind::Cognitive, None),
            &mut out,
        )
        .expect("render should succeed");
        String::from_utf8(out).expect("utf8")
    };

    insta::assert_snapshot!(
        "overview_text",
        render_to_string(&report, ViewMode::Overview, OutputFormat::Text)
    );
    insta::assert_snapshot!(
        "functions_json",
        render_to_string(&report, ViewMode::Functions, OutputFormat::Json)
    );
    insta::assert_snapshot!(
        "empty_overview_text",
        render_to_string(&empty, ViewMode::Overview, OutputFormat::Text)
    );
    insta::assert_snapshot!(
        "empty_overview_json",
        render_to_string(&empty, ViewMode::Overview, OutputFormat::Json)
    );
}

#[test]
fn overview_shows_large_npath_with_commas_and_no_total_or_average() {
    // Ten sequential `if`s give 2^10 = 1,024 paths. A sum or mean of NPath values is
    // dominated by the largest one, so both cells read `-`.
    let body = "if x > 0 { y += 1; }\n".repeat(10);
    let source = format!("fn f(x: i32) -> i32 {{\nlet mut y = 0;\n{body}y\n}}\n");
    let file = analyze("src/a.rs", "rust", &source);
    let report = RepoReport::from_files(vec![file]);
    let mut out = Vec::new();
    let options = RenderOptions::new(
        ViewMode::Overview,
        OutputFormat::Text,
        MetricKind::Cognitive,
        None,
    )
    .with_color(ColorPreference::Never);
    render::report(&report, options, &mut out).expect("render");
    let text = String::from_utf8(out).expect("utf8");

    let npath_row: Vec<&str> = text
        .lines()
        .find(|line| line.trim_start().starts_with("npath"))
        .expect("npath row")
        .split_whitespace()
        .collect();
    assert_eq!(
        npath_row,
        [
            "npath",
            "-",
            "-",
            "1,024",
            "1,024",
            "1,024",
            "f",
            "src/a.rs:1"
        ]
    );
}

#[test]
fn non_utf8_source_bytes_parse_cleanly() {
    let spec = registry()
        .get(&LanguageSlug::new("python"))
        .expect("python pack");
    // Latin-1 comment byte 0xe9 ("café") is invalid UTF-8 but valid raw source bytes.
    let bytes = b"# caf\xe9\ndef check(x):\n    if x > 0:\n        return 1\n    return 0\n";
    let file = analyze_bytes(Utf8Path::new("legacy.py"), spec, bytes).expect("parse bytes");
    assert_eq!(file.functions().len(), 1);
    assert_eq!(file.functions()[0].name(), "check");
    assert_eq!(file.functions()[0].metrics().cognitive(), 1);
    assert_eq!(file.lines(), 5);
}

#[test]
fn parallel_walk_respects_exclude_glob_overrides() {
    let dir = tempfile::tempdir().expect("tempdir");
    let src_dir = dir.path().join("src");
    let vendor_dir = dir.path().join("vendor");
    std::fs::create_dir_all(&src_dir).expect("mkdir src");
    std::fs::create_dir_all(&vendor_dir).expect("mkdir vendor");

    std::fs::write(src_dir.join("keep.rs"), "fn kept(x: i32) -> i32 { x }\n").expect("write");
    std::fs::write(
        vendor_dir.join("skip.rs"),
        "fn skipped(x: i32) -> i32 { if x > 0 { 1 } else { 0 } }\n",
    )
    .expect("write");

    let reg = registry();
    let root = Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).expect("utf8 path");
    let options = WalkOptions::new(HashSet::new()).with_globs(vec![String::from("!vendor/**")]);

    let report = analyze_paths(&[root], reg, &options).expect("walk");
    assert_eq!(report.files(), 1);
    assert_eq!(report.functions(), 1);
    assert_eq!(
        report.cognitive().worst().map(WorstFunction::name),
        Some("kept")
    );
}

#[test]
fn config_exclude_is_rooted_at_config_dir_and_yields_to_explicit_paths() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).expect("utf8 path");
    std::fs::create_dir_all(root.join("lib/vendor")).expect("mkdir lib/vendor");
    std::fs::create_dir_all(root.join("vendor")).expect("mkdir vendor");
    std::fs::write(root.join("lib/keep.rs"), "fn kept() {}\n").expect("write");
    std::fs::write(root.join("lib/vendor/skip.rs"), "fn skipped() {}\n").expect("write");
    // Not under `lib/`, so the anchored pattern must leave it alone.
    std::fs::write(root.join("vendor/other.rs"), "fn other() {}\n").expect("write");
    std::fs::write(root.join(".bp.toml"), "exclude = [\"lib/vendor/\"]\n").expect("write");

    // Walk from a subdirectory: the pattern is relative to `.bp.toml`, not the walk root.
    let lib = root.join("lib");
    let config = load_config(&lib, None).expect("load config");
    let options = WalkOptions::new(HashSet::new()).with_excludes(config.excludes().to_vec());
    let names = |paths: &[Utf8PathBuf]| -> Vec<String> {
        let report = analyze_paths(paths, registry(), &options).expect("walk");
        let mut names: Vec<String> = report
            .file_metrics()
            .iter()
            .flat_map(FileMetrics::functions)
            .map(|f| f.name().to_owned())
            .collect();
        names.sort();
        names
    };

    assert_eq!(names(std::slice::from_ref(&lib)), ["kept"]);
    assert_eq!(names(std::slice::from_ref(&root)), ["kept", "other"]);
    assert_eq!(names(&[root.join("lib/vendor")]), ["skipped"]);
}

#[test]
fn color_preference_controls_ansi_escape_sequences() {
    let file = analyze(
        "src/a.rs",
        "rust",
        "fn alpha(x: i32) -> i32 { if x > 0 { 1 } else { 0 } }",
    );
    let report = RepoReport::from_files(vec![file]);

    let mut plain = Vec::new();
    render::report(
        &report,
        RenderOptions::new(
            ViewMode::Overview,
            OutputFormat::Text,
            MetricKind::Cognitive,
            None,
        )
        .with_color(ColorPreference::Never),
        &mut plain,
    )
    .expect("plain render");
    assert!(!String::from_utf8_lossy(&plain).contains('\x1b'));

    let mut colored = Vec::new();
    render::report(
        &report,
        RenderOptions::new(
            ViewMode::Overview,
            OutputFormat::Text,
            MetricKind::Cognitive,
            None,
        )
        .with_color(ColorPreference::Always),
        &mut colored,
    )
    .expect("ansi render");
    assert!(String::from_utf8_lossy(&colored).contains('\x1b'));
}

#[test]
fn top_tier_packs_measure_functions_and_control_flow() {
    let cuda = r"
__global__ void scale(float* data, int n, bool active) {
    if (!active || n <= 0) {
        return;
    }
    for (int i = 0; i < n; i++) {
        if (data[i] > 0.0f) {
            data[i] *= 2.0f;
        }
    }
}
";
    let objc = r"
@implementation Counter
- (int)scale:(int)n active:(BOOL)active {
    if (!active || n <= 0) {
        return 0;
    }
    int total = 0;
    for (int i = 0; i < n; i++) {
        if (i > 2) {
            total += i;
        }
    }
    return total;
}
@end
";
    let odin = r"
package main

scale :: proc(n: int, active: bool) -> int {
    if !active || n <= 0 {
        return 0
    }
    total := 0
    for i := 0; i < n; i += 1 {
        if i > 2 {
            total += i
        }
    }
    return total
}
";
    let starlark = r"
def scale(n, active):
    if not active or n <= 0:
        return 0
    total = 0
    for i in range(n):
        if i > 2:
            total += i
    return total
";
    let luau = r"
local function scale(n: number, active: boolean): number
    if not active or n <= 0 then
        return 0
    end
    local total = 0
    for i = 1, n do
        if i > 2 then
            total += i
        end
    end
    return total
end
";
    for (path, slug, src) in [
        ("kernel.cu", "cuda", cuda),
        ("Counter.m", "objc", objc),
        ("main.odin", "odin", odin),
        ("rules.bzl", "starlark", starlark),
        ("script.luau", "luau", luau),
    ] {
        let file = analyze(path, slug, src);
        assert_eq!(file.functions().len(), 1, "functions for {path}");
        let func = &file.functions()[0];
        assert_eq!(func.name(), "scale", "name for {path}");
        // if (+1) + || (+1) + for (+1) + nested if (+2) = 5
        assert_eq!(func.metrics().cognitive(), 5, "cognitive for {path}");
        assert_eq!(func.metrics().cyclomatic(), 5, "cyclomatic for {path}");
        assert_eq!(func.metrics().nesting(), 2, "nesting for {path}");
    }
}

#[test]
fn svelte_and_vue_inject_javascript_and_typescript_scripts() {
    let svelte = r#"<script lang="ts">
function compute(x: number, active: boolean): number {
  if (!active || x < 0) {
    return 0;
  }
  return x > 10 ? 10 : x;
}
</script>

<style lang="scss">
.ignored { color: red; }
</style>

<div>{compute(5, true)}</div>
"#;
    let vue = r#"<script setup lang="ts">
function compute(x: number, active: boolean): number {
  if (!active || x < 0) {
    return 0;
  }
  return x > 10 ? 10 : x;
}
</script>

<script>
function helper(flag) {
  if (flag) {
    return 1;
  }
  return 0;
}
</script>

<template><div>{{ compute(5, true) }}</div></template>
"#;
    let reg = registry();

    let svelte_spec = reg.get(&LanguageSlug::new("svelte")).expect("svelte pack");
    let svelte_file =
        analyze_source_in_registry(Utf8Path::new("App.svelte"), svelte_spec, svelte, reg)
            .expect("analyze svelte");
    assert_eq!(svelte_file.language(), "svelte");
    assert_eq!(svelte_file.functions().len(), 1);
    let func = &svelte_file.functions()[0];
    assert_eq!(func.name(), "compute");
    assert_eq!(func.line(), 2);
    assert_eq!(func.end_line(), 7);
    assert_eq!(func.metrics().cognitive(), 3);
    assert_eq!(func.metrics().cyclomatic(), 4);
    assert_eq!(func.metrics().exits(), 2);

    // Line-targeted explain inside an injected script resolves exact original line numbers.
    let target = ExplainTarget::Line {
        path: Utf8PathBuf::from("App.svelte"),
        line: 4,
    };
    let explained = explain_bytes_for_target_in_registry(
        &target,
        svelte_spec,
        svelte.as_bytes(),
        &[],
        Some(reg),
    )
    .expect("explain svelte line");
    assert_eq!(explained.functions().len(), 1);
    assert_eq!(explained.functions()[0].metrics().name(), "compute");
    assert_eq!(explained.functions()[0].metrics().metrics().cognitive(), 3);

    let vue_spec = reg.get(&LanguageSlug::new("vue")).expect("vue pack");
    let vue_file = analyze_source_in_registry(Utf8Path::new("App.vue"), vue_spec, vue, reg)
        .expect("analyze vue");
    let names: Vec<&str> = vue_file
        .functions()
        .iter()
        .map(FunctionMetrics::name)
        .collect();
    assert_eq!(names, ["compute", "helper"]);
    assert_eq!(vue_file.functions()[0].line(), 2);
    assert_eq!(vue_file.functions()[1].line(), 11);
    assert_eq!(vue_file.functions()[0].metrics().cognitive(), 3);
    assert_eq!(vue_file.functions()[1].metrics().cognitive(), 1);
}

#[test]
fn injected_scripts_detect_duplicates_and_strip_embedded_comments() {
    let reg = registry();
    let svelte_spec = reg.get(&LanguageSlug::new("svelte")).expect("svelte pack");
    let first = r#"<script lang="ts">
function scoreA(items: number[]): number {
  // comment only in A
  let total = 0;
  for (const item of items) {
    if (item > 0 && item < 100) {
      total += item * 2;
    } else if (item >= 100) {
      total += item + 10;
    }
  }
  return total;
}
</script>
"#;
    let second = r#"<script lang="ts">
function scoreB(values: number[]): number {
  let sum = 0;
  for (const val of values) {
    if (val > 0 && val < 100) {
      sum += val * 2;
    } else if (val >= 100) {
      sum += val + 10;
    }
  }
  return sum;
}
</script>
"#;
    let extract = TokenExtraction::Collect(TokenNormalization::Normalized);
    let file_a = analyze_bytes_in_registry(
        Utf8Path::new("A.svelte"),
        svelte_spec,
        first.as_bytes(),
        extract,
        Some(reg),
    )
    .expect("A.svelte");
    let file_b = analyze_bytes_in_registry(
        Utf8Path::new("B.svelte"),
        svelte_spec,
        second.as_bytes(),
        extract,
        Some(reg),
    )
    .expect("B.svelte");

    let config = DuplicationConfig::new(20, 4).with_normalization(TokenNormalization::Normalized);
    let report = RepoReport::from_files_with_duplication(vec![file_a, file_b], config);
    assert!(
        !report.duplication().clusters().is_empty(),
        "normalized duplicate inside injected TS scripts should be detected"
    );
}

#[test]
fn html_and_astro_inject_scripts_and_skip_json_data_blocks() {
    let html = r#"<!doctype html>
{% if user.is_authenticated %}
<script id="boot-data" type="application/json">
function notRealJs() { if (a && b) { return 1; } }
</script>
<script type="module">
function toggleMenu(open, mobile) {
  if (open && !mobile) {
    return true;
  }
  return false;
}
</script>
{% endif %}
"#;
    let astro = r#"---
function formatPrice(cents: number, free: boolean): string {
  if (free || cents <= 0) {
    return "Free";
  }
  return `$${cents / 100}`;
}
---
<div>{formatPrice(500, false)}</div>
<script>
function init(ready: boolean) {
  if (ready) {
    return 1;
  }
  return 0;
}
</script>
"#;
    let reg = registry();

    let html_spec = reg.get(&LanguageSlug::new("html")).expect("html pack");
    let html_file = analyze_source_in_registry(Utf8Path::new("page.html"), html_spec, html, reg)
        .expect("analyze html");
    assert_eq!(html_file.functions().len(), 1);
    assert_eq!(html_file.functions()[0].name(), "toggleMenu");
    assert_eq!(html_file.functions()[0].line(), 7);
    assert_eq!(html_file.functions()[0].metrics().cognitive(), 2);
    assert_eq!(html_file.functions()[0].metrics().cyclomatic(), 3);

    let astro_spec = reg.get(&LanguageSlug::new("astro")).expect("astro pack");
    let astro_file =
        analyze_source_in_registry(Utf8Path::new("Card.astro"), astro_spec, astro, reg)
            .expect("analyze astro");
    let names: Vec<&str> = astro_file
        .functions()
        .iter()
        .map(FunctionMetrics::name)
        .collect();
    assert_eq!(names, ["formatPrice", "init"]);
    assert_eq!(astro_file.functions()[0].line(), 2);
    assert_eq!(astro_file.functions()[0].metrics().cognitive(), 2);
    assert_eq!(astro_file.functions()[1].line(), 11);
    assert_eq!(astro_file.functions()[1].metrics().cognitive(), 1);
}

#[test]
fn starlark_resolves_bazel_extension() {
    let resolved = registry()
        .for_path(Utf8Path::new("pkg/BUILD.bazel"))
        .expect(".bazel should match starlark pack");
    assert_eq!(resolved.slug().as_str(), "starlark");

    let file = analyze(
        "pkg/BUILD.bazel",
        "starlark",
        "def gen(name, debug):\n    if debug and name:\n        return 1\n    return 0\n",
    );
    assert_eq!(file.functions().len(), 1);
    assert_eq!(file.functions()[0].name(), "gen");
    assert_eq!(file.functions()[0].metrics().cognitive(), 2);
}

fn injected_names(file: &FileMetrics) -> Vec<&str> {
    file.functions().iter().map(FunctionMetrics::name).collect()
}

#[test]
fn html_and_astro_handle_unquoted_script_attributes() {
    let html = r"<!doctype html>
<script type=application/json>
function notRealJs() { if (a && b) { return 1; } }
</script>
<script type=importmap>
function alsoNotJs() { return 1; }
</script>
<script lang=ts>
function typed<T>(flag: T): number {
  if (flag) {
    return 1;
  }
  return 0;
}
</script>
<script type=module>
function moduleFn(open) {
  if (open) {
    return 1;
  }
  return 0;
}
</script>
";
    let astro = r"---
const title = 1;
---
<script type=application/json>
function notRealJs() { if (a && b) { return 1; } }
</script>
<script type=text/x-template>
function notRealEither() { return 1; }
</script>
<script type=module>
function moduleFn(open) {
  if (open) {
    return 1;
  }
  return 0;
}
</script>
<script lang=ts>
function typed<T>(flag: T): number {
  if (flag) {
    return 1;
  }
  return 0;
}
</script>
<script type=text/javascript>
function legacy(open) {
  if (open) {
    return 1;
  }
  return 0;
}
</script>
<script type=application/ecmascript>
function ecma(open) {
  if (open) {
    return 1;
  }
  return 0;
}
</script>
";
    let reg = registry();

    let html_spec = reg.get(&LanguageSlug::new("html")).expect("html pack");
    let html_file = analyze_source_in_registry(Utf8Path::new("page.html"), html_spec, html, reg)
        .expect("analyze html");
    // `typed<T>` only parses as TypeScript, so finding it proves `lang=ts` was honored.
    assert_eq!(injected_names(&html_file), ["typed", "moduleFn"]);
    assert!(
        html_file
            .functions()
            .iter()
            .all(|func| func.metrics().cognitive() == 1)
    );

    let astro_spec = reg.get(&LanguageSlug::new("astro")).expect("astro pack");
    let astro_file =
        analyze_source_in_registry(Utf8Path::new("Page.astro"), astro_spec, astro, reg)
            .expect("analyze astro");
    assert_eq!(
        injected_names(&astro_file),
        ["moduleFn", "typed", "legacy", "ecma"]
    );
}

#[test]
fn templ_and_razor_measure_components_scripts_and_methods() {
    let templ = r"package ui

templ Greeting(items []string, show bool) {
	if show {
		for _, item := range items {
			<p>{ item }</p>
		}
	}
}

script trackClick(enabled bool) {
	function emit(flag) {
		if (flag) {
			return 1;
		}
		return 0;
	}
}
";
    let razor = r#"@page "/counter"

<h1>Counter</h1>

@code {
    private int Compute(int n, bool active)
    {
        if (!active || n <= 0)
        {
            return 0;
        }
        int total = 0;
        for (int i = 0; i < n; i++)
        {
            if (i > 2)
            {
                total += i;
            }
        }
        return total;
    }
}
"#;
    let reg = registry();

    let templ_spec = reg.get(&LanguageSlug::new("templ")).expect("templ pack");
    let templ_file = analyze_source_in_registry(Utf8Path::new("ui.templ"), templ_spec, templ, reg)
        .expect("analyze templ");
    let names: Vec<&str> = templ_file
        .functions()
        .iter()
        .map(FunctionMetrics::name)
        .collect();
    assert_eq!(names, ["Greeting", "emit"]);
    assert_eq!(templ_file.functions()[0].metrics().cognitive(), 3);
    assert_eq!(templ_file.functions()[0].metrics().nesting(), 2);
    assert_eq!(templ_file.functions()[1].metrics().cognitive(), 1);

    let razor_file = analyze("Counter.razor", "razor", razor);
    assert_eq!(razor_file.functions().len(), 1);
    assert_eq!(razor_file.functions()[0].name(), "Compute");
    assert_eq!(razor_file.functions()[0].metrics().cognitive(), 5);
    assert_eq!(razor_file.functions()[0].metrics().cyclomatic(), 5);
    assert_eq!(razor_file.functions()[0].metrics().nesting(), 2);
}

#[test]
fn r_pack_measures_assignments_lambdas_loops_operators_and_exits() {
    let source = r#"
# Header comment
arrow_fn <- function(x, y) {
    stopifnot(length(x) > 0)
    if (!is.null(x) && y > 0 || y == -1) {
        return(x[x > 0 & x < 10 | x == 99])
    }
    stop("bad input")
}

equals_fn = function(items) {
    total <- 0
    for (item in items) {
        total <- total + item
    }
    while (total > 10) {
        total <- total - 1
    }
    repeat {
        total <- total + 1
        if (total >= 5) break
    }
    return(total)
}

super_fn <<- \(xs) {
    lapply(xs, \(x) {
        if (x > 0) x else 0
    })
}

classify <- function(x) {
    if (x < 0) {
        return(-1)
    } else if (x == 0) {
        return(0)
    } else {
        return(1)
    }
}
"#;
    let file = analyze("analysis.R", "r", source);
    let names: Vec<&str> = file.functions().iter().map(FunctionMetrics::name).collect();
    assert_eq!(names, ["arrow_fn", "equals_fn", "super_fn", "classify"]);
    assert_eq!(file.comment_lines(), 1);

    // arrow_fn: if (+1) + && (+1) + || (+1) = 3; cyclomatic = 1 + 1 + 1 + 1 = 4; exits: return + stop = 2
    // Elementwise `&` / `|` and `stopifnot(...)` are excluded.
    let arrow = &file.functions()[0];
    assert_eq!(arrow.metrics().cognitive(), 3);
    assert_eq!(arrow.metrics().cyclomatic(), 4);
    assert_eq!(arrow.metrics().nesting(), 1);
    assert_eq!(arrow.metrics().exits(), 2);

    // equals_fn: for (+1) + while (+1) + repeat (+1) + nested if (+2) = 5; cyclomatic = 5; exits: return = 1
    let equals = &file.functions()[1];
    assert_eq!(equals.metrics().cognitive(), 5);
    assert_eq!(equals.metrics().cyclomatic(), 5);
    assert_eq!(equals.metrics().nesting(), 2);
    assert_eq!(equals.metrics().exits(), 1);

    // super_fn: anonymous \(x) raises nesting without adding +1; if (+2) + else (+1) = 3; cyclomatic = 2; nesting = 2
    let super_fn = &file.functions()[2];
    assert_eq!(super_fn.metrics().cognitive(), 3);
    assert_eq!(super_fn.metrics().cyclomatic(), 2);
    assert_eq!(super_fn.metrics().nesting(), 2);
    assert_eq!(super_fn.metrics().exits(), 1);

    // classify: if / else if / else chain does not double-nest.
    let classify = &file.functions()[3];
    assert_eq!(classify.metrics().cognitive(), 3);
    assert_eq!(classify.metrics().nesting(), 1);
    assert_eq!(classify.metrics().npath(), &BigUint::from(3u8));

    // Case-insensitive .R extension resolves to the r language.
    let resolved = registry()
        .for_path(Utf8Path::new("script.R"))
        .expect(".R should match r pack");
    assert_eq!(resolved.slug().as_str(), "r");
}

#[test]
fn trailing_comments_do_not_change_exit_counts() {
    // Each sample ends with an explicit `return` (exits = 1) followed by trailing comments, and
    // has an early return (exits = 2) before a trailing-commented final return.
    let cases = [
        (
            "sample.js",
            "javascript",
            "function f(x) {\n  return x; // explanation\n}\n\
             function g(x) {\n  if (x) {\n    return 0;\n  }\n  return 1;\n  // trailing\n  /* block */\n}\n",
        ),
        (
            "sample.py",
            "python",
            "def f(x):\n    return x  # explanation\n\n\
             def g(x):\n    if x:\n        return 0\n    return 1\n    # trailing\n",
        ),
        (
            "sample.go",
            "go",
            "package main\n\n\
             func f(x int) int {\n\treturn x // explanation\n}\n\n\
             func g(x int) int {\n\tif x > 0 {\n\t\treturn 0\n\t}\n\treturn 1\n\t// trailing\n}\n",
        ),
        (
            "sample.rs",
            "rust",
            "fn f(x: i32) -> i32 {\n    return x; // explanation\n}\n\n\
             fn g(x: i32) -> i32 {\n    if x > 0 {\n        return 0;\n    }\n    return 1;\n    // trailing\n    /* block */\n}\n",
        ),
    ];
    for (path, slug, source) in cases {
        let file = analyze(path, slug, source);
        let exits: Vec<u64> = file
            .functions()
            .iter()
            .map(|func| func.metrics().exits())
            .collect();
        assert_eq!(exits, [1, 2], "exits for {path}");
    }
}

#[test]
fn rust_comment_lines_exclude_the_following_declaration() {
    let cases = [
        ("/// Hello\nfn f() {}\n", 1),
        ("/// Hello\n/// World\nfn f() {}\n", 2),
        ("// Hello\nfn f() {}\n", 1),
        ("/* Hello */\nfn f() {}\n", 1),
        ("/*\n * Hello\n */\nfn f() {}\n", 3),
        ("/** Hello */\nfn f() {}\n", 1),
        ("fn f() {}\n/// Trailing doc without newline", 1),
    ];
    for (source, expected) in cases {
        let file = analyze("sample.rs", "rust", source);
        assert_eq!(
            file.comment_lines(),
            expected,
            "comment lines for {source:?}"
        );
    }
}

/// A function's name and cyclomatic complexity.
type NamedCyclomatic<'a> = (&'a str, u64);

/// Asserts the exact functions (name and cyclomatic complexity, in source order) each
/// `(path, slug, source, expected)` sample yields.
fn assert_functions(cases: &[(&str, &str, &str, &[NamedCyclomatic<'_>])]) {
    for &(path, slug, src, expected) in cases {
        let file = analyze(path, slug, src);
        let actual: Vec<NamedCyclomatic<'_>> = file
            .functions()
            .iter()
            .map(|func| (func.name(), func.metrics().cyclomatic()))
            .collect();
        assert_eq!(actual, expected, "functions for {path}");
    }
}

#[test]
fn bodyless_declarations_are_not_functions() {
    let java = r"
interface Shape {
    double area();
    default boolean empty() { if (area() == 0) { return true; } return false; }
}

abstract class Base {
    abstract void run();
    native int peek();
}
";
    let go = r"
package p

func asm(x int) int

func (t T) linked()

func body(x int) int {
    if x > 0 {
        return x
    }
    return 0
}
";
    let templ = r"
package p

func asm(x int) int

func (t T) linked()

func body(x int) int {
    if x > 0 {
        return x
    }
    return 0
}
";
    let zig = r#"
extern fn a() void;
pub extern "c" fn b(x: i32) i32;

fn c(x: i32) i32 {
    if (x > 0) return x;
    return 0;
}
"#;
    let swift = r"
protocol Shape {
    init(size: Int)
}

class Square {
    init(size: Int) {
        if size > 0 { }
    }
}
";
    let cpp = r"
struct S {
    S() = delete;
    S(const S&) = default;
    ~S() = default;
    S& operator=(const S&) = default;
    void stop() = delete;
    virtual void pure() = 0;
    int run(int x) { if (x) { return 1; } return 0; }
};
";
    assert_functions(&[
        ("Shape.java", "java", java, &[("empty", 2)]),
        ("p.go", "go", go, &[("body", 2)]),
        ("p.templ", "templ", templ, &[("body", 2)]),
        ("c.zig", "zig", zig, &[("c", 2)]),
        ("s.swift", "swift", swift, &[("init", 2)]),
        ("s.cpp", "cpp", cpp, &[("run", 2)]),
        ("s.cu", "cuda", cpp, &[("run", 2)]),
        ("s.hlsl", "hlsl", cpp, &[("run", 2)]),
        ("s.slang", "slang", cpp, &[("run", 2)]),
    ]);
}

#[test]
fn executable_definitions_are_functions() {
    let java = r"
record Range(int lo, int hi) {
    Range {
        if (lo > hi) { throw new IllegalArgumentException(); }
    }
}
";
    let swift = r"
class Handle {
    deinit {
        if open { close() }
    }
}
";
    let c = r"
int **two(int x) { if (x) { return 0; } return 0; }
int ***three(int x) { if (x) { return 0; } return 0; }
int (*pick(int x))(int) { if (x) { return 0; } return 0; }
";
    let cpp = r"
struct S {
    ~S() { if (p) { release(); } }
    bool operator==(const S& o) const { if (p) { return true; } return false; }
    S& self(int x) { if (x) { return *this; } return *this; }
    int **pp(int x) { if (x) { return 0; } return 0; }
    explicit operator bool() const { if (p) { return true; } return false; }
};
S::~S() { if (p) { release(); } }
bool S::operator<(const S& o) const { if (p) { return true; } return false; }
S& S::ref(int x) { if (x) { return *this; } return *this; }
int **twice(int x) { if (x) { return 0; } return 0; }
int &free_ref(int x) { if (x) { return g; } return g; }
int ns::S::nested(int x) { if (x) { return 1; } return 0; }
";
    let cpp_expected: &[NamedCyclomatic<'_>] = &[
        ("~S", 2),
        ("operator==", 2),
        ("self", 2),
        ("pp", 2),
        ("bool", 2),
        ("~S", 2),
        ("operator<", 2),
        ("ref", 2),
        ("twice", 2),
        ("free_ref", 2),
        ("nested", 2),
    ];
    let csharp = r"
class V {
    public static V operator +(V a, V b) { if (a == null) { return b; } return a; }
    public static bool operator ==(V a, V b) => a is null ? b is null : true;
    public static implicit operator int(V v) { if (v == null) { return 0; } return 1; }
    public static extern V operator -(V a);
}
";
    let razor = r"
@code {
    public static V operator +(V a, V b) { if (a == null) { return b; } return a; }
    public static explicit operator int(V v) { if (v == null) { return 0; } return 1; }
}
";
    let julia = r"
f(x::T) where T = x > 0 ? x : -x
g(x::T)::T where T = x > 0 ? x : -x
h(x)::Int = x > 0 ? x : -x
";
    assert_functions(&[
        ("Range.java", "java", java, &[("Range", 2)]),
        ("h.swift", "swift", swift, &[("deinit", 2)]),
        ("p.c", "c", c, &[("two", 2), ("three", 2), ("pick", 2)]),
        ("p.m", "objc", c, &[("two", 2), ("three", 2), ("pick", 2)]),
        ("s.cpp", "cpp", cpp, cpp_expected),
        ("s.cu", "cuda", cpp, cpp_expected),
        ("s.hlsl", "hlsl", cpp, cpp_expected),
        ("s.slang", "slang", cpp, cpp_expected),
        ("V.cs", "csharp", csharp, &[("+", 2), ("==", 2), ("int", 2)]),
        ("V.razor", "razor", razor, &[("+", 2), ("int", 2)]),
        ("f.jl", "julia", julia, &[("f", 2), ("g", 2), ("h", 2)]),
    ]);
}

/// `(name, cognitive, cyclomatic, nesting, npath, exits)` for each function, in order.
type FunctionScores<'a> = (&'a str, u64, u64, u64, u64, u64);

fn assert_ruby_scores(source: &str, expected: &[FunctionScores<'_>]) {
    assert_function_scores("s.rb", "ruby", source, expected);
}

fn assert_function_scores(path: &str, slug: &str, source: &str, expected: &[FunctionScores<'_>]) {
    let file = analyze(path, slug, source);
    let actual: Vec<(&str, u64, u64, u64, BigUint, u64)> = file
        .functions()
        .iter()
        .map(|func| {
            let m = func.metrics();
            (
                func.name(),
                m.cognitive(),
                m.cyclomatic(),
                m.nesting(),
                m.npath().clone(),
                m.exits(),
            )
        })
        .collect();
    let expected: Vec<(&str, u64, u64, u64, BigUint, u64)> = expected
        .iter()
        .map(|&(name, cog, cyc, nest, npath, exits)| {
            (name, cog, cyc, nest, BigUint::from(npath), exits)
        })
        .collect();
    assert_eq!(actual, expected);
}

#[test]
fn ruby_case_else_is_a_default_arm() {
    let source = r#"
def label(n)
  case n
  when 0 then "zero"
  when 1 then "one"
  else "many"
  end
end

def nested_in_when(n, ok)
  case n
  when 0
    "zero" if ok
  else
    "many"
  end
end

def nested_in_else(n, ok)
  case n
  when 0
    "zero"
  else
    "many" if ok
  end
end

def plain_if(ok)
  if ok then 1 else 2 end
end
"#;
    assert_ruby_scores(
        source,
        &[
            ("label", 1, 3, 1, 3, 1),
            ("nested_in_when", 3, 3, 2, 3, 1),
            ("nested_in_else", 3, 3, 2, 3, 1),
            ("plain_if", 2, 2, 1, 2, 1),
        ],
    );
}

#[test]
fn ruby_case_in_pattern_matching_counts_like_case_when() {
    let source = r#"
def label(value)
  case value
  in 0 then "zero"
  in Integer => n if n > 1 then "many"
  in String unless value.empty? then "text"
  else "other"
  end
end

def no_else(value)
  case value
  in 0 then "zero"
  in 1 then "one"
  end
end
"#;
    assert_ruby_scores(
        source,
        &[("label", 1, 4, 1, 4, 1), ("no_else", 1, 3, 1, 2, 1)],
    );
}

#[test]
fn ruby_arrow_lambdas_nest_once_like_blocks() {
    let source = r"
def arrow_brace(ok)
  -> { 1 if ok }
end

def arrow_do(ok)
  -> do
    1 if ok
  end
end

def arrow_params(ok)
  ->(x) { x if ok }
end

def lambda_call(ok)
  lambda { 1 if ok }
end

def brace_block(items, ok)
  items.each { |x| x if ok }
end

def do_block(items, ok)
  items.each do |x|
    x if ok
  end
end

def index_block(items, ok)
  items[0] { 1 if ok }
end
";
    let one_closure = |name| (name, 2, 2, 2, 2, 1);
    assert_ruby_scores(
        source,
        &[
            one_closure("arrow_brace"),
            one_closure("arrow_do"),
            one_closure("arrow_params"),
            one_closure("lambda_call"),
            one_closure("brace_block"),
            one_closure("do_block"),
            one_closure("index_block"),
        ],
    );
}

#[test]
fn ruby_block_returns_exit_the_enclosing_method() {
    let source = r"
def brace_block(items)
  items.each { |x| return x if x > 0 }
  nil
end

def do_block(items)
  items.each do |x|
    return x if x > 0
  end
end

def index_block(items, ok)
  items[0] { return 1 if ok }
end

def proc_block(ok)
  proc { return 1 if ok }
end

def ends_in_block(items)
  items.each { |x| return x }
end
";
    // Each `return` leaves the method, but the block may run zero times: exits = 1 + 1.
    let one_block = |name| (name, 2, 2, 2, 2, 2);
    assert_ruby_scores(
        source,
        &[
            one_block("brace_block"),
            one_block("do_block"),
            one_block("index_block"),
            one_block("proc_block"),
            ("ends_in_block", 0, 1, 0, 1, 2),
        ],
    );
}

#[test]
fn ruby_lambda_returns_stay_in_the_lambda() {
    let source = r"
def arrow_brace(ok)
  -> { return 1 if ok }
end

def arrow_do(ok)
  -> do
    return 1 if ok
  end
end

def lambda_brace(ok)
  lambda { return 1 if ok }
end

def lambda_do(ok)
  lambda do
    return 1 if ok
  end
end

def kernel_lambda(ok)
  Kernel.lambda { return 1 if ok }
end

def block_in_lambda(items)
  -> { items.each { |x| return x if x } }
end
";
    let one_lambda = |name| (name, 2, 2, 2, 2, 1);
    assert_ruby_scores(
        source,
        &[
            one_lambda("arrow_brace"),
            one_lambda("arrow_do"),
            one_lambda("lambda_brace"),
            one_lambda("lambda_do"),
            one_lambda("kernel_lambda"),
            ("block_in_lambda", 3, 2, 3, 2, 1),
        ],
    );
}

#[test]
fn ocaml_try_nests_only_with_handlers_under_catch() {
    let source = r#"
let protected_if x =
  try if x then 1 else 2 with Not_found -> 3

let handler_if x =
  try 1 with Not_found -> if x then 1 else 2

let handlers s =
  try int_of_string s with
  | Not_found -> 1
  | Failure m when m = "" -> 2
  | _ -> 3

let handler_match x =
  try 1 with
  | Not_found -> (match x with 0 -> 1 | _ -> 2)
"#;
    assert_function_scores(
        "t.ml",
        "ocaml",
        source,
        &[
            ("protected_if", 3, 3, 1, 4, 1),
            ("handler_if", 4, 3, 2, 3, 1),
            ("handlers", 3, 4, 1, 8, 1),
            ("handler_match", 3, 3, 2, 3, 1),
        ],
    );
}

#[test]
fn zig_catch_nests_only_its_handler() {
    let source = r"
fn lhs(ok: bool) u32 {
    return (if (ok) foo() else bar()) catch 0;
}

fn handler_block(ok: bool) !u32 {
    return foo() catch |err| {
        if (ok) return err;
        return 1;
    };
}

fn handler_return() !u32 {
    return foo() catch return 2;
}

fn handler_payload_return() !u32 {
    return foo() catch |err| return err;
}

fn handler_switch(x: u8) u32 {
    return foo() catch switch (x) {
        0 => 1,
        else => 2,
    };
}

fn handler_for(xs: []const u8) u32 {
    return foo() catch for (xs) |x| {
        if (x > 0) break 1;
    } else 0;
}

fn handler_labeled_loop(ok: bool) u32 {
    return foo() catch outer: while (ok) {
        break :outer 1;
    } else 0;
}

fn handler_break(xs: []const u8) u32 {
    for (xs) |_| {
        _ = foo() catch break;
    }
    return 0;
}

fn handler_if(ok: bool) u32 {
    return foo() catch if (ok) 1 else 2;
}

fn chained() u32 {
    return foo() catch bar() catch 3;
}
";
    assert_function_scores(
        "c.zig",
        "zig",
        source,
        &[
            ("lhs", 3, 3, 1, 4, 1),
            ("handler_block", 3, 3, 2, 3, 3),
            ("handler_return", 1, 2, 1, 2, 2),
            ("handler_payload_return", 1, 2, 1, 2, 2),
            ("handler_switch", 3, 3, 2, 3, 1),
            ("handler_for", 6, 4, 3, 4, 1),
            ("handler_labeled_loop", 4, 3, 2, 3, 1),
            ("handler_break", 3, 3, 2, 3, 1),
            ("handler_if", 4, 3, 2, 3, 1),
            ("chained", 3, 3, 2, 3, 1),
        ],
    );
}

#[test]
fn ocaml_named_fun_bindings_score_like_curried_definitions() {
    let source = r"
let curried x = if x then 1 else 2
let named_fun = fun x -> if x then 1 else 2
let typed_fun : bool -> int = fun x -> if x then 1 else 2
let mapped xs = List.map (fun x -> if x then 1 else 2) xs
let returned x = fun y -> if y then x else 2
";
    let flat = |name| (name, 2, 2, 1, 2, 1);
    let in_lambda = |name| (name, 3, 2, 2, 2, 1);
    assert_function_scores(
        "f.ml",
        "ocaml",
        source,
        &[
            flat("curried"),
            flat("named_fun"),
            flat("typed_fun"),
            in_lambda("mapped"),
            in_lambda("returned"),
        ],
    );
}

#[test]
fn js_and_ts_assigned_generator_functions_are_named_and_inline_ones_are_lambdas() {
    let source = r"
const assigned = function* (x) {
  if (x) return 1;
}

class C {
  field = function* (x) {
    if (x) return 1;
  }
}

function outer(items) {
  return run(function* (x) {
    if (x) return 1;
  });
}
";
    let generator = |name| (name, 1, 2, 1, 2, 2);
    for (path, slug) in [
        ("g.js", "javascript"),
        ("g.ts", "typescript"),
        ("g.tsx", "tsx"),
    ] {
        assert_function_scores(
            path,
            slug,
            source,
            &[
                generator("assigned"),
                generator("field"),
                ("outer", 2, 2, 2, 2, 1),
            ],
        );
    }
}

#[test]
fn lua_and_luau_name_assigned_functions_by_position() {
    let source = r"
local single = function(x)
  if x then return 1 end
end

M.dotted = function(x)
  if x then return 1 end
end

plain = function(x)
  if x then return 1 end
end

local first, rest = function(x)
  if x then return 1 end
end, 2

local function local_second()
  local a, b = 1, function(x)
    if x then return 1 end
  end
end

function global_second()
  c, d = 1, function(x)
    if x then return 1 end
  end
end
";
    let func = |name| (name, 1, 2, 1, 2, 2);
    let in_lambda = |name| (name, 2, 2, 2, 2, 1);
    for (path, slug) in [("m.lua", "lua"), ("m.luau", "luau")] {
        assert_function_scores(
            path,
            slug,
            source,
            &[
                func("single"),
                func("M.dotted"),
                func("plain"),
                func("first"),
                in_lambda("local_second"),
                in_lambda("global_second"),
            ],
        );
    }
}

#[test]
fn java_braceless_else_is_an_else_branch() {
    let source = r"
class A {
    int braceless(int x) {
        if (x > 0) foo(); else bar();
        return 0;
    }

    int chain(int x) {
        if (x > 0) foo(); else if (x < 0) bar(); else baz();
        return 0;
    }

    int elseExit(int x) {
        if (x > 0) foo(); else return 1;
        return 0;
    }
}
";
    assert_function_scores(
        "A.java",
        "java",
        source,
        &[
            ("braceless", 2, 2, 1, 2, 1),
            ("chain", 3, 3, 1, 3, 1),
            // The braceless `else return 1;` is both the `else` (+1) and an exit.
            ("elseExit", 2, 2, 1, 2, 2),
        ],
    );
}

#[test]
fn r_braceless_else_return_is_an_else_and_an_exit() {
    let source = r"
sign <- function(x) {
    if (x > 0) return(1) else return(-1)
}

else_loop <- function(xs) {
    if (length(xs) == 0) 0 else for (x in xs) print(x)
}
";
    assert_function_scores(
        "sign.R",
        "r",
        source,
        &[
            // if (+1) + else (+1); NPath 2; two explicit exits plus the implicit fall-through.
            ("sign", 2, 2, 1, 2, 3),
            // if (+1) + else (+1) + loop nested in the else (+2); NPath 1 + (1 + 1).
            ("else_loop", 4, 3, 2, 3, 1),
        ],
    );
}

#[test]
fn zig_if_expressions_score_else_and_else_if() {
    let source = r"
fn pick(x: u8) u8 {
    return if (x > 0) 1 else 2;
}

fn chain(x: u8) u8 {
    return if (x > 0) 1 else if (x < 5) 2 else 3;
}

fn unwrap(x: ?u8) u8 {
    return if (x) |v| v else 0;
}

fn else_exit(x: ?u8) u8 {
    const v = if (x) |v| v else return 0;
    return v;
}
";
    assert_function_scores(
        "pick.zig",
        "zig",
        source,
        &[
            ("pick", 2, 2, 1, 2, 1),
            ("chain", 3, 3, 1, 3, 1),
            ("unwrap", 2, 2, 1, 2, 1),
            // The `else return 0` is both the `else` (+1) and an exit.
            ("else_exit", 2, 2, 1, 2, 2),
        ],
    );
}

#[test]
fn rust_let_else_and_let_chains_are_decisions() {
    let source = r"
fn let_else(v: Option<i32>) -> i32 {
    let Some(x) = v else { return 0; };
    x
}

fn chain(v: Option<i32>, w: Option<i32>) -> i32 {
    if let Some(x) = v && x > 0 && let Some(y) = w {
        return x + y;
    }
    0
}

fn plain(a: bool, b: bool, c: bool) -> i32 {
    if a && b && c {
        return 1;
    }
    0
}

fn chain_if(a: Option<bool>, b: bool, c: bool) {
    if let Some(x) = a
        && b
        && if c { x } else { !x }
    {
        work();
    }
}

fn chain_if_paren(a: Option<bool>, b: bool, c: bool) {
    if let Some(x) = a
        && b
        && (if c { x } else { !x })
    {
        work();
    }
}
";
    assert_function_scores(
        "l.rs",
        "rust",
        source,
        &[
            ("let_else", 1, 2, 1, 2, 2),
            ("chain", 2, 4, 1, 2, 2),
            ("plain", 2, 4, 1, 2, 2),
            ("chain_if", 5, 5, 2, 3, 1),
            ("chain_if_paren", 5, 5, 2, 3, 1),
        ],
    );
}

#[test]
fn cpp_alternative_logical_tokens_are_operators() {
    let source = r"
int f(bool a, bool b, bool c) {
    if (a and b or c) return 1;
    return 0;
}
";
    for (path, slug) in [("f.cpp", "cpp"), ("f.cu", "cuda")] {
        assert_function_scores(path, slug, source, &[("f", 3, 4, 1, 2, 2)]);
    }
}

#[test]
fn wgsl_break_if_is_a_branch() {
    let source = r"
fn count(x: i32) -> i32 {
    var i = 0;
    loop {
        i = i + 1;
        continuing {
            break if i > x;
        }
    }
    return i;
}
";
    assert_function_scores("c.wgsl", "wgsl", source, &[("count", 3, 3, 2, 3, 1)]);
}

#[test]
fn haskell_function_guards_are_branches_but_otherwise_is_default() {
    let source = r"
sign x
  | x > 0 = 1
  | x < 0 = -1
  | otherwise = 0

pick
  | flag = 1
  | otherwise = 2
";
    assert_function_scores(
        "s.hs",
        "haskell",
        source,
        &[("sign", 2, 3, 1, 4, 1), ("pick", 1, 2, 1, 2, 1)],
    );
}

#[test]
fn haskell_comprehension_generators_are_loops_and_filters_are_branches() {
    let source = r"
pairs xs = [x + y | x <- xs, y <- xs, x > 3]

zipped xs ys = [x | x <- xs, let z = x, z > 0 | y <- ys]

sign x
  | x > 0 = 1
  | otherwise = 2

positives xs
  | null xs = []
  | otherwise = [x | x <- xs, x > 0]
";
    assert_function_scores(
        "c.hs",
        "haskell",
        source,
        &[
            ("pairs", 3, 4, 1, 8, 1),
            ("zipped", 3, 4, 1, 8, 1),
            ("sign", 1, 2, 1, 2, 1),
            ("positives", 3, 4, 1, 8, 1),
        ],
    );
}

#[test]
fn fallback_operators_are_not_logical_operators_but_zig_catch_is_a_branch() {
    let odin = r"
package main

fallback :: proc(x: Maybe(int)) -> int {
    return x.? or_else 0
}

run :: proc(a: bool, b: bool, c: bool, x: Maybe(bool)) -> bool {
    return a && b && (x.? or_else c) || c
}
";
    assert_function_scores(
        "f.odin",
        "odin",
        odin,
        &[("fallback", 0, 1, 0, 1, 1), ("run", 2, 4, 0, 1, 1)],
    );
    let zig = r"
fn caught(x: anyerror!u8) u8 {
    return x catch 0;
}

fn fallback(x: ?u8) u8 {
    return x orelse 0;
}
";
    assert_function_scores(
        "f.zig",
        "zig",
        zig,
        &[("caught", 1, 2, 1, 2, 1), ("fallback", 0, 1, 0, 1, 1)],
    );
}

/// Two nested loops with two targeted jumps and two plain ones, per language.
const TARGETED_JUMP_SAMPLES: [(&str, &str, &str); 6] = [
    (
        "j.kt",
        "kotlin",
        r"
fun f() {
    outer@ for (i in 0..3) {
        for (j in 0..3) {
            break@outer
            continue@outer
            break
            continue
        }
    }
}
",
    ),
    (
        "j.swift",
        "swift",
        r"
func f() {
    outer: for i in 0..<3 {
        for j in 0..<3 {
            break outer
            continue outer
            break
            continue
        }
    }
}
",
    ),
    (
        "j.zig",
        "zig",
        r"
fn f() void {
    outer: for (items) |i| {
        for (items) |j| {
            break :outer;
            continue :outer;
            break;
            continue;
        }
    }
}
",
    ),
    (
        "j.jl",
        "julia",
        r"
function f()
    for i in 1:3
        for j in 1:3
            @goto done
            @goto(done)
            @show j
            break
        end
    end
    @label done
end
",
    ),
    (
        "j.sh",
        "bash",
        r"
f() {
    for i in 1 2; do
        for j in 1 2; do
            break 2
            continue 2
            break
            continue 1
        done
    done
}
",
    ),
    (
        "j.php",
        "php",
        r"<?php
function f($items) {
    foreach ($items as $i) {
        foreach ($items as $j) {
            break 2;
            continue 2;
            break 1;
            continue (1);
        }
    }
}
",
    ),
];

#[test]
fn targeted_jumps_count_across_languages() {
    for (path, slug, source) in TARGETED_JUMP_SAMPLES {
        // Two loops (1 + 2) and two targeted jumps (1 each); plain jumps add nothing.
        assert_function_scores(path, slug, source, &[("f", 5, 3, 2, 3, 1)]);
    }
}

#[test]
fn php_goto_stays_a_targeted_jump() {
    let source = r"<?php
function f($x) {
    if ($x) {
        goto done;
    }
    done:
    return 1;
}
";
    assert_function_scores("g.php", "php", source, &[("f", 2, 2, 1, 2, 1)]);
}

#[test]
fn elixir_with_counts_its_success_body_and_fallible_clauses() {
    let source = r"
defmodule M do
  def bare do
    with {:ok, a} <- f() do
      a
    end
  end

  def body_if do
    with {:ok, a} <- f() do
      if a > 0, do: 1, else: 2
    end
  end

  def chained do
    with {:ok, a} <- f(), {:ok, b} <- g(a) do
      a + b
    else
      {:error, e} -> e
    end
  end

  def wildcard do
    with {:ok, a} <- f() do
      a
    else
      {:error, e} -> e
      :timeout -> 0
      _ -> nil
    end
  end

  def keyword do
    with {:ok, a} <- f(), do: a
  end

  def keyword_else do
    with {:ok, a} <- f(), {:ok, b} <- g(a), do: a + b, else: ({:error, e} -> e; _ -> 0)
  end
end
";
    // `with` scores like an `if` on its first fallible clause; each further `<-` clause adds a
    // decision. Without `else`, NPath is the success body plus one fall-through path; with
    // `else`, the body plus each `else` clause.
    assert_function_scores(
        "m.ex",
        "elixir",
        source,
        &[
            ("bare", 1, 2, 1, 2, 1),
            ("body_if", 4, 3, 2, 3, 1),
            ("chained", 2, 4, 1, 2, 1),
            ("wildcard", 2, 4, 1, 4, 1),
            ("keyword", 1, 2, 1, 2, 1),
            ("keyword_else", 2, 4, 1, 3, 1),
        ],
    );
}

#[test]
fn elixir_keyword_if_else_is_an_else_branch() {
    let source = r"
defmodule M do
  def parens(x) do
    if(x, do: 1, else: 2)
  end

  def bare(x) do
    if x, do: 1, else: 2
  end

  def negated(x) do
    unless x, do: 1, else: 2
  end

  def no_else(x) do
    if x, do: 1
  end

  def nested(x, y) do
    if x, do: 1, else: if(y, do: 2, else: 3)
  end

  def block_nested(x, y) do
    if x do
      1
    else
      if y do
        2
      else
        3
      end
    end
  end

  def block(x) do
    if x do
      1
    else
      2
    end
  end
end
";
    assert_function_scores(
        "m.ex",
        "elixir",
        source,
        &[
            ("parens", 2, 2, 1, 2, 1),
            ("bare", 2, 2, 1, 2, 1),
            ("negated", 2, 2, 1, 2, 1),
            ("no_else", 1, 2, 1, 2, 1),
            ("nested", 5, 3, 2, 3, 1),
            ("block_nested", 5, 3, 2, 3, 1),
            ("block", 2, 2, 1, 2, 1),
        ],
    );
}

/// `(name, exits, cognitive)` for every function in `source`.
fn exit_scores(path: &str, slug: &str, source: &str) -> Vec<(String, u64, u64)> {
    analyze(path, slug, source)
        .functions()
        .iter()
        .map(|func| {
            (
                func.name().to_owned(),
                func.metrics().exits(),
                func.metrics().cognitive(),
            )
        })
        .collect()
}

#[test]
fn unqualified_abort_builtins_count_as_exits_only() {
    // Each sample's first function holds two unqualified aborts and ends on one (exits 2,
    // cognitive 0). The second holds only library-qualified or receiver calls, which are not
    // exits, so it scores just its fall-through (exits 1).
    let cases: &[(&str, &str, &str)] = &[
        (
            "a.rs",
            "rust",
            "fn bare() {\n    panic!(\"a\");\n    todo!();\n}\nfn qualified() {\n    std::panic!(\"a\");\n    core::unreachable!();\n}\n",
        ),
        (
            "a.go",
            "go",
            "package a\n\nfunc bare() {\n\tpanic(\"a\")\n\tpanic(\"b\")\n}\n\nfunc qualified() {\n\tpkg.panic(\"a\")\n\tos.Exit(1)\n}\n",
        ),
        (
            "a.zig",
            "zig",
            "fn bare(x: ?u8) void {\n    _ = x orelse unreachable;\n    @panic(\"a\");\n}\nfn qualified() void {\n    std.debug.panic(\"a\", .{});\n    std.process.exit(1);\n}\n",
        ),
        (
            "a.rb",
            "ruby",
            "def bare\n  raise ArgumentError, \"a\"\n  fail\nend\n\ndef qualified\n  obj.raise \"a\"\n  Kernel.exit\n  obj.fail\nend\n",
        ),
        (
            "a.jl",
            "julia",
            "function bare()\n    error(\"a\")\n    throw(ErrorException(\"b\"))\nend\n\nfunction qualified()\n    Base.error(\"a\")\n    Base.exit(1)\nend\n",
        ),
        (
            "a.ex",
            "elixir",
            "defmodule A do\n  def bare do\n    exit(:a)\n    exit :b\n  end\n\n  def qualified do\n    Kernel.exit(:a)\n    System.halt(1)\n  end\nend\n",
        ),
        (
            "a.php",
            "php",
            "<?php\nfunction bare() {\n  die(\"a\");\n  exit(1);\n}\nfunction qualified() {\n  Foo::exit();\n  \\Foo\\die();\n}\n",
        ),
        (
            "a.swift",
            "swift",
            "func bare() {\n    fatalError(\"a\")\n    preconditionFailure(\"b\")\n}\nfunc qualified() {\n    Foo.fatalError(\"a\")\n    Swift.preconditionFailure(\"b\")\n}\n",
        ),
        (
            "a.kt",
            "kotlin",
            "fun bare() {\n    error(\"a\")\n    TODO(\"b\")\n}\nfun qualified() {\n    kotlin.error(\"a\")\n    Foo.TODO()\n}\n",
        ),
        (
            "a.ml",
            "ocaml",
            "let bare x = raise Not_found; failwith \"a\"\nlet qualified x = Stdlib.raise Not_found; Stdlib.failwith \"a\"\n",
        ),
    ];
    for &(path, slug, source) in cases {
        let scores: Vec<(u64, u64)> = exit_scores(path, slug, source)
            .into_iter()
            .map(|(_, exits, cognitive)| (exits, cognitive))
            .collect();
        assert_eq!(scores, [(2, 0), (1, 0)], "{path}");
    }
}

#[test]
fn ruby_bare_raise_counts_in_statement_and_value_positions() {
    let source =
        "def f(x)\n  raise if x\n  x or fail\n  begin\n    g\n  rescue\n    raise\n  end\nend\n";
    let file = analyze("a.rb", "ruby", source);
    // Three bare aborts, plus the fall-through after `begin`.
    assert_eq!(file.functions()[0].metrics().exits(), 4);
}

#[test]
fn conditional_propagation_is_not_an_exit() {
    let odin =
        "package a\n\nf :: proc() -> (int, bool) {\n\tx := g() or_return\n\treturn x, true\n}\n";
    assert_eq!(
        exit_scores("a.odin", "odin", odin),
        [(String::from("f"), 1, 0)]
    );
    // With no explicit exit, `?` leaves only the fall-through.
    let rust = "fn f() -> Option<u8> {\n    let x = g()?;\n    Some(x)\n}\n";
    assert_eq!(
        exit_scores("a.rs", "rust", rust),
        [(String::from("f"), 1, 0)]
    );
    let zig = "fn f() !u8 {\n    const x = try g();\n    return x;\n}\n";
    assert_eq!(
        exit_scores("a.zig", "zig", zig),
        [(String::from("f"), 1, 0)]
    );
}

/// `(name, cognitive, cyclomatic, nesting, exits)` for one function.
type FullScore = (String, u64, u64, u64, u64);

/// A sample's path, language slug, source, and expected `(name, cognitive, cyclomatic,
/// nesting, exits)` for each function.
type ScoreCase<'a> = (
    &'a str,
    &'a str,
    &'a str,
    &'a [(&'a str, u64, u64, u64, u64)],
);

/// The [`FullScore`] of every function in `source`.
fn full_scores(path: &str, slug: &str, source: &str) -> Vec<FullScore> {
    analyze(path, slug, source)
        .functions()
        .iter()
        .map(|func| {
            let metrics = func.metrics();
            (
                func.name().to_owned(),
                metrics.cognitive(),
                metrics.cyclomatic(),
                metrics.nesting(),
                metrics.exits(),
            )
        })
        .collect()
}

fn expected_scores(rows: &[(&str, u64, u64, u64, u64)]) -> Vec<FullScore> {
    rows.iter()
        .map(|&(name, cognitive, cyclomatic, nesting, exits)| {
            (name.to_owned(), cognitive, cyclomatic, nesting, exits)
        })
        .collect()
}

#[test]
fn zig_test_declarations_are_functions() {
    let source = "test \"adds things\" {\n    if (add(1) != 1) return error.Bad;\n}\n\ntest {\n    for (items) |item| {\n        if (item == 0) return;\n    }\n}\n\ntest add {\n    _ = add(1);\n}\n\nfn add(a: i32) i32 {\n    return a;\n}\n";
    assert_eq!(
        full_scores("a.zig", "zig", source),
        expected_scores(&[
            ("adds things", 1, 2, 1, 2),
            ("<anonymous>", 3, 3, 2, 2),
            ("add", 0, 1, 0, 1),
            ("add", 0, 1, 0, 1),
        ]),
    );
}

#[test]
fn module_scope_bound_closures_are_functions_and_local_ones_stay_lambdas() {
    // In each sample the first binding sits at module, package, or class scope, so it is a
    // function of its own: its loop and `if` don't nest under a lambda. The last function
    // binds a closure locally, which stays a lambda: it adds nesting to `outer`, and its
    // `return` belongs to the lambda, not to `outer`.
    let cases: &[ScoreCase<'_>] = &[
        (
            "a.go",
            "go",
            "package a\n\nvar Handler = func(xs []int) int {\n\tfor _, x := range xs {\n\t\tif x > 0 {\n\t\t\treturn x\n\t\t}\n\t}\n\treturn 0\n}\n\nvar (\n\tCheck func(int) bool = func(x int) bool {\n\t\treturn x > 0 && x < 9\n\t}\n)\n\nfunc outer() int {\n\tf := func(x int) int {\n\t\tif x > 0 {\n\t\t\treturn x\n\t\t}\n\t\treturn 0\n\t}\n\treturn f(1)\n}\n",
            &[
                ("Handler", 3, 3, 2, 2),
                ("Check", 1, 2, 0, 1),
                ("outer", 2, 2, 2, 1),
            ],
        ),
        (
            "a.templ",
            "templ",
            "package a\n\nvar Handler = func(xs []int) int {\n\tfor _, x := range xs {\n\t\tif x > 0 {\n\t\t\treturn x\n\t\t}\n\t}\n\treturn 0\n}\n\nfunc outer() int {\n\tf := func(x int) int {\n\t\tif x > 0 {\n\t\t\treturn x\n\t\t}\n\t\treturn 0\n\t}\n\treturn f(1)\n}\n",
            &[("Handler", 3, 3, 2, 2), ("outer", 2, 2, 2, 1)],
        ),
        (
            "a.kt",
            "kotlin",
            "val handler: (List<Int>) -> Int = { xs ->\n    for (x in xs) {\n        if (x > 0) {\n            return@handler x\n        }\n    }\n    0\n}\n\nclass C {\n    val check = fun(x: Int): Boolean {\n        return x > 0 && x < 9\n    }\n}\n\nfun outer(): Int {\n    val f = { x: Int ->\n        if (x > 0) {\n            return@f x\n        }\n        0\n    }\n    return f(1)\n}\n",
            &[
                ("handler", 3, 3, 2, 2),
                ("check", 1, 2, 0, 1),
                ("outer", 2, 2, 2, 1),
            ],
        ),
        (
            "a.swift",
            "swift",
            "let handler: ([Int]) -> Int = { xs in\n    for x in xs {\n        if x > 0 {\n            return x\n        }\n    }\n    return 0\n}\n\nstruct S {\n    static let check = { (x: Int) -> Bool in\n        return x > 0 && x < 9\n    }\n}\n\nfunc outer() -> Int {\n    let f = { (x: Int) -> Int in\n        if x > 0 {\n            return x\n        }\n        return 0\n    }\n    return f(1)\n}\n",
            &[
                ("handler", 3, 3, 2, 2),
                ("check", 1, 2, 0, 1),
                ("outer", 2, 2, 2, 1),
            ],
        ),
        (
            "a.py",
            "python",
            "handler = lambda xs: [x for x in xs if x > 0] if xs else []\n\nclass C:\n    check = lambda self, x: x > 0 and x < 9\n\ndef outer(x):\n    f = lambda y: 1 if y > 0 else 0\n    return f(x)\n",
            &[
                ("handler", 5, 4, 2, 1),
                ("check", 1, 2, 0, 1),
                ("outer", 2, 2, 2, 1),
            ],
        ),
        (
            "a.rs",
            "rust",
            "static HANDLER: fn(&[i32]) -> i32 = |xs| {\n    for x in xs {\n        if *x > 0 {\n            return *x;\n        }\n    }\n    0\n};\n\nimpl S {\n    const CHECK: fn(i32) -> bool = |x| x > 0 && x < 9;\n}\n\nfn outer() -> i32 {\n    const LOCAL: fn(i32) -> i32 = |x| {\n        if x > 0 {\n            return x;\n        }\n        0\n    };\n    let f = |x: i32| {\n        if x > 0 {\n            return x;\n        }\n        0\n    };\n    LOCAL(1) + f(1)\n}\n",
            &[
                ("HANDLER", 3, 3, 2, 2),
                ("CHECK", 1, 2, 0, 1),
                ("outer", 4, 3, 2, 1),
            ],
        ),
    ];
    for &(path, slug, source, expected) in cases {
        assert_eq!(
            full_scores(path, slug, source),
            expected_scores(expected),
            "{path}"
        );
    }
}

#[test]
fn blood_pack_measures_functions_and_control_flow() {
    let source = r#"
// Header comment
/// Doc comment

pub trait Show {
    fn show(x: Self, mut s: str);
}

pub service Clock {
    fn now() -> u64
}

pub layer IntrinsicClock: Clock {
    fn now() -> u64 = @intrinsic("clock_now");
}

pub fn ExprBody.double(x: u64) -> u64 = if x > 0 { x * 2 } else { 0 }

pub fn std.demo.conditionals(a: bool, b: bool, x: Option<u64>) -> u64 {
    let .Some(v) = x else { return 0 }
    if a && b || !a {
        v
    } else if a {
        v ?? 0
    } else {
        0
    }
}

pub fn matching(x: u64) -> u64 {
    match x {
        0 => 1,
        _ if x > 10 => 2,
        _ => 3,
    }
}

pub fn catching(x: u64) -> u64 fails { ErrB } {
    let a = try {
        risky(x)?
    } catch {
        ErrA {} => 1,
        _ => ?,
    }
    let _b = try risky(x)
    let c = risky(x) catch {
        ErrA {} => 2,
    }
    if a > 0 { fail ErrB {} }
    a + c
}

pub fn loops_and_comps(xs: Vec<u64>) -> Vec<u64> {
    for x in xs {
        if x == 0 { break }
    } else {
        return []
    }
    loop (i: u64 = 0) {
        if i > 3 { break }
        continue(i + 1)
    }
    while xs.len() > 0 {
        break
    }
    [x * 2 for x in xs if x > 0]
}
"#;

    let file = analyze("sample.blood", "blood", source);
    assert_eq!(file.comment_lines(), 2);

    assert_function_scores(
        "sample.blood",
        "blood",
        source,
        &[
            // double: if (+1) + else (+1) = 2; cyc 2; nest 1; npath 2; implicit exit 1
            ("double", 2, 2, 1, 2, 1),
            // conditionals: let-else (+1) + if (+1) + && (+1) + || (+1) + else if (+1) + else (+1) = 6; `??` excluded
            ("conditionals", 6, 6, 1, 6, 2),
            // matching: match (+1), two non-default arms (`0`, guarded `_ if`) -> cyc 3; unguarded `_` is default
            ("matching", 1, 3, 1, 3, 1),
            // catching: two handling catch arms (+1 each) + if (+1) = 3; `_ => ?`, `try expr`, `?` excluded; `fail` adds exit
            ("catching", 3, 4, 1, 8, 2),
            // loops_and_comps: for (+1) + if (+2) + else (+1) + loop (+1) + if (+2) + while (+1) + comp (+1) + filter (+2) = 11
            ("loops_and_comps", 11, 8, 2, 54, 2),
        ],
    );
}

#[test]
fn blood_pack_measures_closures_tests_and_manifests() {
    let source = r#"
const TOP_PIPE: fn(u64) -> u64 = |x| {
    if x > 0 { return x }
    0
}

const TOP_BRACE: fn(u64) -> u64 = { x =>
    if x > 0 { return x }
    0
}

layer Callbacks: S {
    let member_pipe = |x: u64| {
        if x > 0 { return x }
        0
    }
    let member_brace = { x =>
        if x > 0 { return x }
        0
    }
}

pub fn closures(xs: Vec<u64>) -> u64 {
    let f = |x: u64| {
        if x > 0 { return x }
        0
    }
    let g = { x =>
        if x > 0 { return x }
        0
    }
    retry() {
        if xs.len() > 0 { return 1 }
        0
    }
}

test "adds things" {
    if 1 + 1 != 2 { fail Err {} }
}

prop "commutes" (a: u64, b: u64) where a < 10 {
    if a + b != b + a { return }
}

test "a \"quoted\" test" {
    let _ = 1
}

test "" {
    let _ = 1
}

test "   " {
    let _ = 1
}
"#;

    assert_function_scores(
        "tests.blood",
        "blood",
        source,
        &[
            // TOP_PIPE, TOP_BRACE, and layer let_member closures are functions, not lambdas
            ("TOP_PIPE", 1, 2, 1, 2, 2),
            ("TOP_BRACE", 1, 2, 1, 2, 2),
            ("member_pipe", 1, 2, 1, 2, 2),
            ("member_brace", 1, 2, 1, 2, 2),
            // closures: pipe, brace, and trailing-block closures each raise nesting and own their `return`
            ("closures", 6, 4, 2, 8, 1),
            // test & prop items are functions; escaped names keep quotes, empty/blank fall back to `<anonymous>`
            ("adds things", 1, 2, 1, 2, 2),
            ("commutes", 1, 2, 1, 2, 2),
            ("\"a \\\"quoted\\\" test\"", 0, 1, 0, 1, 1),
            ("<anonymous>", 0, 1, 0, 1, 1),
            ("<anonymous>", 0, 1, 0, 1, 1),
        ],
    );

    // Manifest files parse cleanly without CST errors and report zero functions.
    let manifest_source = "Package { name: \"demo\", version: \"0.1.0\" }\n";
    let spec = registry()
        .for_path(Utf8Path::new("package.blood"))
        .expect(".blood should match blood pack");
    assert_eq!(spec.slug().as_str(), "blood");
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(spec.compiled().expect("blood compiles").ts_language())
        .expect("blood language sets");
    let tree = parser
        .parse(manifest_source, None)
        .expect("manifest should parse");
    assert!(!tree.root_node().has_error());
    let manifest = analyze("package.blood", "blood", manifest_source);
    assert!(manifest.functions().is_empty());
}

#[test]
fn blood_pack_handles_filters_comments_spreads_and_expression_exits() {
    let source = r"
fn Foo.bar // implementation comment
(x: u64) -> u64 { return x }

const Foo.callback // callback comment
: fn(u64) -> u64 = |x| if x > 0 { x } else { 0 }

fn filter_and(xs: Vec<u64>, a: bool, b: bool) -> Vec<u64> {
    [x for x in xs if a && b]
}

fn filter_and_paren(xs: Vec<u64>, a: bool, b: bool) -> Vec<u64> {
    [x for x in xs if (a && b)]
}

fn filter_or(xs: Vec<u64>, a: bool, b: bool) -> Vec<u64> {
    [x for x in xs if a || b]
}

fn filter_if(xs: Vec<u64>, a: bool, b: bool, c: bool) -> Vec<u64> {
    [x for x in xs if if a { b } else { c }]
}

fn filter_if_paren(xs: Vec<u64>, a: bool, b: bool, c: bool) -> Vec<u64> {
    [x for x in xs if (if a { b } else { c })]
}

fn spread_match(x: u64) -> u64 {
    match x { 1 => 2, ..$arms }
}

fn spread_pattern(x: u64) -> u64 {
    match x { ..5 => 4, _ => 0 }
}

fn expr_cond_exit(a: bool) = if a { return }
fn block_cond_exit(a: bool) { if a { return } }
fn expr_direct_exit() = return
";

    assert_function_scores(
        "edges.blood",
        "blood",
        source,
        &[
            ("bar", 0, 1, 0, 1, 1),
            ("callback", 2, 2, 1, 2, 1),
            // Logical and nested-if comprehension filters score identically with or without parens.
            ("filter_and", 4, 4, 2, 3, 1),
            ("filter_and_paren", 4, 4, 2, 3, 1),
            ("filter_or", 4, 4, 2, 3, 1),
            ("filter_if", 7, 4, 3, 4, 1),
            ("filter_if_paren", 7, 4, 3, 4, 1),
            // Standalone `..$arms` is excluded; spread pattern `..5 => 4` stays an arm.
            ("spread_match", 1, 2, 1, 1, 1),
            ("spread_pattern", 1, 2, 1, 2, 1),
            // Expression-bodied `if` does not treat a conditional return as unconditional.
            ("expr_cond_exit", 1, 2, 1, 2, 2),
            ("block_cond_exit", 1, 2, 1, 2, 2),
            ("expr_direct_exit", 0, 1, 0, 1, 1),
        ],
    );
}

#[test]
fn blood_comprehension_branch_markers_target_for_if_and_logical_tokens() {
    let source = "fn f(xs: Vec<u64>, guard: bool, b: bool) = [\n    x: x\n    for x in xs\n    if\n        guard\n        && b\n]\n";
    let spec = registry()
        .get(&LanguageSlug::new("blood"))
        .expect("blood pack should exist");
    let compiled = spec.compiled().expect("blood pack should compile");
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(compiled.ts_language())
        .expect("blood language sets");
    let tree = parser
        .parse(source, None)
        .expect("blood comprehension should parse");
    assert!(!tree.root_node().has_error());

    let expected = [
        source.find("for ").expect("for offset"),
        source.find("\n    if\n").expect("if offset") + 5,
        source.find("&&").expect("&& offset"),
    ];
    let full = backpressure::query::QueryIndex::build(compiled, &tree, source.as_bytes());
    let comments =
        backpressure::query::QueryIndex::comments_only(compiled, &tree, source.as_bytes());
    assert_eq!(full.branch_offsets(), expected);
    assert_eq!(comments.branch_offsets(), expected);
}

#[test]
fn overlapping_plain_if_patterns_deduplicate_without_role_wrap() {
    let rust = registry()
        .get(&LanguageSlug::new("rust"))
        .expect("rust pack should exist");
    let grammar = rust
        .compiled()
        .expect("rust pack should compile")
        .grammar()
        .clone();
    let query = String::from(
        "(function_item name: (identifier) @function.name) @function\n\
         (if_expression) @branch.if\n\
         (if_expression condition: (identifier)) @branch.if\n",
    );
    let spec = backpressure::lang::LanguageSpec::from_definition(
        backpressure::lang::LanguageDefinition::new(
            LanguageSlug::new("rust_overlap"),
            String::from("RustOverlap"),
            backpressure::lang::LanguageOrigin::Config,
            grammar,
            query,
        ),
    )
    .expect("custom query should compile");
    let file = analyze_source(
        Utf8Path::new("overlap.rs"),
        &spec,
        "fn f(a: bool) {\n    if a { work(); }\n}\n",
    )
    .expect("sample should parse");
    assert_eq!(file.functions().len(), 1);
    let m = file.functions()[0].metrics();
    assert_eq!(
        (
            m.cognitive(),
            m.cyclomatic(),
            m.nesting(),
            m.npath(),
            m.exits()
        ),
        (1, 2, 1, &BigUint::from(2u8), 1)
    );
}
