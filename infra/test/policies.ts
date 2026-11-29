import type { Template } from "aws-cdk-lib/assertions";

type Resources = ReturnType<Template["findResources"]>;

/**
 * Every role's permissions in `template`, in the shape of `AWS::IAM::Policy`
 * resources, wherever the template writes them.
 *
 * Functions' permissions live inside their role (`InlineFunctionPolicies`),
 * so there is no policy resource to find for them: each is returned here
 * under `<role's logical id, without its hash>DefaultPolicy`, the prefix a
 * policy next to the role would have (`TasksApiVaultFnServiceRoleDefaultPolicy`).
 * The policies that are still resources (the GitHub roles') come as they are.
 */
export function policiesOf(template: Template): Resources {
  const policies: Resources = { ...template.findResources("AWS::IAM::Policy") };
  for (const [roleId, role] of Object.entries(template.findResources("AWS::IAM::Role"))) {
    const inline = (role.Properties.Policies ?? []) as Array<{
      PolicyDocument: { Statement: unknown[] };
    }>;
    if (inline.length === 0) continue;
    policies[`${roleId.replace(/[0-9A-F]{8}$/, "")}DefaultPolicy`] = {
      Type: "AWS::IAM::Policy",
      Properties: {
        PolicyDocument: { Statement: inline.flatMap((p) => p.PolicyDocument.Statement) },
        Roles: [{ Ref: roleId }],
      },
    };
  }
  return policies;
}

/** One statement of a role's permissions. */
export type Statement = { Action: string | string[]; Resource: unknown; Condition?: unknown };

/** The statements of the role whose policy id starts with `prefix` (none: an empty list). */
export function roleStatements(template: Template, prefix: string): Statement[] {
  const policy = Object.entries(policiesOf(template)).find(([id]) => id.startsWith(prefix))?.[1];
  return (policy?.Properties?.PolicyDocument?.Statement ?? []) as Statement[];
}

/** The actions `statements` allow on `table` (its logical id prefix, e.g. "DataMessages"), sorted. */
export function actionsOn(statements: Statement[], table: string): string[] {
  return statements
    .filter((st) => JSON.stringify(st.Resource).includes(`"${table}`))
    .flatMap((st) => [st.Action].flat())
    .sort((a, b) => a.localeCompare(b));
}
