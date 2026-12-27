/**
 * Builds a zod schema at module level. Always written
 * `/* @__PURE__ *\/ schema(() => …)`: the mark tells the bundlers that a schema
 * nobody imports can go, so a server function (and the web app) builds and
 * carries only the ones it uses. Without it, every cold start built them all.
 */
export const schema = <T>(make: () => T): T => make();
