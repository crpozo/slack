import { App } from "aws-cdk-lib";
import { Template } from "aws-cdk-lib/assertions";
import { beforeAll, describe, expect, it } from "vitest";
import { INLINE_POLICY_NAME } from "../lib/inline-policies";
import { SlackStack } from "../lib/slack-stack";

/**
 * What keeps the stack well under CloudFormation's 500 resources (the count
 * itself is checked in whatsapp.test.ts): a route costs one resource, not two,
 * and a function's permissions are part of its role.
 */
let template: Template;
type Resource = {
  Type: string;
  Properties: Record<string, unknown>;
  DependsOn?: string | string[];
};
let resources: Record<string, Resource>;

beforeAll(() => {
  const app = new App({
    context: { "aws:cdk:bundling-stacks": [], budgetEmail: "alerts@example.com" },
  });
  const stack = new SlackStack(app, "TestStackSize", {
    env: { account: "123456789012", region: "us-east-1" },
    stage: "dev",
  });
  template = Template.fromStack(stack);
  resources = template.toJSON().Resources as Record<string, Resource>;
}, 60_000);

const ofType = (type: string) => Object.entries(resources).filter(([, r]) => r.Type === type);
const httpApiId = () =>
  Object.keys(
    template.findResources("AWS::ApiGatewayV2::Api", { Properties: { Name: "slack-dev-tasks" } }),
  )[0]!;

describe("the HTTP API's Lambda permissions", () => {
  /** The permissions that let API Gateway invoke a function from the HTTP API. */
  const httpPermissions = () =>
    ofType("AWS::Lambda::Permission")
      .map(([, r]) => r.Properties)
      .filter(
        (p) =>
          p.Principal === "apigateway.amazonaws.com" &&
          JSON.stringify(p.SourceArn).includes(`"${httpApiId()}"`),
      );
  /** The logical id of the function a permission or an integration points at. */
  const functionOf = (value: unknown) => /"(\w+)","Arn"/.exec(JSON.stringify(value))?.[1];

  it("are one per function for the whole API, not one per route", () => {
    const integrations = ofType("AWS::ApiGatewayV2::Integration").filter(
      ([, r]) => JSON.stringify(r.Properties.ApiId) === JSON.stringify({ Ref: httpApiId() }),
    );
    const invoked = integrations.map(([, r]) => functionOf(r.Properties.IntegrationUri)).sort();
    expect(invoked.length).toBeGreaterThan(10);
    expect(new Set(invoked).size).toBe(invoked.length);

    // Exactly the functions the API integrates, each once: none is left
    // without its permission (API Gateway would answer 500), none has two.
    const permitted = httpPermissions().map((p) => functionOf(p.FunctionName));
    expect(permitted.sort()).toEqual(invoked);
    const routes = ofType("AWS::ApiGatewayV2::Route").filter(
      ([, r]) => JSON.stringify(r.Properties.ApiId) === JSON.stringify({ Ref: httpApiId() }),
    );
    expect(routes.length).toBeGreaterThan(permitted.length * 3);
  });

  it("allow this API only: any of its stages, methods and paths, and no other API", () => {
    for (const permission of httpPermissions()) {
      expect(permission.Action).toBe("lambda:InvokeFunction");
      expect(permission.SourceArn).toEqual({
        "Fn::Join": [
          "",
          [
            "arn:",
            { Ref: "AWS::Partition" },
            ":execute-api:us-east-1:123456789012:",
            { Ref: httpApiId() },
            "/*/*/*",
          ],
        ],
      });
    }
  });
});

describe("the functions' permissions", () => {
  const functionRoles = () =>
    ofType("AWS::Lambda::Function").map(
      ([, fn]) => /"(\w+)","Arn"/.exec(JSON.stringify(fn.Properties.Role))![1]!,
    );

  it("are written inside each function's role, not as a policy resource next to it", () => {
    const roles = [...new Set(functionRoles())];
    expect(roles.length).toBeGreaterThan(40);
    const standalone = ofType("AWS::IAM::Policy").filter(([, policy]) =>
      (policy.Properties.Roles as Array<{ Ref: string }>).some((role) => roles.includes(role.Ref)),
    );
    expect(standalone.map(([id]) => id)).toEqual([]);

    const inline = roles.flatMap(
      (id) => (resources[id]!.Properties.Policies ?? []) as Array<Record<string, unknown>>,
    );
    // Nearly every function is granted something (`news` and the Cognito
    // message trigger deliberately nothing).
    expect(inline.length).toBeGreaterThan(roles.length - 5);
    for (const policy of inline) {
      const { Statement } = policy.PolicyDocument as { Statement: unknown[] };
      expect(Statement.length).toBeGreaterThan(0);
    }
  });

  it("have a name no policy resource ever had", () => {
    // The stack's earlier `AWS::IAM::Policy` resources were inline policies of
    // these same roles, named by their generated logical ids
    // (`…ServiceRoleDefaultPolicy1A2B3C4D`). The deploy that drops them deletes
    // those names from the roles: the new one must be another.
    expect(INLINE_POLICY_NAME).not.toMatch(/DefaultPolicy/);
    const names = functionRoles().flatMap((id) =>
      ((resources[id]!.Properties.Policies ?? []) as Array<{ PolicyName: string }>).map(
        (p) => p.PolicyName,
      ),
    );
    expect([...new Set(names)]).toEqual([INLINE_POLICY_NAME]);
  });

  it("leave the other roles' policies as they were (production's GitHub roles)", () => {
    const context = { "aws:cdk:bundling-stacks": [], budgetEmail: "alerts@example.com" };
    const prod = Template.fromStack(
      new SlackStack(new App({ context }), "TestStackSizeProd", {
        env: { account: "123456789012", region: "us-east-1" },
        stage: "prod",
      }),
    );
    expect(
      Object.keys(prod.findResources("AWS::IAM::Policy"))
        .map((id) => id.replace(/[0-9A-F]{8}$/, ""))
        .sort(),
    ).toEqual(["GitHubDeployAiTaskRoleDefaultPolicy", "GitHubDeployRoleDefaultPolicy"]);
  }, 60_000);

  it("leave nothing waiting for a resource the template no longer has", () => {
    const ids = new Set(Object.keys(resources));
    const dangling = Object.entries(resources).flatMap(([id, r]) =>
      [r.DependsOn ?? []]
        .flat()
        .filter((dependency) => !ids.has(dependency))
        .map((dependency) => `${id} -> ${dependency}`),
    );
    expect(dangling).toEqual([]);
  });
});
