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
  },
});
