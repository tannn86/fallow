import { strict as assert } from "node:assert";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { analyze } from "../loader.mjs";

export async function checkConfigPaths() {
  const top = mkdtempSync(join(tmpdir(), "fallow-config-"));
  try {
    const app = join(top, "packages/app");
    mkdirSync(join(top, ".git"));
    mkdirSync(join(app, "src/generated"), { recursive: true });
    writeFileSync(join(app, "package.json"), '{"name":"app","main":"index.ts"}');
    writeFileSync(join(app, "index.ts"), "export {};");
    writeFileSync(join(app, "src/generated/a.ts"), "export const a = 1;");
    for (const [glob, count] of [
      ["packages/app/src/generated/**", 0],
      ["src/generated/**", 1],
    ]) {
      writeFileSync(join(top, ".fallowrc.json"), JSON.stringify({ ignorePatterns: [glob] }));
      for (const root of [top, app]) {
        const report = await analyze({ kind: "dead-code", root, noCache: true });
        assert.equal(report.summary.unused_files, count, glob);
      }
    }
  } finally {
    rmSync(top, { recursive: true, force: true });
  }
}
