import { App } from "aws-cdk-lib";
import { Template } from "aws-cdk-lib/assertions";
import { SlackStack } from "../lib/slack-stack";
import type { Stage } from "../lib/stage";

/**
 * The stack for `stage` and `context`, synthesized once per Vitest worker. A
 * synth is seconds of synchronous work, so the same one per test made
 * `prod.test.ts` block its worker for over a minute on CI, which timed out the
 * worker's RPC ("Timeout calling onTaskUpdate") and failed a deploy whose tests
 * all passed; and nearly every file asks for the same plain dev stack.
 *
 * It lives in the worker's memory, never on disk: every run synthesizes the
 * code as it is. Templates are frozen, so a test that changed one would fail
 * instead of affecting another. Asset bundling is skipped: only the template
 * is checked.
 */
const synthesized = new Map<string, Template>();
export function synth(stage: Stage, context: Record<string, unknown> = {}): Template {
  const key = JSON.stringify([stage, context]);
  const cached = synthesized.get(key);
  if (cached) return cached;
  const app = new App({
    context: { "aws:cdk:bundling-stacks": [], budgetEmail: "alerts@example.com", ...context },
  });
  const stack = new SlackStack(app, `Test${stage}`, {
    env: { account: "123456789012", region: "us-east-1" },
    stage,
  });
  const template = Template.fromStack(stack);
  deepFreeze(template.toJSON());
  synthesized.set(key, template);
  return template;
}

function deepFreeze(value: unknown): void {
  if (typeof value !== "object" || value === null) return;
  Object.freeze(value);
  Object.values(value).forEach(deepFreeze);
}
