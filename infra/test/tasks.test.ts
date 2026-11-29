import { App } from "aws-cdk-lib";
import { Match, Template } from "aws-cdk-lib/assertions";
import { beforeAll, describe, expect, it } from "vitest";
import { SlackStack } from "../lib/slack-stack";

let template: Template;

beforeAll(() => {
  const app = new App({
    context: { "aws:cdk:bundling-stacks": [], budgetEmail: "alerts@example.com" },
  });
  const stack = new SlackStack(app, "TestTasks", {
    env: { account: "123456789012", region: "us-east-1" },
    stage: "dev",
  });
  template = Template.fromStack(stack);
}, 60_000);

const matching = (type: string, props: Record<string, unknown>) =>
  Object.keys(template.findResources(type, { Properties: props }));

describe("task manager API", () => {
  it("creates the boards and tasks tables with their query indexes", () => {
    expect(
      matching("AWS::DynamoDB::Table", {
        TableName: "slack-dev-boards",
        KeySchema: [
          { AttributeName: "boardId", KeyType: "HASH" },
          { AttributeName: "sk", KeyType: "RANGE" },
        ],
        BillingMode: "PAY_PER_REQUEST",
        GlobalSecondaryIndexes: [
          Match.objectLike({
            IndexName: "byUser",
            KeySchema: [
              { AttributeName: "userId", KeyType: "HASH" },
              { AttributeName: "boardId", KeyType: "RANGE" },
            ],
          }),
        ],
      }),
    ).toHaveLength(1);
    expect(
      matching("AWS::DynamoDB::Table", {
        TableName: "slack-dev-tasks",
        KeySchema: [{ AttributeName: "taskId", KeyType: "HASH" }],
        GlobalSecondaryIndexes: [
          Match.objectLike({
            IndexName: "byBoard",
            KeySchema: [
              { AttributeName: "boardId", KeyType: "HASH" },
              { AttributeName: "createdAt", KeyType: "RANGE" },
            ],
          }),
        ],
      }),
    ).toHaveLength(1);
  });

  it("is an HTTP API whose every route sits behind the Cognito JWT authorizer", () => {
    const [apiId] = matching("AWS::ApiGatewayV2::Api", {
      Name: "slack-dev-tasks",
      ProtocolType: "HTTP",
    });
    expect(apiId).toBeDefined();
    expect(
      matching("AWS::ApiGatewayV2::Authorizer", {
        AuthorizerType: "JWT",
        IdentitySource: ["$request.header.Authorization"],
        JwtConfiguration: {
          Audience: [{ Ref: Match.stringLikeRegexp("AuthUserPoolWebClient") }],
          Issuer: {
            "Fn::Join": [
              "",
              [
                "https://cognito-idp.us-east-1.amazonaws.com/",
                { Ref: Match.stringLikeRegexp("AuthUserPool") },
              ],
            ],
          },
        },
      }),
    ).toHaveLength(1);

    const routes = Object.values(
      template.findResources("AWS::ApiGatewayV2::Route", {
        Properties: { ApiId: { Ref: apiId } },
      }),
    ).map((r) => r.Properties as { RouteKey: string; AuthorizationType?: string });
    expect(routes.map((r) => r.RouteKey).sort((a, b) => a.localeCompare(b))).toEqual([
      "ANY /webhooks/whatsapp",
      "DELETE /admin/users/{userId}",
      "DELETE /boards/{id}",
      "DELETE /calendar/events/{id}",
      "DELETE /channels/{channelId}/time/{date}/{entryId}",
      "DELETE /messages/{channelId}/{sk}",
      "DELETE /music/{id}",
      "DELETE /push/subscribe",
      "DELETE /sales/records/{id}",
      "DELETE /skills/{id}",
      "DELETE /tasks/{taskId}",
      "DELETE /vault/passkey",
      "DELETE /vault/pin/{userId}",
      "DELETE /vault/secrets/{secretId}",
      "GET /admin/users",
      "GET /boards",
      "GET /boards/{id}/tasks",
      "GET /calendar/balances",
      "GET /calendar/events",
      "GET /channels/{channelId}/files",
      "GET /channels/{channelId}/links",
      "GET /channels/{channelId}/media",
      "GET /channels/{channelId}/pins",
      "GET /channels/{channelId}/time",
      "GET /link-preview",
      "GET /music",
      "GET /news",
      "GET /news/insights",
      "GET /news/social",
      "GET /notes",
      "GET /notes/{callId}",
      "GET /notes/topics",
      "GET /platform-insights",
      "GET /platform-insights/access",
      "GET /push/key",
      "GET /sales",
      "GET /search",
      "GET /skills",
      "GET /skills/{id}",
      "GET /skills/{id}/download",
      "GET /vault",
      "GET /vault/channels/{channelId}",
      "GET /vault/pin",
      "POST /admin/users",
      "POST /boards",
      "POST /boards/{id}/invites",
      "POST /boards/{id}/members",
      "POST /boards/{id}/tasks",
      "POST /boards/{id}/tasks/from-notes",
      "POST /calendar/events",
      "POST /calls/{callId}/clips",
      "POST /calls/summary",
      "POST /channels/{channelId}/ask",
      "POST /channels/{channelId}/invites",
      "POST /channels/{channelId}/time",
      "POST /messages/{channelId}/{sk}/transcribe",
      "POST /music",
      "POST /music/{id}/control",
      "POST /music/{id}/join",
      "POST /music/{id}/leave",
      "POST /news/ask",
      "POST /news/insights",
      "POST /news/refresh",
      "POST /notes/{callId}/ask",
      "POST /notes/classify",
      "POST /platform-insights",
      "POST /push/subscribe",
      "POST /sales/ai",
      "POST /sales/crm/apply",
      "POST /sales/demo/reset",
      "POST /sales/import",
      "POST /skills",
      "POST /skills/generate",
      "POST /skills/import-github",
      "POST /tasks/{taskId}/ai",
      "POST /vault",
      "POST /vault/passkey",
      "POST /vault/passkey/challenge",
      "POST /vault/passkey/verify",
      "POST /vault/pin",
      "POST /vault/pin/verify",
      "POST /vault/reveal/{secretId}",
      "POST /vault/secrets/{secretId}/share",
      "PUT /admin/users/{userId}/role",
      "PUT /boards/{id}",
      "PUT /calendar/balances/{userId}/{year}",
      "PUT /calendar/events/{id}",
      "PUT /calendar/vacations/{id}/status",
      "PUT /calls/{callId}/audio",
      "PUT /channels/{channelId}/time/bill-rates/{userId}",
      "PUT /channels/{channelId}/time/clients",
      "PUT /channels/{channelId}/time/rates/{userId}",
      "PUT /notes/{callId}/topic",
      "PUT /sales/records/{id}",
      "PUT /tasks/{taskId}",
      "PUT /vault/secrets/{secretId}",
    ]);
    // Phase 83: Meta's webhook is the one exception (it has no sign-in of ours).
    expect(
      routes
        .filter((r) => !r.RouteKey.endsWith(" /webhooks/whatsapp"))
        .every((r) => r.AuthorizationType === "JWT"),
    ).toBe(true);
  });

  it("allows only the app's origins, local dev and the CloudFront domain", () => {
    const [api] = Object.values(
      template.findResources("AWS::ApiGatewayV2::Api", { Properties: { Name: "slack-dev-tasks" } }),
    );
    const cors = api?.Properties?.CorsConfiguration as {
      AllowOrigins: unknown[];
      AllowMethods: string[];
      AllowHeaders: string[];
    };
    expect(cors.AllowOrigins).toHaveLength(3);
    expect(cors.AllowOrigins.slice(0, 2)).toEqual([
      "http://localhost:5173",
      "http://localhost:4173",
    ]);
    expect(JSON.stringify(cors.AllowOrigins[2])).toMatch(/https:\/\/.*DomainName/); // CloudFront
    expect(cors.AllowMethods).toEqual(["GET", "POST", "PUT", "DELETE", "OPTIONS"]);
    expect(cors.AllowHeaders).toEqual(["authorization", "content-type", "x-vault-session"]);
  });

  it("grants the tasks Lambda only what the handler calls", () => {
    const policy = Object.entries(template.findResources("AWS::IAM::Policy")).find(([id]) =>
      id.startsWith("TasksApiFnServiceRoleDefaultPolicy"),
    )?.[1];
    const statements = (policy?.Properties?.PolicyDocument?.Statement ?? []) as Array<{
      Action: string | string[];
      Resource: unknown;
    }>;
    const actionsOn = (table: string) =>
      statements
        .filter((st) => JSON.stringify(st.Resource).includes(`"${table}`))
        .flatMap((st) => [st.Action].flat())
        .sort((a, b) => a.localeCompare(b));
    expect(actionsOn("DataBoards")).toEqual([
      "dynamodb:BatchGetItem",
      "dynamodb:BatchWriteItem", // a deleted board's membership rows
      "dynamodb:DeleteItem", // the board row itself
      "dynamodb:GetItem",
      "dynamodb:PutItem",
      "dynamodb:Query",
      "dynamodb:UpdateItem",
    ]);
    expect(actionsOn("DataTasks")).toEqual([
      "dynamodb:BatchWriteItem", // a deleted board's tasks
      "dynamodb:DeleteItem",
      "dynamodb:GetItem",
      "dynamodb:PutItem",
      "dynamodb:Query",
      "dynamodb:UpdateItem",
    ]);
    // Invitees must exist; the actor's display name titles board pushes.
    expect(actionsOn("DataUsers")).toEqual([
      "dynamodb:BatchGetItem",
      "dynamodb:GetItem",
      "dynamodb:UpdateItem", // an invited person's directory row
    ]);
    // Tasks from AI notes: read the card, claim it (with the tasks, one transaction).
    // PutItem (Phase 63): an invite by email writes its "was added" line in the transaction.
    expect(actionsOn("DataMessages")).toEqual([
      "dynamodb:GetItem",
      "dynamodb:PutItem",
      "dynamodb:UpdateItem",
    ]);
    // ...and deleting a board unlinks its project channels (Phase 32).
    expect(actionsOn("DataChannels")).toEqual([
      "dynamodb:GetItem",
      "dynamodb:Scan",
      "dynamodb:UpdateItem",
    ]);
    expect(actionsOn("DataMeetingNotes")).toEqual([]);
    // Board pushes: members' devices, dropping expired ones; the VAPID parameter.
    expect(actionsOn("DataPushSubscriptions")).toEqual(["dynamodb:DeleteItem", "dynamodb:Query"]);
    expect(statements.some((st) => [st.Action].flat().includes("ssm:GetParameter"))).toBe(true);
    // Real-time pushes over the chat WebSocket: list members' connections, drop stale ones, post.
    expect(actionsOn("DataConnections")).toEqual(["dynamodb:DeleteItem", "dynamodb:Scan"]);
    expect(
      statements.some((st) => [st.Action].flat().includes("execute-api:ManageConnections")),
    ).toBe(true);
  });

  it("writes the API URL into config.json and outputs it", () => {
    const [entry] = Object.values(
      template.findResources("Custom::CDKBucketDeployment", {
        Properties: { Include: ["index.html", "config.json", "sw.js", "manifest.webmanifest"] },
      }),
    );
    expect(JSON.stringify(entry?.Properties?.SourceMarkers)).toMatch(/TasksApiHttpApi/);
    expect(template.findOutputs("TasksApiUrl")).not.toEqual({});
  });
});

describe("guest access", () => {
  it("creates the guests and admins groups in the user pool", () => {
    const groups = Object.values(template.findResources("AWS::Cognito::UserPoolGroup")).map(
      (g) => g.Properties.GroupName as string,
    );
    expect(groups.sort()).toEqual(["admins", "guests"]);
  });

  it("lets only the tasks Lambda invite people, and only in this pool", () => {
    const withCognito = Object.entries(template.findResources("AWS::IAM::Policy")).filter(([, p]) =>
      JSON.stringify(p).includes("cognito-idp:"),
    );
    // The calendar Lambda only lists the admins group (see calendar.test.ts);
    // `channel` and `user-cleanup` only check accounts exist (ListUsers, below);
    // Phase 62's team panel (admins only) creates staff/admin accounts and sets
    // their group (see admin-users.test.ts).
    expect(withCognito.map(([id]) => id.replace(/[0-9A-F]{8}$/, "")).sort()).toEqual([
      "ApichannelFnServiceRoleDefaultPolicy",
      "TasksApiAdminUsersFnServiceRoleDefaultPolicy",
      "TasksApiCalendarFnServiceRoleDefaultPolicy",
      "TasksApiFnServiceRoleDefaultPolicy",
      "UserSyncUserCleanupFnServiceRoleDefaultPolicy",
    ]);
    for (const [id, policy] of withCognito.filter(
      ([id]) => id.startsWith("Apichannel") || id.startsWith("UserSync"),
    )) {
      const cognito = (
        policy.Properties.PolicyDocument.Statement as Array<{ Action: string[]; Resource: unknown }>
      ).filter((st) => [st.Action].flat().some((a) => a.startsWith("cognito-idp:")));
      expect(
        cognito.map((st) => st.Action),
        id,
      ).toEqual(["cognito-idp:ListUsers"]);
      expect(JSON.stringify(cognito[0]?.Resource), id).toContain("AuthUserPool");
    }
    const tasksPolicy = withCognito.find(([id]) => id.startsWith("TasksApiFn"))?.[1];
    const statement = (
      tasksPolicy?.Properties.PolicyDocument.Statement as Array<{
        Action: string[];
        Resource: unknown;
      }>
    ).find((st) => [st.Action].flat().some((a) => a.startsWith("cognito-idp:")));
    expect([statement?.Action].flat().sort()).toEqual([
      "cognito-idp:AdminAddUserToGroup",
      "cognito-idp:AdminCreateUser",
      "cognito-idp:AdminDeleteUser",
      "cognito-idp:AdminGetUser",
      "cognito-idp:AdminListGroupsForUser",
    ]);
    expect(JSON.stringify(statement?.Resource)).toContain("AuthUserPool");
  });

  it("emails invitations with a link to the app", () => {
    const [pool] = Object.values(template.findResources("AWS::Cognito::UserPool"));
    const invite = pool?.Properties.AdminCreateUserConfig.InviteMessageTemplate;
    expect(invite.EmailSubject).toMatch(/invited/);
    expect(invite.EmailMessage).toContain("{####}");
    expect(invite.EmailMessage).toContain("https://slack.mindfultech.ec");
  });
});

describe("web push", () => {
  const statementsOf = (prefix: string) => {
    const policy = Object.entries(template.findResources("AWS::IAM::Policy")).find(([id]) =>
      id.startsWith(prefix),
    )?.[1];
    return (policy?.Properties?.PolicyDocument?.Statement ?? []) as Array<{
      Action: string | string[];
      Resource: unknown;
    }>;
  };

  it("stores subscriptions per user and device", () => {
    expect(
      matching("AWS::DynamoDB::Table", {
        TableName: "slack-dev-push-subscriptions",
        KeySchema: [
          { AttributeName: "userId", KeyType: "HASH" },
          { AttributeName: "sk", KeyType: "RANGE" },
        ],
      }),
    ).toHaveLength(1);
  });

  it("never puts VAPID keys in the template: Lambdas get the parameter's name only", () => {
    const json = template.toJSON() as { Parameters?: Record<string, unknown> };
    expect(JSON.stringify(json)).not.toMatch(/privateKey/);
    // No SSM resource nor deploy-time SSM lookup of the keys (only CDK's BootstrapVersion).
    // The one SSM parameter the stack creates is the User Pool ID for Discovery (Phase 68).
    const parameters = Object.values(template.findResources("AWS::SSM::Parameter"));
    expect(parameters.map((p) => p.Properties.Name)).toEqual(["/slack/dev/user-pool-id"]);
    expect(Object.keys(json.Parameters ?? {})).toEqual(["BootstrapVersion"]);
    for (const name of ["slack-dev-push", "slack-dev-message"]) {
      expect(
        matching("AWS::Lambda::Function", {
          FunctionName: name,
          Environment: { Variables: Match.objectLike({ VAPID_PARAMETER: "/slack/dev/vapid" }) },
        }),
      ).toHaveLength(1);
    }
  });

  it("lets push and message read this stage's VAPID parameter (message: its WhatsApp ones too)", () => {
    const ssmOf = (prefix: string) =>
      statementsOf(prefix).filter((st) => [st.Action].flat().some((a) => a.startsWith("ssm:")));
    const push = ssmOf("TasksApiPushFnServiceRoleDefaultPolicy");
    expect(push).toHaveLength(1);
    expect(push[0]?.Action).toBe("ssm:GetParameter");
    expect(JSON.stringify(push[0]?.Resource)).toContain(":parameter/slack/dev/vapid");
    // Phase 83: the message handler also reads the WhatsApp bridge's parameters and
    // Meta's token (infra/test/whatsapp.test.ts names each one); nothing with a wildcard.
    const message = ssmOf("ApimessageFnServiceRole");
    expect(message.every((st) => st.Action === "ssm:GetParameter")).toBe(true);
    const resources = message.map((st) => JSON.stringify(st.Resource));
    expect(resources.some((r) => r.includes(":parameter/slack/dev/vapid"))).toBe(true);
    expect(resources.every((r) => !r.includes("*"))).toBe(true);
  });

  it("gives the push Lambda only its own table", () => {
    const statements = statementsOf("TasksApiPushFnServiceRoleDefaultPolicy");
    const dynamo = statements.filter((st) =>
      [st.Action].flat().some((a) => a.startsWith("dynamodb:")),
    );
    expect(
      dynamo.every((st) => JSON.stringify(st.Resource).includes("DataPushSubscriptions")),
    ).toBe(true);
    expect(dynamo.flatMap((st) => [st.Action].flat()).sort()).toEqual([
      "dynamodb:DeleteItem",
      "dynamodb:PutItem",
    ]);
  });
});

describe("task archiving", () => {
  it("runs the archive Lambda once a day", () => {
    const rules = template.findResources("AWS::Events::Rule", {
      Properties: { Name: "slack-dev-archive-done-tasks" },
    });
    const [rule] = Object.values(rules) as Array<{
      Properties: { ScheduleExpression: string; Targets: Array<{ Arn: unknown }> };
    }>;
    expect(rule?.Properties.ScheduleExpression).toBe("cron(17 6 * * ? *)");
    expect(JSON.stringify(rule?.Properties.Targets[0]?.Arn)).toContain("TasksApiArchiveFn");
    expect(
      matching("AWS::Lambda::Function", {
        FunctionName: "slack-dev-archive-tasks",
        Timeout: 300,
        Environment: { Variables: Match.objectLike({ TASKS_TABLE: Match.anyValue() }) },
      }),
    ).toHaveLength(1);
  });

  it("archives tasks (scan, flag) and finishes interrupted board deletions, nothing else", () => {
    const policies = template.findResources("AWS::IAM::Policy");
    const policy = Object.entries(policies).find(([id]) =>
      id.startsWith("TasksApiArchiveFnServiceRoleDefaultPolicy"),
    )?.[1] as {
      Properties: {
        PolicyDocument: { Statement: Array<{ Action: string | string[]; Resource: unknown }> };
      };
    };
    const statements = policy.Properties.PolicyDocument.Statement;
    const on = (table: string) =>
      statements
        .filter((st) => JSON.stringify(st.Resource).includes(`"${table}`))
        .flatMap((st) => [st.Action].flat())
        .sort();
    expect(on("DataTasks")).toEqual([
      "dynamodb:BatchWriteItem", // orphaned tasks of a deleted board
      "dynamodb:Query",
      "dynamodb:Scan",
      "dynamodb:UpdateItem",
    ]);
    expect(on("DataBoards")).toEqual([
      "dynamodb:BatchGetItem",
      "dynamodb:BatchWriteItem",
      "dynamodb:DeleteItem",
      "dynamodb:Query",
      "dynamodb:Scan",
    ]);
    expect(on("DataChannels")).toEqual(["dynamodb:Scan", "dynamodb:UpdateItem"]);
    expect(on("DataMessages")).toEqual([]);
  });
});
