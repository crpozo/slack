import { readFileSync } from "node:fs";
import { App } from "aws-cdk-lib";
import { Template } from "aws-cdk-lib/assertions";
import { beforeAll, describe, expect, it } from "vitest";
import { SlackStack } from "../lib/slack-stack";
import { policiesOf } from "./policies";

let template: Template;

beforeAll(() => {
  const app = new App({
    context: { "aws:cdk:bundling-stacks": [], budgetEmail: "alerts@example.com" },
  });
  const stack = new SlackStack(app, "TestWhatsApp", {
    env: { account: "123456789012", region: "us-east-1" },
    stage: "dev",
  });
  template = Template.fromStack(stack);
}, 60_000);

type Statement = { Action: string | string[]; Resource: unknown };
const functionNamed = (name: string) =>
  Object.values(
    template.findResources("AWS::Lambda::Function", { Properties: { FunctionName: name } }),
  )[0]!;
/** Every statement of the inline policies attached to the function named `name`. */
function statementsOf(name: string): Statement[] {
  const roleId =
    /"(\w+ServiceRole\w*)"/.exec(JSON.stringify(functionNamed(name).Properties.Role))?.[1] ?? "?";
  return Object.values(policiesOf(template))
    .filter((p) => JSON.stringify(p.Properties.Roles).includes(roleId))
    .flatMap((p) => p.Properties.PolicyDocument.Statement as Statement[]);
}
const actionsOf = (statement: Statement) => [statement.Action].flat();
/** The names of the secrets and parameters `name` may read. */
const readable = (name: string, prefix: "secretsmanager:" | "ssm:") =>
  statementsOf(name)
    .filter((s) => actionsOf(s).some((a) => a.startsWith(prefix)))
    .map((s) => /:(?:secret:|parameter)([^"]+)"/.exec(JSON.stringify(s.Resource))?.[1])
    .sort();
const envOf = (name: string) =>
  functionNamed(name).Properties.Environment.Variables as Record<string, unknown>;

const PARAMETERS = [
  "/slack/dev/whatsapp-enabled",
  "/slack/dev/whatsapp-members",
  "/slack/dev/whatsapp-phone-number-id",
  "/slack/dev/whatsapp-waba-id",
];

/**
 * The production stack was at 498 of CloudFormation's 500 resources per stack.
 * Since then a function's permission to be invoked by the HTTP API is one for
 * the whole API (not one per route) and its IAM permissions are part of its
 * role (not a resource next to it): 379. The bound is 400, not 500: reaching
 * it means a hundred resources are left, time to look at what grew (see
 * "Stack size" in docs/meta.md) long before a deploy fails.
 */
const RESOURCE_BUDGET = 400;

describe("CloudFormation's limit of 500 resources per stack", () => {
  it("leaves the production stack well under it, with its real configuration", () => {
    const context = (
      JSON.parse(readFileSync(new URL("../cdk.json", import.meta.url), "utf8")) as {
        context: Record<string, unknown>;
      }
    ).context;
    const app = new App({ context: { ...context, "aws:cdk:bundling-stacks": [] } });
    const stack = new SlackStack(app, "CountProd", {
      env: { account: "123456789012", region: "us-east-1" },
      stage: "prod",
    });
    const resources = Object.keys(Template.fromStack(stack).toJSON().Resources).length;
    expect(resources).toBeLessThanOrEqual(RESOURCE_BUDGET);
  }, 60_000);
});

describe("the WhatsApp bridge (Phase 83)", () => {
  it("opens /webhooks/whatsapp to Meta: the API's only route without sign-in", () => {
    const routes = Object.values(template.findResources("AWS::ApiGatewayV2::Route")).map(
      (r) => r.Properties as { RouteKey: string; AuthorizationType?: string; Target: unknown },
    );
    // HTTP routes are "<METHOD> /path"; the WebSocket API's own routes are single words.
    const open = routes.filter((r) => r.RouteKey.includes(" /") && r.AuthorizationType !== "JWT");
    // GET (verification) and POST (deliveries) share it; the handler refuses other methods.
    expect(open.map((r) => r.RouteKey).sort()).toEqual(["ANY /webhooks/whatsapp"]);
    for (const route of open) {
      expect(route.AuthorizationType).toBe("NONE");
      expect(JSON.stringify(route.Target)).toMatch(/WhatsAppWebhookIntegration/);
    }
    template.hasOutput("WhatsAppWebhookUrl", {});
  });

  it("gives the webhook the two secrets it checks with and the worker to start: no table", () => {
    // SecureString parameters since RC-1: nothing in Secrets Manager.
    expect(readable("slack-dev-whatsapp-webhook", "secretsmanager:")).toEqual([]);
    expect(readable("slack-dev-whatsapp-webhook", "ssm:")).toEqual([
      "/mindfultech/meta/app-secret",
      "/mindfultech/meta/verify-token",
    ]);
    const actions = statementsOf("slack-dev-whatsapp-webhook").flatMap(actionsOf);
    expect([...new Set(actions)].sort()).toEqual(["lambda:InvokeFunction", "ssm:GetParameter"]);
    expect(Object.keys(envOf("slack-dev-whatsapp-webhook")).sort()).toEqual([
      "LOG_LEVEL",
      "META_APP_SECRET_PARAMETER",
      "META_VERIFY_TOKEN_PARAMETER",
      "STAGE",
      "WHATSAPP_WORKER_FUNCTION",
    ]);
  });

  it("gives the worker its tables, its parameters and the token, and nothing in Secrets Manager", () => {
    expect(readable("slack-dev-whatsapp-worker", "secretsmanager:")).toEqual([]);
    expect(readable("slack-dev-whatsapp-worker", "ssm:")).toEqual(
      [
        "/mindfultech/meta/linked-phones",
        "/mindfultech/meta/nudge-template",
        "/mindfultech/meta/system-user-token",
        ...PARAMETERS,
        // An answer from WhatsApp is pushed to the others like any message.
        "/slack/dev/vapid",
      ].sort(),
    );
    // A flush waits its batch's minute before it sends.
    template.hasResourceProperties("AWS::Lambda::Function", {
      FunctionName: "slack-dev-whatsapp-worker",
      Timeout: 90,
    });
    template.hasResourceProperties("AWS::DynamoDB::Table", {
      TableName: "slack-dev-whatsapp",
      KeySchema: [{ AttributeName: "id", KeyType: "HASH" }],
      TimeToLiveSpecification: { AttributeName: "expiresAt", Enabled: true },
    });
  });

  it("lets the message handler read which number to send from, and Meta's token only", () => {
    expect(readable("slack-dev-message", "secretsmanager:")).toEqual([]);
    expect(readable("slack-dev-message", "ssm:")).toEqual(
      [
        "/mindfultech/meta/linked-phones",
        "/mindfultech/meta/system-user-token",
        ...PARAMETERS,
        "/slack/dev/vapid",
      ].sort(),
    );
    expect(envOf("slack-dev-message")).toMatchObject({
      WHATSAPP_PHONE_NUMBER_ID_PARAMETER: "/slack/dev/whatsapp-phone-number-id",
      WHATSAPP_ENABLED_PARAMETER: "/slack/dev/whatsapp-enabled",
      META_SYSTEM_USER_TOKEN_PARAMETER: "/mindfultech/meta/system-user-token",
      META_GRAPH_VERSION: "v25.0",
    });
  });

  it("the remote control: the worker stores a file sent from WhatsApp, and can't list or delete", () => {
    const s3 = statementsOf("slack-dev-whatsapp-worker").filter((s) =>
      actionsOf(s).some((a) => a.startsWith("s3:")),
    );
    expect(s3.flatMap(actionsOf).sort()).toEqual(["s3:GetObject", "s3:PutObject"]);
    expect(JSON.stringify(s3.map((s) => s.Resource))).toContain("/attachments/*");
    expect(envOf("slack-dev-whatsapp-worker")).toMatchObject({
      WHATSAPP_NUDGE_TEMPLATE_PARAMETER: "/mindfultech/meta/nudge-template",
    });
  });

  it("the remote control: the message handler and the worker may start the worker, and only it", () => {
    for (const name of ["slack-dev-message", "slack-dev-whatsapp-worker"]) {
      const invokes = statementsOf(name).filter((s) =>
        actionsOf(s).includes("lambda:InvokeFunction"),
      );
      expect(invokes).toHaveLength(1);
      expect(JSON.stringify(invokes[0]!.Resource)).toContain(
        ":lambda:us-east-1:123456789012:function:slack-dev-whatsapp-worker",
      );
    }
    expect(envOf("slack-dev-message")).toMatchObject({
      WHATSAPP_WORKER_FUNCTION: "slack-dev-whatsapp-worker",
      WHATSAPP_LINKED_PHONES_PARAMETER: "/mindfultech/meta/linked-phones",
    });
    expect(envOf("slack-dev-whatsapp-worker")).toMatchObject({
      WHATSAPP_LINKED_PHONES_PARAMETER: "/mindfultech/meta/linked-phones",
      META_SYSTEM_USER_TOKEN_PARAMETER: "/mindfultech/meta/system-user-token",
      META_GRAPH_VERSION: "v25.0",
    });
  });

  it("keeps the number, the account and the members out of the template: they are parameters", () => {
    const text = JSON.stringify(template.toJSON());
    expect(text).not.toContain("1426359027232021");
    expect(text).not.toContain("998887046627903");
    // The stack reads the parameters; it never creates them (a deploy can't reset a value).
    expect(Object.keys(template.findResources("AWS::SSM::Parameter"))).toEqual(
      Object.keys(template.findResources("AWS::SSM::Parameter")).filter(
        (id) => !/whatsapp/i.test(id),
      ),
    );
  });

  it("reads Secrets Manager from one function only: Instagram's worker, until its token moves", () => {
    const readers = Object.values(policiesOf(template)).filter((p) =>
      (p.Properties.PolicyDocument.Statement as Statement[]).some((s) =>
        actionsOf(s).some((a) => a.startsWith("secretsmanager:")),
      ),
    );
    expect(readers).toHaveLength(1);
  });
});
