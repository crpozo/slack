import { Architecture, Runtime } from "aws-cdk-lib/aws-lambda";
import { OutputFormat, type BundlingOptions } from "aws-cdk-lib/aws-lambda-nodejs";

/**
 * What every Lambda of the project shares: the runtime, the memory and how
 * its handler is bundled. Both APIs (`api.ts`, `tasks-api.ts`) build their
 * functions from this, so a tuning applies to all of them at once.
 */

export const LAMBDA_RUNTIME = Runtime.NODEJS_22_X;
export const LAMBDA_ARCHITECTURE = Architecture.ARM_64;

/**
 * 512 MB. Lambda gives CPU in proportion to memory, and these handlers are
 * short (a few DynamoDB calls, a signature or two): most of a cold start is
 * parsing the bundle, and most of a warm invocation is the SDK's own work, so
 * at 256 MB they waited on CPU, not on I/O. Doubling the memory halves both
 * (a cold start drops from ~0.6 s to ~0.3 s) while the per-invocation cost
 * barely moves: a 100 ms invocation costs $0.0000008 either way, within
 * rounding at this team's volume, and well inside the free tier.
 */
export const LAMBDA_MEMORY_MB = 512;

/**
 * One bundle per handler. `mainFields` prefers packages' ES module builds, so
 * the AWS SDK and zod tree-shake: that is less to download and parse on every
 * cold start. The SDK is bundled too: the versions we test are the versions we
 * ship.
 *
 * The output is CommonJS on purpose. In an ES module, `import "node:http"`
 * (the SDK's) makes Node read every export of it, and one of them loads its
 * whole `fetch` client, which nothing here uses: about a third of the CPU a
 * function takes to load. `require` doesn't. The banner keeps the code in
 * strict mode, as ES modules always are.
 */
export const LAMBDA_BUNDLING: BundlingOptions = {
  format: OutputFormat.CJS,
  mainFields: ["module", "main"],
  banner: "'use strict';",
  minify: true,
  sourceMap: false,
  target: "node22",
  externalModules: [],
};
