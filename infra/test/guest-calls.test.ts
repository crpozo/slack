import type { Template } from "aws-cdk-lib/assertions";
import { beforeAll, describe, expect, it } from "vitest";
import { roleStatements } from "./policies";
import { synth } from "./synth";

// Phase 59: call links. The WebSocket authorizer checks a link's token against
// its call's row, so it may read that table, and nothing more.

let template: Template;

beforeAll(() => {
  template = synth("dev");
}, 60_000);

const statementsOf = (prefix: string) => roleStatements(template, prefix);

describe("call links (Phase 59)", () => {
  it("let the WebSocket authorizer read a call's row, and nothing else", () => {
    const statements = statementsOf("ApiauthorizerFnServiceRoleDefaultPolicy");
    const actions = statements.flatMap((s) => [s.Action].flat());
    expect(actions).toEqual(["dynamodb:GetItem"]);
    expect(JSON.stringify(statements[0]?.Resource)).toMatch(/DataCallRooms/);
  });

  it("let the call handler read the caller's name for their seat", () => {
    const statements = statementsOf("ApicallFnServiceRoleDefaultPolicy");
    const onUsers = statements.filter((s) => JSON.stringify(s.Resource).includes("DataUsers"));
    expect(onUsers.flatMap((s) => [s.Action].flat())).toEqual(["dynamodb:GetItem"]);
  });
});
