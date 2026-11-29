import { App } from "aws-cdk-lib";
import { Template } from "aws-cdk-lib/assertions";
import { beforeAll, describe, expect, it } from "vitest";
import { SlackStack } from "../lib/slack-stack";

let template: Template;

beforeAll(() => {
  const app = new App({
    context: { "aws:cdk:bundling-stacks": [], budgetEmail: "alerts@example.com" },
  });
  const stack = new SlackStack(app, "TestNewsSocial", {
    env: { account: "123456789012", region: "us-east-1" },
    stage: "dev",
  });
  template = Template.fromStack(stack);
}, 60_000);

/** Every statement of the inline policies attached to the function named `name`. */
function statementsOf(name: string): Array<{ Action: string | string[]; Resource: unknown }> {
  const fn = Object.values(
    template.findResources("AWS::Lambda::Function", { Properties: { FunctionName: name } }),
  )[0]!;
  const roleId = /"(\w+ServiceRole\w*)"/.exec(JSON.stringify(fn.Properties.Role))?.[1] ?? "?";
  return Object.values(template.findResources("AWS::IAM::Policy"))
    .filter((p) => JSON.stringify(p.Properties.Roles).includes(roleId))
    .flatMap((p) => p.Properties.PolicyDocument.Statement);
}
const actionsOf = (statement: { Action: string | string[] }) => [statement.Action].flat();

describe("AI News' social sources (Phase 82)", () => {
  it("keeps sources and posts in one table, posts expiring by themselves", () => {
    template.hasResourceProperties("AWS::DynamoDB::Table", {
      TableName: "slack-dev-news-social",
      KeySchema: [
        { AttributeName: "pk", KeyType: "HASH" },
        { AttributeName: "sk", KeyType: "RANGE" },
      ],
      TimeToLiveSpecification: { AttributeName: "expiresAt", Enabled: true },
    });
  });

  it("runs the worker every 20 minutes, with the Graph version and account as config", () => {
    template.hasResourceProperties("AWS::Events::Rule", {
      Name: "slack-dev-news-social",
      ScheduleExpression: "rate(20 minutes)",
    });
    template.hasResourceProperties("AWS::Lambda::Function", {
      FunctionName: "slack-dev-news-social-worker",
      Timeout: 60,
      Environment: {
        Variables: {
          META_GRAPH_VERSION: "v23.0",
          META_IG_USER_ID: "17841460003423969",
          META_TOKEN_SECRET_NAME: "mindfultech/whatsapp/token",
        },
      },
    });
  });

  it("lets the worker read Meta's token and no other secret; the token is in no template", () => {
    const secrets = statementsOf("slack-dev-news-social-worker").filter((s) =>
      actionsOf(s).some((a) => a.startsWith("secretsmanager:")),
    );
    expect(secrets).toHaveLength(1);
    expect(actionsOf(secrets[0]!)).toEqual(["secretsmanager:GetSecretValue"]);
    expect(JSON.stringify(secrets[0]!.Resource)).toContain(
      ":secretsmanager:us-east-1:123456789012:secret:mindfultech/whatsapp/token-*",
    );
    // Read through Parameter Store's reference to that same secret, and no other parameter.
    const parameters = statementsOf("slack-dev-news-social-worker").filter((s) =>
      actionsOf(s).some((a) => a.startsWith("ssm:")),
    );
    expect(parameters).toHaveLength(1);
    expect(actionsOf(parameters[0]!)).toEqual(["ssm:GetParameter"]);
    expect(JSON.stringify(parameters[0]!.Resource)).toContain(
      ":parameter/aws/reference/secretsmanager/mindfultech/whatsapp/token",
    );
    // No other function of the stack may read a Secrets Manager secret.
    const all = Object.values(template.findResources("AWS::IAM::Policy")).flatMap(
      (p) => p.Properties.PolicyDocument.Statement as Array<{ Action: string | string[] }>,
    );
    expect(
      all.filter((s) => actionsOf(s).some((a) => a.startsWith("secretsmanager:"))),
    ).toHaveLength(1);
  });

  it("serves GET /news/social behind the JWT authorizer, from a Lambda that only reads the table", () => {
    const route = Object.values(
      template.findResources("AWS::ApiGatewayV2::Route", {
        Properties: { RouteKey: "GET /news/social" },
      }),
    )[0]?.Properties as { AuthorizationType: string; Target: unknown };
    expect(route.AuthorizationType).toBe("JWT");
    expect(JSON.stringify(route.Target)).toMatch(/NewsSocialIntegration/);
    const statements = statementsOf("slack-dev-news-social");
    expect(statements.flatMap(actionsOf)).toEqual(["dynamodb:Query"]);
    const fn = Object.values(
      template.findResources("AWS::Lambda::Function", {
        Properties: { FunctionName: "slack-dev-news-social" },
      }),
    )[0]!;
    expect(Object.keys(fn.Properties.Environment.Variables).sort()).toEqual([
      "LOG_LEVEL",
      "NEWS_SOCIAL_TABLE",
      "STAGE",
    ]);
  });
});
