// Runs the behavior against a real `bp`: the one in BP_BIN, or on PATH. It needs the Rust pack.
import { createModelTestContext } from "jsr:@swamp-club/swamp-testing@0.20261211.92";
import {
  assert,
  assertEquals,
  assertRejects,
  assertStringIncludes,
} from "jsr:@std/assert@1.0.19";
import { behavior, recordName } from "./backpressure.ts";

const BP = Deno.env.get("BP_BIN") ?? "bp";

const SIMPLE = "fn pick(a: bool) -> u8 {\n    if a { 1 } else { 2 }\n}\n";
const NESTED = `fn pick(a: bool, b: bool) -> u8 {
    if a {
        if b {
            return 1;
        }
    }
    2
}
`;

/** Long enough for bp to count a second copy as a duplicate. */
const LONG = `fn total(items: &[u32], limit: u32) -> u32 {
    let mut sum = 0;
    for item in items {
        if *item > limit {
            sum += item * 2;
        } else {
            sum += item + 1;
        }
    }
    sum
}
`;

async function git(cwd: string, ...args: string[]): Promise<void> {
  const { success, stderr } = await new Deno.Command("git", {
    args: [
      "-c",
      "user.name=test",
      "-c",
      "user.email=test@example.com",
      ...args,
    ],
    cwd,
  }).output();
  assert(success, new TextDecoder().decode(stderr));
}

/** A git repository whose one commit holds `files`. */
async function repository(files: Record<string, string>): Promise<string> {
  const dir = await Deno.realPath(await Deno.makeTempDir());
  for (const [path, text] of Object.entries(files)) {
    await Deno.writeTextFile(`${dir}/${path}`, text);
  }
  await git(dir, "init", "-q");
  await git(dir, "add", ".");
  await git(dir, "commit", "-qm", "first");
  return dir;
}

function setup(repoDir: string, binary = BP) {
  return createModelTestContext({ repoDir, globalArgs: { binary } });
}

/** The one record a method wrote, checked against the schema Swamp holds it to. */
function written(
  test: ReturnType<typeof setup>,
  spec: keyof typeof behavior.resources,
) {
  const [record, ...rest] = test.getWrittenResources();
  assertEquals(rest, []);
  assertEquals(record.specName, spec);
  behavior.resources[spec].schema.parse(record.data);
  // deno-lint-ignore no-explicit-any
  return { name: record.name, data: record.data as any };
}

/** Stands in for `bp`, for output a working one doesn't produce. */
async function fakeBp(script: string): Promise<string> {
  const path = await Deno.makeTempFile();
  await Deno.writeTextFile(path, `#!/bin/sh\n${script}\n`, { mode: 0o755 });
  await Deno.chmod(path, 0o755);
  return path;
}

Deno.test("report stores the overview, with the run it came from", async () => {
  const test = setup(await repository({ "lib.rs": SIMPLE }));
  await behavior.methods.report.execute({}, test.context);
  const { name, data } = written(test, "report");
  assertEquals(name, "report-overview");
  assertEquals(data.overview.functions, 1);
  assertEquals(data.complexity.lines.max, "3");
  assertEquals(data.functions, undefined);
  assertEquals(data.commit.length, 40);
  assertEquals(data.dirty, false);
  assertEquals(data.missing_packs, []);
});

for (
  const [by, key] of [
    ["dir", "dirs"],
    ["file", "files"],
    ["function", "functions"],
  ] as const
) {
  Deno.test(`report stores rows by ${by}`, async () => {
    const test = setup(await repository({ "lib.rs": SIMPLE }));
    await behavior.methods.report.execute({ by }, test.context);
    const { name, data } = written(test, "report");
    assertEquals(name, `report-${by}`);
    assertEquals(data[key].length, 1);
  });
}

Deno.test("report counts the functions in each range", async () => {
  const test = setup(await repository({ "lib.rs": SIMPLE }));
  await behavior.methods.report.execute({ by: "range" }, test.context);
  const { name, data } = written(test, "report");
  assertEquals(name, "report-range");
  assertEquals(data.ranges.cognitive[1].functions, 1);
  assertEquals(data.ranges.cognitive.at(-1).max, null);
});

Deno.test("duplicates stores repeated blocks, or the files they are in", async () => {
  const dir = await repository({ "a.rs": LONG, "b.rs": LONG });
  const blocks = setup(dir);
  await behavior.methods.duplicates.execute({}, blocks.context);
  const clusters = written(blocks, "duplicates");
  assertEquals(clusters.name, "duplicates-cluster");
  assertEquals(clusters.data.files, 2);
  assertEquals(clusters.data.duplicates[0].occurrences.length, 2);

  const files = setup(dir);
  await behavior.methods.duplicates.execute(
    { by: "file", normalized: true, top: 1 },
    files.context,
  );
  const rows = written(files, "duplicates");
  assertEquals(rows.name, "duplicates-file-normalized");
  assertEquals(rows.data.duplicate_files.length, 1);
});

Deno.test("report keeps at most `top` rows", async () => {
  const test = setup(
    await repository({ "lib.rs": SIMPLE + SIMPLE.replace("pick", "other") }),
  );
  await behavior.methods.report.execute(
    { by: "function", top: 1 },
    test.context,
  );
  const { data } = written(test, "report");
  assertEquals(data.functions.length, 1);
  assertEquals(data.overview.functions, 2);
});

Deno.test("diff stores how the working tree changed a function", async () => {
  const dir = await repository({ "lib.rs": SIMPLE });
  await Deno.writeTextFile(`${dir}/lib.rs`, NESTED);
  const test = setup(dir);
  await behavior.methods.diff.execute({}, test.context);
  const { name, data } = written(test, "diff");
  assertEquals(name, "diff-HEAD");
  assertEquals(data.summary.changed, 1);
  assertEquals(data.functions[0].status, "changed");
  assertEquals(data.dirty, true);
});

Deno.test("diff compares a commit range, limited to paths", async () => {
  const dir = await repository({ "lib.rs": SIMPLE, "other.rs": SIMPLE });
  await Deno.writeTextFile(`${dir}/lib.rs`, NESTED);
  await Deno.writeTextFile(`${dir}/other.rs`, NESTED);
  await git(dir, "commit", "-qam", "second");
  const test = setup(dir);
  await behavior.methods.diff.execute(
    { ref: "HEAD~1...HEAD", paths: ["lib.rs"], name: "pr-12" },
    test.context,
  );
  const { name, data } = written(test, "diff");
  assertEquals(name, "diff-pr-12");
  assertEquals(data.range, "three_dot");
  assertEquals(data.functions.map((f: { file: string }) => f.file), ["lib.rs"]);
});

Deno.test("hotspots ranks files by churn and complexity", async () => {
  const test = setup(await repository({ "lib.rs": NESTED }));
  await behavior.methods.hotspots.execute({}, test.context);
  const { name, data } = written(test, "hotspots");
  assertEquals(name, "hotspots-90d");
  assertEquals(data.hotspots[0].commits, 1);
});

Deno.test("explain attributes a function's score to its lines", async () => {
  const test = setup(await repository({ "lib.rs": NESTED }));
  await behavior.methods.explain.execute({ target: "lib.rs:1" }, test.context);
  const { name, data } = written(test, "explanation");
  assertEquals(name, "explanation-lib.rs-1");
  assertEquals(data.functions[0].name, "pick");
  assert(data.functions[0].contributors.length > 0);
});

Deno.test("a missing bp fails with how to install it", async () => {
  const test = setup(await repository({ "lib.rs": SIMPLE }), "no-such-bp");
  const error = await assertRejects(
    () => behavior.methods.report.execute({}, test.context),
    Error,
    "bp is not installed",
  );
  assertStringIncludes(error.message, "#installation");
  assertEquals(test.getWrittenResources(), []);
});

Deno.test("a missing repoDir is not mistaken for a missing bp", async () => {
  const test = setup("/no/such/directory");
  await assertRejects(
    () => behavior.methods.report.execute({}, test.context),
    Error,
    "repoDir does not exist",
  );
});

Deno.test("bp's own error reaches the caller, and nothing is stored", async () => {
  const test = setup(await repository({ "lib.rs": SIMPLE }));
  await assertRejects(
    () => behavior.methods.diff.execute({ ref: "no-such-ref" }, test.context),
    Error,
    "no-such-ref",
  );
  assertEquals(test.getWrittenResources(), []);
});

Deno.test("an argument that bp would read as an option is refused", async () => {
  const test = setup(await repository({ "lib.rs": SIMPLE }));
  await assertRejects(
    () =>
      behavior.methods.install_packs.execute(
        { packs: ["--git=https://example.com/pack"] },
        test.context,
      ),
    Error,
    "must not start with a dash",
  );
});

Deno.test({
  name: "a JSON schema this extension doesn't read names what to update",
  ignore: Deno.build.os === "windows",
  fn: async () => {
    const dir = await repository({ "lib.rs": SIMPLE });
    for (
      const [schema, fix] of [[99, "this extension"], [0, "bp self update"]]
    ) {
      const test = setup(
        dir,
        await fakeBp(`echo '{"schema_version": ${schema}}'`),
      );
      await assertRejects(
        () => behavior.methods.report.execute({}, test.context),
        Error,
        String(fix),
      );
      assertEquals(test.getWrittenResources(), []);
    }
  },
});

Deno.test({
  name: "a bp from before `--by` is refused, but not a later build",
  ignore: Deno.build.os === "windows",
  fn: async () => {
    const dir = await repository({ "lib.rs": SIMPLE });
    for (const version of ["0.1.0", "0.1.0-rc2"]) {
      const test = setup(dir, await fakeBp(`echo 'bp ${version}'`));
      await assertRejects(
        () => behavior.methods.diff.execute({}, test.context),
        Error,
        `bp ${version} is too old`,
      );
    }
    const later = setup(dir, await fakeBp("echo 'bp 0.1.0 (packs from abc)'"));
    await assertRejects(
      () => behavior.methods.diff.execute({}, later.context),
      SyntaxError,
    );
  },
});

/** Runs `fn` with a `bp` that has no language packs installed. */
async function withoutPacks(fn: () => Promise<void>): Promise<void> {
  const before = Deno.env.get("BP_LANGS_DIR");
  Deno.env.set("BP_LANGS_DIR", await Deno.makeTempDir());
  try {
    await fn();
  } finally {
    if (before === undefined) Deno.env.delete("BP_LANGS_DIR");
    else Deno.env.set("BP_LANGS_DIR", before);
  }
}

const METHODS = ["report", "duplicates", "diff", "hotspots"] as const;

for (const method of METHODS) {
  Deno.test(`${method} fails when no pack can read the repository`, async () => {
    const dir = await repository({ "lib.rs": SIMPLE });
    await Deno.writeTextFile(`${dir}/lib.rs`, NESTED);
    const test = setup(dir);
    await withoutPacks(async () => {
      await assertRejects(
        () => behavior.methods[method].execute({}, test.context),
        Error,
        'install_packs method with packs ["rust"]',
      );
    });
    assertEquals(test.getWrittenResources(), []);
  });
}

for (const method of METHODS) {
  Deno.test(`${method} records languages skipped for want of a pack`, async () => {
    const dir = await repository({ "lib.rs": SIMPLE, "main.zig": "" });
    await Deno.writeTextFile(`${dir}/main.zig`, "const a = 1;\n");
    const test = setup(dir);
    await behavior.methods[method].execute({}, test.context);
    const { data } = written(test, method);
    assertEquals(
      data.missing_packs.map((each: { pack: string }) => each.pack),
      ["zig"],
    );
    assertEquals("uninstalled_packs" in data, false);
    assertEquals(test.getLogsByLevel("warning").length, 1);
  });
}

Deno.test("a diff names only the languages that changed", async () => {
  const dir = await repository({ "lib.rs": SIMPLE, "main.zig": "" });
  await Deno.writeTextFile(`${dir}/lib.rs`, NESTED);
  const test = setup(dir);
  await behavior.methods.diff.execute({}, test.context);
  assertEquals(written(test, "diff").data.missing_packs, []);
});

Deno.test("record names are valid directory names under their spec", () => {
  assertEquals(
    recordName("diff", undefined, ["main...HEAD"]),
    "diff-main-HEAD",
  );
  assertEquals(
    recordName("report", undefined, ["overview", "src/cli/"]),
    "report-overview-src-cli",
  );
  assertEquals(recordName("report", "../..", []), "report");
});
