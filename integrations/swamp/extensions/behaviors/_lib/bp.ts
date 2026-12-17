/**
 * Runs `bp` and checks what it says about itself: whether it is installed,
 * whether its JSON is the shape this extension reads, and whether it had the
 * language packs to analyze anything.
 *
 * @module
 */
import { resolve } from "node:path";
import { z } from "npm:zod@4.6.7";

const json = z.json();

/** Any JSON object. */
export type JsonRecord = Record<string, z.infer<typeof json>>;

/** A recognized language whose files bp skipped because its pack is missing. */
export const MissingPackSchema = z.object({
  pack: z.string(),
  display: z.string(),
  files: z.number(),
});

/** A language bp skipped for want of its pack. */
export type MissingPack = z.infer<typeof MissingPackSchema>;

/** A `bp` command with JSON output. */
export interface JsonCommand<T extends JsonRecord> {
  name: string;
  /** The `schema_version` this extension reads. */
  schemaVersion: number;
  /** The fields this extension acts on. Every other key passes through. */
  output: z.ZodType<T>;
}

const uninstalled_packs = z.array(MissingPackSchema).default([]);

/** Runs `bp report`. */
export const reportCommand = {
  name: "report",
  schemaVersion: 2,
  output: z.object({
    overview: z.object({ files: z.number() }).catchall(json),
    uninstalled_packs,
  }).catchall(json),
};

/** Runs `bp duplicates`. */
export const duplicatesCommand = {
  name: "duplicates",
  schemaVersion: 1,
  output: z.object({ files: z.number(), uninstalled_packs }).catchall(json),
};

/** Runs `bp hotspots`. */
export const hotspotsCommand = {
  name: "hotspots",
  schemaVersion: 1,
  output: z.object({ files: z.number(), uninstalled_packs }).catchall(json),
};

/** Runs `bp diff`. */
export const diffCommand = {
  name: "diff",
  schemaVersion: 1,
  output: z.object({
    summary: z.object({ files_changed: z.number() }).catchall(json),
    uninstalled_packs,
  }).catchall(json),
};

/** Runs `bp explain`. */
export const explainCommand = {
  name: "explain",
  schemaVersion: 1,
  output: z.object({}).catchall(json),
};

/** Where and how to run `bp`. */
export interface Bp {
  binary: string;
  cwd: string;
  signal?: AbortSignal;
}

const INSTALL_HINT =
  "Install it from https://github.com/joshuadavidthomas/backpressure#installation, " +
  "or set the `binary` global argument to its path.";

async function exec(
  binary: string,
  args: string[],
  cwd: string,
  signal?: AbortSignal,
): Promise<{ success: boolean; stdout: string; stderr: string }> {
  // bp is what this extension wraps, and git says which commit it measured.
  // Both get an argument list, never a shell string.
  // swamp-quality-ignore deno-command
  const output = await new Deno.Command(binary, {
    args,
    cwd,
    signal,
    stdin: "null",
    stdout: "piped",
    stderr: "piped",
  }).output();
  const decoder = new TextDecoder();
  return {
    success: output.success,
    stdout: decoder.decode(output.stdout),
    stderr: decoder.decode(output.stderr),
  };
}

/** Resolve the directory to analyze, relative to the Swamp repo. */
export async function resolveRepoDir(
  swampRepoDir: string,
  repoDir: string,
): Promise<string> {
  const joined = resolve(swampRepoDir, repoDir);
  try {
    return await Deno.realPath(joined);
  } catch (error) {
    if (error instanceof Deno.errors.NotFound) {
      throw new Error(`repoDir does not exist: ${joined}`);
    }
    throw error;
  }
}

/** Run `bp` and return its stdout, failing with its own error message. */
export async function runBp(bp: Bp, args: string[]): Promise<string> {
  let result;
  try {
    result = await exec(bp.binary, args, bp.cwd, bp.signal);
  } catch (error) {
    if (error instanceof Deno.errors.NotFound) {
      throw new Error(
        `bp is not installed (${bp.binary} not found). ${INSTALL_HINT}`,
      );
    }
    throw error;
  }
  if (!result.success) {
    throw new Error(
      `bp ${args.join(" ")} failed: ${
        result.stderr.trim() || result.stdout.trim()
      }`,
    );
  }
  return result.stdout;
}

/**
 * The version `bp` reports, such as `0.2.0`.
 *
 * Throws for 0.1.0 and its release candidates, which don't have `--by` or
 * `bp duplicates`, and whose `diff` and `hotspots` don't say when packs are
 * missing. Their `schema_version`s are the same, so those don't tell. A build
 * from a later commit says `0.1.0 (packs from COMMIT)` and is fine.
 */
export async function bpVersion(bp: Bp): Promise<string> {
  const stdout = await runBp(bp, ["--version"]);
  const version = stdout.trim().replace(/^bp /, "");
  if (/^0\.1\.0(-rc\d+)?$/.test(version)) {
    throw new Error(
      `bp ${version} is too old for this extension. Update it: \`bp self update\`.`,
    );
  }
  return version;
}

/** Run a `bp` command with `--json` and return its output, minus `schema_version`. */
export async function runBpJson<T extends JsonRecord>(
  bp: Bp,
  command: JsonCommand<T>,
  args: string[],
): Promise<T> {
  const stdout = await runBp(bp, [command.name, "--json", ...args]);
  const { schema_version: actual, ...result } = z
    .object({ schema_version: z.number() })
    .catchall(json)
    .parse(JSON.parse(stdout));
  const expected = command.schemaVersion;
  if (actual !== expected) {
    const fix = actual > expected
      ? "Update this extension: `swamp extension pull @josh/backpressure`."
      : "Update bp: `bp self update`.";
    throw new Error(
      `bp ${command.name} wrote JSON schema ${actual}, but this extension reads schema ${expected}. ${fix}`,
    );
  }
  return command.output.parse(result);
}

/**
 * Throws when bp skipped every file for want of a language pack: it exits 0
 * with all-zero results then, which would be stored as a clean run.
 */
export function requireAnalyzed(files: number, missing: MissingPack[]): void {
  if (files > 0 || missing.length === 0) return;
  throw new Error(
    `bp has no language packs for the files here, so nothing was analyzed. ` +
      `Run the install_packs method with packs ${
        JSON.stringify(missing.map((each) => each.pack))
      }.`,
  );
}

/** The checked-out commit and whether the tree has changes, or nulls outside git. */
export async function gitState(
  bp: Bp,
): Promise<{ commit: string | null; dirty: boolean | null }> {
  try {
    const head = await exec("git", ["rev-parse", "HEAD"], bp.cwd, bp.signal);
    const status = await exec(
      "git",
      ["status", "--porcelain"],
      bp.cwd,
      bp.signal,
    );
    if (head.success && status.success) {
      return { commit: head.stdout.trim(), dirty: status.stdout !== "" };
    }
  } catch (error) {
    if (!(error instanceof Deno.errors.NotFound)) throw error;
  }
  return { commit: null, dirty: null };
}
