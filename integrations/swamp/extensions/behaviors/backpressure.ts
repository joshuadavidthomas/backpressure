/**
 * Code complexity and duplication from `bp`, kept as Swamp data.
 *
 * `bp` reports what the code looks like now and remembers nothing. Each method
 * here runs one `bp` command and stores its result as a new version of a
 * record, so complexity over time becomes a data query.
 *
 * @module
 */
import { z } from "npm:zod@4.6.7";
import {
  type Bp,
  bpVersion,
  diffCommand,
  duplicatesCommand,
  explainCommand,
  gitState,
  hotspotsCommand,
  type JsonCommand,
  type JsonRecord,
  type MissingPack,
  MissingPackSchema,
  reportCommand,
  requireAnalyzed,
  resolveRepoDir,
  runBp,
  runBpJson,
} from "./_lib/bp.ts";

const GlobalArgsSchema = z.object({
  repoDir: z.string().default(".").describe(
    "Repository to analyze, absolute or relative to the Swamp repo",
  ),
  binary: z.string().default("bp").describe(
    "The bp command, or a path to it when it is not on PATH",
  ),
});

/** bp reads an argument that starts with a dash as an option. */
const positional = z.string().regex(/^[^-]/, "must not start with a dash");

const paths = z.array(z.string()).default([]).describe(
  "Files or directories to analyze, relative to repoDir (default: all of it)",
);
const top = z.number().int().positive();
const normalized = z.boolean().default(false).describe(
  "Also match duplicates that differ only in names or literal values",
);
const name = z.string().optional().describe(
  "Name for the stored record, after the method's own prefix. Runs that share a name share a history (default: made from the arguments)",
);

const ReportArgsSchema = z.object({
  paths,
  by: z.enum(["dir", "file", "function", "range"]).optional().describe(
    "Also store the worst directories, files, or functions, or how many functions fall in each range of each metric",
  ),
  top: top.optional().describe(
    "Most directories, files, or functions to store (default: 20)",
  ),
  name,
});

const DuplicatesArgsSchema = z.object({
  by: z.enum(["cluster", "file"]).default("cluster").describe(
    "Store each repeated block with its locations, or how much of each file is repeated",
  ),
  paths,
  normalized,
  top: top.default(20).describe("Most blocks or files to store"),
  name,
});

const DiffArgsSchema = z.object({
  ref: positional.default("HEAD").describe(
    "REF (working tree against REF), BASE..HEAD, or BASE...HEAD",
  ),
  paths,
  normalized,
  top: top.optional().describe(
    "Most functions and duplicates to store (default: all)",
  ),
  name,
});

const HotspotsArgsSchema = z.object({
  since: z.string().default("90d").describe(
    "Git history window, such as 30d, 6m, or a date",
  ),
  paths,
  top: top.default(20).describe("Most files to store"),
  name,
});

const ExplainArgsSchema = z.object({
  target: positional.describe("FILE, or FILE:LINE for one function"),
  top: top.optional().describe("Most functions to store (default: all)"),
  name,
});

const InstallPacksArgsSchema = z.object({
  packs: z.array(positional).min(1).describe(
    "Official language packs to install, such as rust or python",
  ),
});

/** What every record says about the run that made it. */
const runFields = {
  ran_at: z.iso.datetime(),
  bp_version: z.string(),
  commit: z.string().nullable().describe("Checked-out commit, if in git"),
  dirty: z.boolean().nullable().describe("Whether the tree had changes"),
  args: z.array(z.string()).describe("Arguments bp ran with"),
};

const missing_packs = z.array(MissingPackSchema).describe(
  "Languages of files that bp had to skip",
);

const metricFields = {
  lines: z.number(),
  cognitive: z.number(),
  cyclomatic: z.number(),
  nesting: z.number(),
  npath: z.string().describe("Decimal string: it can exceed a JSON number"),
  exits: z.number(),
};

const FunctionSchema = z.object({
  name: z.string(),
  file: z.string(),
  language: z.string(),
  line: z.number(),
  end_line: z.number(),
  ...metricFields,
});

const DuplicateSchema = z.object({
  language: z.string(),
  tokens: z.number(),
  lines: z.number(),
  duplicated_tokens: z.number(),
  occurrences: z.array(z.object({
    file: z.string(),
    start_line: z.number(),
    end_line: z.number(),
    function: z.string().nullish(),
  })),
});

const duplication = z.object({
  clusters: z.number(),
  duplicated_lines: z.number(),
  duplication_pct: z.number(),
});

const MetricSummarySchema = z.object({
  total: z.number().nullish(),
  avg: z.number().nullish(),
  p50: z.string().nullish(),
  p95: z.string().nullish(),
  max: z.string().nullish(),
  worst_function: z.string().nullish(),
  worst_file: z.string().nullish(),
  worst_line: z.number().nullish(),
});

const RangesSchema = z.array(z.object({
  min: z.number(),
  max: z.number().nullable().describe("Null for the last, open-ended range"),
  functions: z.number(),
  functions_pct: z.number(),
}));

const ReportSchema = z.object({
  ...runFields,
  missing_packs,
  overview: z.object({
    functions: z.number(),
    files: z.number(),
    lines: z.number(),
    duplication,
    languages: z.array(z.object({
      language: z.string(),
      files: z.number(),
      functions: z.number(),
      lines: z.number(),
      avg_cognitive: z.number(),
      max_cognitive: z.number(),
      duplication_pct: z.number(),
    })),
  }),
  complexity: z.object({
    cognitive: MetricSummarySchema,
    cyclomatic: MetricSummarySchema,
    nesting: MetricSummarySchema,
    npath: MetricSummarySchema,
    exits: MetricSummarySchema,
    lines: MetricSummarySchema,
  }),
  functions: z.array(FunctionSchema).optional(),
  files: z.array(z.object({
    path: z.string(),
    language: z.string(),
    functions: z.number(),
    lines: z.number(),
    total_cognitive: z.number(),
    max_cognitive: z.number(),
    max_cyclomatic: z.number(),
    max_nesting: z.number(),
  })).optional(),
  dirs: z.array(z.object({
    dir: z.string(),
    files: z.number(),
    functions: z.number(),
    lines: z.number(),
    total_cognitive: z.number(),
    max_cognitive: z.number(),
    total_cyclomatic: z.number(),
    max_cyclomatic: z.number(),
    max_nesting: z.number(),
    duplicated_lines: z.number(),
    duplication_pct: z.number(),
  })).optional(),
  ranges: z.object({
    cognitive: RangesSchema,
    cyclomatic: RangesSchema,
    nesting: RangesSchema,
    npath: RangesSchema,
    exits: RangesSchema,
    lines: RangesSchema,
  }).optional(),
});

const DuplicatesSchema = z.object({
  ...runFields,
  missing_packs,
  files: z.number().describe("Files analyzed, not files stored"),
  duplication,
  duplicates: z.array(DuplicateSchema).optional(),
  duplicate_files: z.array(z.object({
    path: z.string(),
    duplicated_lines: z.number(),
    lines: z.number(),
    duplication_pct: z.number(),
    clusters: z.number(),
  })).optional(),
});

const SnapshotSchema = z.object({ line: z.number(), ...metricFields });

const DiffSchema = z.object({
  ...runFields,
  missing_packs,
  range: z.enum(["working_tree", "two_dot", "three_dot"]),
  base_ref: z.string(),
  head_ref: z.string().optional(),
  merge_base: z.string().optional(),
  summary: z.object({
    files_changed: z.number(),
    added: z.number(),
    changed: z.number(),
    removed: z.number(),
    cognitive_added: z.number(),
    cognitive_removed: z.number(),
    cognitive_net: z.number(),
    cyclomatic_added: z.number(),
    cyclomatic_removed: z.number(),
    cyclomatic_net: z.number(),
  }),
  functions: z.array(z.object({
    name: z.string(),
    file: z.string(),
    language: z.string(),
    status: z.enum(["added", "changed", "removed"]),
    before: SnapshotSchema.nullable(),
    after: SnapshotSchema.nullable(),
    cognitive_delta: z.number(),
    cyclomatic_delta: z.number(),
    nesting_delta: z.number(),
    exits_delta: z.number(),
    lines_delta: z.number(),
  })),
  duplicates: z.array(DuplicateSchema),
});

const HotspotsSchema = z.object({
  ...runFields,
  missing_packs,
  since: z.string(),
  files: z.number().describe("Files analyzed, not files stored"),
  hotspots: z.array(z.object({
    path: z.string(),
    language: z.string(),
    hotspot_score: z.number(),
    commits: z.number(),
    functions: z.number(),
    lines: z.number(),
    max_cognitive: z.number(),
    total_cognitive: z.number(),
    max_cyclomatic: z.number(),
    max_nesting: z.number(),
  })),
});

const ExplanationSchema = z.object({
  ...runFields,
  path: z.string(),
  language: z.string(),
  functions: z.array(FunctionSchema.extend({
    contributors: z.array(z.object({
      line: z.number(),
      kind: z.string(),
      label: z.string(),
      depth: z.number(),
      cognitive: z.number(),
      cyclomatic: z.number(),
      snippet: z.string(),
    })),
  })),
});

const PacksSchema = z.object({
  ran_at: z.iso.datetime(),
  bp_version: z.string(),
  packs: z.array(z.string()).describe("Packs this run asked for"),
  output: z.string().describe("What bp said about each"),
});

interface Context {
  signal?: AbortSignal;
  repoDir: string;
  globalArgs: z.input<typeof GlobalArgsSchema>;
  logger: {
    info(message: string, properties?: Record<string, string>): void;
    warning(message: string, properties?: Record<string, string>): void;
  };
  writeResource(
    specName: string,
    name: string,
    data: JsonRecord,
  ): Promise<{ name: string }>;
}

async function connect(context: Context): Promise<Bp> {
  const { binary, repoDir } = GlobalArgsSchema.parse(context.globalArgs);
  return {
    binary,
    cwd: await resolveRepoDir(context.repoDir, repoDir),
    signal: context.signal,
  };
}

/**
 * Name for a record: its spec, then the caller's name or the arguments that
 * decide what it measures. The spec prefix keeps two methods from overwriting
 * each other's data, and the rest has to be a valid directory name.
 */
export function recordName(
  spec: string,
  given: string | undefined,
  parts: string[],
): string {
  const slug = (given ?? parts.join("-"))
    .replace(/[^A-Za-z0-9._]+/g, "-")
    .replace(/\.{2,}/g, "-")
    .replace(/^[-.]+|[-.]+$/g, "");
  return slug === "" ? spec : `${spec}-${slug}`;
}

async function analyze<T extends JsonRecord>(
  bp: Bp,
  command: JsonCommand<T>,
  args: string[],
) {
  const ran_at = new Date().toISOString();
  return {
    ran_at,
    bp_version: await bpVersion(bp),
    ...await gitState(bp),
    args: [command.name, ...args],
    ...await runBpJson(bp, command, args),
  };
}

function warnMissing(context: Context, missing: MissingPack[]): void {
  if (missing.length === 0) return;
  context.logger.warning(
    "Skipped files with no language pack: {packs}. Run install_packs to include them.",
    { packs: missing.map((each) => `${each.pack} (${each.files})`).join(", ") },
  );
}

/** Runs `bp` and stores its results as versioned data. */
export const behavior = {
  type: "@josh/backpressure",
  version: "2026.12.16.1",
  globalArguments: GlobalArgsSchema,
  resources: {
    report: {
      description: "Complexity and duplication across the repository",
      schema: ReportSchema,
      lifetime: "infinite" as const,
      garbageCollection: 100,
    },
    duplicates: {
      description: "Repeated code, by block or by file",
      schema: DuplicatesSchema,
      lifetime: "infinite" as const,
      garbageCollection: 100,
    },
    diff: {
      description: "How a change moved complexity, and duplicates it added",
      schema: DiffSchema,
      lifetime: "infinite" as const,
      garbageCollection: 100,
    },
    hotspots: {
      description: "Complex files ranked by how often they change",
      schema: HotspotsSchema,
      lifetime: "infinite" as const,
      garbageCollection: 100,
    },
    explanation: {
      description: "Which lines drive each function's score in one file",
      schema: ExplanationSchema,
      lifetime: "infinite" as const,
      garbageCollection: 10,
    },
    packs: {
      description: "The last language pack install",
      schema: PacksSchema,
      lifetime: "infinite" as const,
      garbageCollection: 10,
    },
  },
  methods: {
    report: {
      description:
        "Measure complexity across the repository, with duplication totals (bp report)",
      arguments: ReportArgsSchema,
      execute: async (
        input: z.input<typeof ReportArgsSchema>,
        context: Context,
      ) => {
        const args = ReportArgsSchema.parse(input);
        const bp = await connect(context);
        context.logger.info("Running bp report in {repo}", { repo: bp.cwd });
        // bp refuses --top where there are no rows to limit, so only a given one goes there.
        const ranked = args.by !== undefined && args.by !== "range";
        const top = args.top ?? (ranked ? 20 : undefined);
        const { uninstalled_packs, ...result } = await analyze(
          bp,
          reportCommand,
          [
            ...(args.by ? ["--by", args.by] : []),
            ...(top ? ["--top", String(top)] : []),
            "--",
            ...args.paths,
          ],
        );
        requireAnalyzed(result.overview.files, uninstalled_packs);
        warnMissing(context, uninstalled_packs);
        const handle = await context.writeResource(
          "report",
          recordName("report", args.name, [
            args.by ?? "overview",
            ...args.paths,
          ]),
          { ...result, missing_packs: uninstalled_packs },
        );
        context.logger.info("Stored {name}", { name: handle.name });
        return { dataHandles: [handle] };
      },
    },
    duplicates: {
      description: "Find repeated code across the repository (bp duplicates)",
      arguments: DuplicatesArgsSchema,
      execute: async (
        input: z.input<typeof DuplicatesArgsSchema>,
        context: Context,
      ) => {
        const args = DuplicatesArgsSchema.parse(input);
        const bp = await connect(context);
        context.logger.info("Running bp duplicates in {repo}", {
          repo: bp.cwd,
        });
        const { uninstalled_packs, ...result } = await analyze(
          bp,
          duplicatesCommand,
          [
            "--by",
            args.by,
            ...(args.normalized ? ["--normalized"] : []),
            "--top",
            String(args.top),
            "--",
            ...args.paths,
          ],
        );
        requireAnalyzed(result.files, uninstalled_packs);
        warnMissing(context, uninstalled_packs);
        const handle = await context.writeResource(
          "duplicates",
          recordName("duplicates", args.name, [
            args.by,
            ...(args.normalized ? ["normalized"] : []),
            ...args.paths,
          ]),
          { ...result, missing_packs: uninstalled_packs },
        );
        context.logger.info("Stored {name}", { name: handle.name });
        return { dataHandles: [handle] };
      },
    },
    diff: {
      description:
        "Compare complexity and duplication against a git ref or range (bp diff)",
      arguments: DiffArgsSchema,
      execute: async (
        input: z.input<typeof DiffArgsSchema>,
        context: Context,
      ) => {
        const args = DiffArgsSchema.parse(input);
        const bp = await connect(context);
        context.logger.info("Running bp diff {ref} in {repo}", {
          ref: args.ref,
          repo: bp.cwd,
        });
        const { uninstalled_packs, ...result } = await analyze(
          bp,
          diffCommand,
          [
            ...(args.normalized ? ["--normalized"] : []),
            ...(args.top ? ["--top", String(args.top)] : []),
            args.ref,
            "--",
            ...args.paths,
          ],
        );
        if (
          result.summary.files_changed === 0 && uninstalled_packs.length > 0
        ) {
          // A change to one unsupported language is worth a warning. Having no
          // pack for anything in the repository is a setup error, so this throws.
          const repository = await runBpJson(bp, reportCommand, []);
          requireAnalyzed(
            repository.overview.files,
            repository.uninstalled_packs,
          );
        }
        warnMissing(context, uninstalled_packs);
        const handle = await context.writeResource(
          "diff",
          recordName("diff", args.name, [
            args.ref,
            ...(args.normalized ? ["normalized"] : []),
            ...args.paths,
          ]),
          { ...result, missing_packs: uninstalled_packs },
        );
        context.logger.info("Stored {name}", { name: handle.name });
        return { dataHandles: [handle] };
      },
    },
    hotspots: {
      description:
        "Rank complex files by how often git history changes them (bp hotspots)",
      arguments: HotspotsArgsSchema,
      execute: async (
        input: z.input<typeof HotspotsArgsSchema>,
        context: Context,
      ) => {
        const args = HotspotsArgsSchema.parse(input);
        const bp = await connect(context);
        context.logger.info("Running bp hotspots in {repo}", { repo: bp.cwd });
        const { uninstalled_packs, ...result } = await analyze(
          bp,
          hotspotsCommand,
          [
            `--since=${args.since}`,
            "--top",
            String(args.top),
            "--",
            ...args.paths,
          ],
        );
        requireAnalyzed(result.files, uninstalled_packs);
        warnMissing(context, uninstalled_packs);
        const handle = await context.writeResource(
          "hotspots",
          recordName("hotspots", args.name, [args.since, ...args.paths]),
          { ...result, missing_packs: uninstalled_packs },
        );
        context.logger.info("Stored {name}", { name: handle.name });
        return { dataHandles: [handle] };
      },
    },
    explain: {
      description:
        "Attribute a file's or function's complexity to its lines (bp explain)",
      arguments: ExplainArgsSchema,
      execute: async (
        input: z.input<typeof ExplainArgsSchema>,
        context: Context,
      ) => {
        const args = ExplainArgsSchema.parse(input);
        const bp = await connect(context);
        context.logger.info("Running bp explain {target}", {
          target: args.target,
        });
        const result = await analyze(bp, explainCommand, [
          ...(args.top ? ["--top", String(args.top)] : []),
          args.target,
        ]);
        const handle = await context.writeResource(
          "explanation",
          recordName("explanation", args.name, [args.target]),
          result,
        );
        context.logger.info("Stored {name}", { name: handle.name });
        return { dataHandles: [handle] };
      },
    },
    install_packs: {
      description:
        "Install language packs so bp can analyze those languages (bp lang add). Needs git and a C compiler",
      arguments: InstallPacksArgsSchema,
      execute: async (
        input: z.input<typeof InstallPacksArgsSchema>,
        context: Context,
      ) => {
        const { packs } = InstallPacksArgsSchema.parse(input);
        const bp = await connect(context);
        context.logger.info("Installing packs: {packs}", {
          packs: packs.join(", "),
        });
        const ran_at = new Date().toISOString();
        const bp_version = await bpVersion(bp);
        const output = await runBp(bp, ["lang", "add", ...packs]);
        const handle = await context.writeResource("packs", "packs", {
          ran_at,
          bp_version,
          packs,
          output: output.trim(),
        });
        context.logger.info("Stored {name}", { name: handle.name });
        return { dataHandles: [handle] };
      },
    },
  },
};
