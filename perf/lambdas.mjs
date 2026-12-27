// Empaqueta cada función como lo hace infra/lib/lambda.ts y mide su tamaño y cuánto tarda
// en cargarse en un proceso nuevo (lo que pesa en un arranque en frío). No llama a AWS.
// Uso: node perf/lambdas.mjs <carpeta de salida> [función,función…]
import { execFileSync } from "node:child_process";
import { mkdirSync, readdirSync, statSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const root = join(import.meta.dirname, "..");
const esbuild = createRequire(join(root, "package.json"))("esbuild");
const [out, only] = process.argv.slice(2);
mkdirSync(out, { recursive: true });
writeFileSync(join(out, "package.json"), '{"type":"module"}');
const dir = join(root, "backend/src/handlers");
const names = readdirSync(dir)
  .map((f) => f.replace(/\.ts$/, ""))
  .filter((n) => !only || only.split(",").includes(n));
await esbuild.build({
  entryPoints: names.map((n) => join(dir, `${n}.ts`)),
  outdir: out,
  bundle: true,
  platform: "node",
  format: "esm",
  mainFields: ["module", "main"],
  banner: {
    js: "import { createRequire } from 'node:module'; const require = createRequire(import.meta.url);",
  },
  minify: true,
  target: "node22",
  logLevel: "error",
});
const env = { ...process.env, AWS_REGION: "us-east-1" };
for (const k of ["AWS_PROFILE", "AWS_ACCESS_KEY_ID", "AWS_SECRET_ACCESS_KEY"]) delete env[k];
const load = (n) =>
  Number(
    execFileSync(
      process.execPath,
      [
        "--input-type=module",
        "-e",
        `const t=performance.now();await import(${JSON.stringify(pathToFileURL(join(out, `${n}.js`)).href)});console.log(performance.now()-t);process.exit(0)`,
      ],
      { env },
    ),
  );
const rows = names.map((n) => {
  const ms = [load(n), load(n), load(n)].sort((a, b) => a - b);
  return {
    funcion: n,
    KB: Math.round(statSync(join(out, `${n}.js`)).size / 1024),
    ms: Math.round(ms[1]),
  };
});
console.table(rows.sort((a, b) => b.ms - a.ms));
