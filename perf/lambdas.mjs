// Empaqueta cada función como lo hace infra/lib/lambda.ts y mide su tamaño y cuánto tarda
// en cargarse en un proceso nuevo (lo que pesa en un arranque en frío). No llama a AWS.
// Uso: node perf/lambdas.mjs <carpeta de salida> [función,función…]
// Con ANTES=<carpeta de otra ejecución> las mide también a ella, alternando una y otra.
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const root = join(import.meta.dirname, "..");
const esbuild = createRequire(join(root, "package.json"))("esbuild");
const [out, only] = process.argv.slice(2);
mkdirSync(out, { recursive: true });
writeFileSync(join(out, "package.json"), "{}");
const dir = join(root, "backend/src/handlers");
const names = readdirSync(dir)
  .map((f) => f.replace(/\.ts$/, ""))
  .filter((n) => !only || only.split(",").includes(n));
await esbuild.build({
  entryPoints: names.map((n) => join(dir, `${n}.ts`)),
  outdir: out,
  bundle: true,
  platform: "node",
  format: "cjs",
  mainFields: ["module", "main"],
  banner: { js: "'use strict';" },
  minify: true,
  target: "node22",
  logLevel: "error",
});
const env = { ...process.env, AWS_REGION: "us-east-1" };
for (const k of ["AWS_PROFILE", "AWS_ACCESS_KEY_ID", "AWS_SECRET_ACCESS_KEY"]) delete env[k];
/** Como el arranque de Lambda: `require` para CommonJS, `import` para módulos ES. */
const load = (folder, n) => {
  const file = join(folder, `${n}.js`);
  const esm = readFileSync(join(folder, "package.json"), "utf8").includes("module");
  const code = esm
    ? `await import(${JSON.stringify(pathToFileURL(file).href)})`
    : `(await import("node:module")).createRequire("file:///C:/")(${JSON.stringify(file)})`;
  const script = `const t=performance.now();${code};console.log(performance.now()-t);process.exit(0)`;
  return Number(execFileSync(process.execPath, ["--input-type=module", "-e", script], { env }));
};
const median = (ms) => Math.round(ms.sort((a, b) => a - b)[Math.floor(ms.length / 2)]);
const size = (folder, n) => Math.round(statSync(join(folder, `${n}.js`)).size / 1024);
const before = process.env.ANTES;
const rows = names.map((n) => {
  const old = before && existsSync(join(before, `${n}.js`));
  const ms = [[], []];
  for (let i = 0; i < 3; i++) {
    if (old) ms[0].push(load(before, n));
    ms[1].push(load(out, n));
  }
  return {
    funcion: n,
    ...(old && { "KB antes": size(before, n), "ms antes": median(ms[0]) }),
    KB: size(out, n),
    ms: median(ms[1]),
  };
});
console.table(rows.sort((a, b) => b.ms - a.ms));
