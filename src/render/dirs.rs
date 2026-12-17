use std::collections::BTreeMap;
use std::io::Write;

use camino::Utf8Component;
use camino::Utf8Path;
use num_bigint::BigUint;
use serde::Serialize;

use super::RenderOptions;
use super::ResolvedColor;
use super::format::flush_aligned_table;
use super::format::new_buffer;
use super::format::pct_of;
use super::format::write_commas_u64;
use super::format::write_commas_usize;
use super::format::write_dim;
use super::rows::RankedRows;
use crate::error::Error;
use crate::metrics::FileMetrics;
use crate::metrics::MetricKind;
use crate::metrics::RepoReport;

#[derive(Serialize)]
pub(super) struct DirRow {
    dir: String,
    files: usize,
    functions: usize,
    lines: usize,
    total_cognitive: u64,
    max_cognitive: u64,
    total_cyclomatic: u64,
    max_cyclomatic: u64,
    max_nesting: u64,
    duplicated_lines: usize,
    duplication_pct: f64,
}

pub(super) fn render_dirs<W: Write>(
    report: &RepoReport,
    options: RenderOptions,
    color: ResolvedColor,
    writer: &mut W,
) -> Result<(), Error> {
    let rows = build_dir_rows(report, options);
    let mut table = new_buffer(color);
    write_dim(
        &mut table,
        "  cog\tmax cog\tcyc\tmax cyc\tnest\tdup\tdup%\tfiles\tfns\tlines\tdir\n",
    )?;

    for row in rows.shown() {
        write!(table, "  ").map_err(Error::Write)?;
        write_commas_u64(&mut table, row.total_cognitive)?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_u64(&mut table, row.max_cognitive)?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_u64(&mut table, row.total_cyclomatic)?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_u64(&mut table, row.max_cyclomatic)?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_u64(&mut table, row.max_nesting)?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_usize(&mut table, row.duplicated_lines)?;
        write!(table, "\t{:.1}%\t", row.duplication_pct).map_err(Error::Write)?;
        write_commas_usize(&mut table, row.files)?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_usize(&mut table, row.functions)?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_usize(&mut table, row.lines)?;
        writeln!(table, "\t{}", row.dir).map_err(Error::Write)?;
    }

    flush_aligned_table(&table, writer)?;
    rows.write_cut("directories", color, writer)
}

struct DirAcc {
    files: usize,
    functions: usize,
    lines: usize,
    total_cognitive: u64,
    max_cognitive: u64,
    total_cyclomatic: u64,
    max_cyclomatic: u64,
    max_nesting: u64,
    max_npath: BigUint,
    total_exits: u64,
    duplicated_lines: usize,
}

impl DirAcc {
    fn new() -> Self {
        Self {
            files: 0,
            functions: 0,
            lines: 0,
            total_cognitive: 0,
            max_cognitive: 0,
            total_cyclomatic: 0,
            max_cyclomatic: 0,
            max_nesting: 0,
            max_npath: BigUint::from(0u8),
            total_exits: 0,
            duplicated_lines: 0,
        }
    }

    fn absorb(&mut self, file: &FileMetrics, file_duplicated_lines: usize) {
        self.files += 1;
        self.functions += file.functions().len();
        self.lines += file.lines();
        self.duplicated_lines += file_duplicated_lines.min(file.lines());
        for func in file.functions() {
            let metrics = func.metrics();
            self.total_cognitive = self.total_cognitive.saturating_add(metrics.cognitive());
            self.max_cognitive = self.max_cognitive.max(metrics.cognitive());
            self.total_cyclomatic = self.total_cyclomatic.saturating_add(metrics.cyclomatic());
            self.max_cyclomatic = self.max_cyclomatic.max(metrics.cyclomatic());
            self.max_nesting = self.max_nesting.max(metrics.nesting());
            if metrics.npath() > &self.max_npath {
                self.max_npath.clone_from(metrics.npath());
            }
            self.total_exits = self.total_exits.saturating_add(metrics.exits());
        }
    }

    fn into_row(self, dir: String) -> (DirRow, BigUint, u64) {
        let duplicated_lines = self.duplicated_lines.min(self.lines);
        let duplication_pct = pct_of(duplicated_lines, self.lines);
        let row = DirRow {
            dir,
            files: self.files,
            functions: self.functions,
            lines: self.lines,
            total_cognitive: self.total_cognitive,
            max_cognitive: self.max_cognitive,
            total_cyclomatic: self.total_cyclomatic,
            max_cyclomatic: self.max_cyclomatic,
            max_nesting: self.max_nesting,
            duplicated_lines,
            duplication_pct,
        };
        (row, self.max_npath, self.total_exits)
    }
}

fn dir_bucket(path: &Utf8Path, depth: usize) -> String {
    let Some(parent) = path.parent() else {
        return String::from(".");
    };
    let mut out = String::new();
    let mut taken = 0usize;
    for comp in parent.components() {
        match comp {
            Utf8Component::CurDir => {}
            Utf8Component::Prefix(prefix) => out.push_str(prefix.as_str()),
            Utf8Component::RootDir => out.push('/'),
            Utf8Component::ParentDir | Utf8Component::Normal(_) => {
                if taken >= depth {
                    break;
                }
                if !out.is_empty() && !out.ends_with('/') {
                    out.push('/');
                }
                out.push_str(comp.as_str());
                taken += 1;
            }
        }
    }
    if out.is_empty() {
        String::from(".")
    } else {
        out
    }
}

pub(super) fn build_dir_rows(report: &RepoReport, options: RenderOptions) -> RankedRows<DirRow> {
    let dup_by_file = report.duplication().duplicated_lines_by_file();
    let depth = options.dir_depth.get();
    let mut buckets: BTreeMap<String, DirAcc> = BTreeMap::new();

    for file in report.file_metrics() {
        let key = dir_bucket(file.path(), depth);
        let file_dup = dup_by_file.get(file.path()).copied().unwrap_or(0);
        buckets
            .entry(key)
            .or_insert_with(DirAcc::new)
            .absorb(file, file_dup);
    }

    let mut rows: Vec<(DirRow, BigUint, u64)> = buckets
        .into_iter()
        .map(|(dir, acc)| acc.into_row(dir))
        .collect();

    rows.sort_by(|(a, a_npath, a_exits), (b, b_npath, b_exits)| {
        let primary = match options.sort {
            MetricKind::Cognitive => b
                .total_cognitive
                .cmp(&a.total_cognitive)
                .then_with(|| b.max_cognitive.cmp(&a.max_cognitive)),
            MetricKind::Cyclomatic => b
                .total_cyclomatic
                .cmp(&a.total_cyclomatic)
                .then_with(|| b.max_cyclomatic.cmp(&a.max_cyclomatic)),
            MetricKind::Nesting => b.max_nesting.cmp(&a.max_nesting),
            MetricKind::NPath => b_npath.cmp(a_npath),
            MetricKind::Exits => b_exits.cmp(a_exits),
            MetricKind::Lines => b.lines.cmp(&a.lines),
        };
        primary
            .then_with(|| b.total_cognitive.cmp(&a.total_cognitive))
            .then_with(|| a.dir.cmp(&b.dir))
    });

    RankedRows::new(
        rows.into_iter().map(|(row, _, _)| row).collect(),
        options.top,
    )
}
