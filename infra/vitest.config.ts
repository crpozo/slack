import { defineConfig } from "vitest/config";

export default defineConfig({
  test: {
    include: ["test/**/*.test.ts"],
    // The first synth in a process pays the cold start.
    testTimeout: 30_000,
    // A worker runs several files instead of a new process for each. CDK checks
    // every template it synthesizes with a WebAssembly engine that takes ~5 s to
    // start, plus ~3 s to load CDK itself: once per worker, not once per file.
    // The files share their modules, so a test must not leave global state behind.
    isolate: false,
    // One worker: nearly all the work left is `prod.test.ts`, and every other
    // worker starts CDK again for nothing, on cores the web's and backend's tests
    // (run at the same time by `pnpm test`) can use. Don't set `minWorkers` below
    // `maxWorkers`: with `isolate: false` Tinypool then exits with "Terminating
    // worker thread" after the tests pass.
    maxWorkers: 1,
  },
});
