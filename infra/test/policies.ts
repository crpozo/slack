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
