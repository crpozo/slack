import { type IAspect, Lazy } from "aws-cdk-lib";
import { type CfnPolicy, type CfnRole, Policy, Role } from "aws-cdk-lib/aws-iam";
import type { IConstruct } from "constructs";

/** The name of a function role's permissions, inside the role (see `InlineFunctionPolicies`). */
export const INLINE_POLICY_NAME = "Permissions";

/**
 * Writes each Lambda function's permissions inside its role (`Policies` of the
 * `AWS::IAM::Role`) instead of as an `AWS::IAM::Policy` resource next to it.
 *
 * The CDK gives every role that is granted something a `DefaultPolicy`: one
 * more CloudFormation resource per function, of a stack limited to 500. In IAM
 * both are the same thing, an inline policy of the role, so the functions'
 * permissions don't change: the statements are the very document the grants
 * built (`grant…`, `addToRolePolicy`), which keep working as before.
 *
 * Only functions' own roles (`ServiceRole`, the id the CDK gives them): the
 * GitHub roles keep their policies as they are.
 *
 * `INLINE_POLICY_NAME` must never be a name the stack once gave a
 * `DefaultPolicy` (those are long generated ids): removing that resource
 * deletes the inline policy of that name from the role.
 *
 * Going back takes two deploys. Removing this aspect in one would have
 * CloudFormation empty each role (an update) before it creates the role's
 * `AWS::IAM::Policy` again (which depends on the role): seconds in which the
 * functions are denied everything. First deploy both (keep `Policies`, let the
 * policy resources be created too), then drop `Policies`.
 */
export class InlineFunctionPolicies implements IAspect {
  visit(node: IConstruct): void {
    if (!(node instanceof Role) || node.node.id !== "ServiceRole") return;
    const policy = node.node.tryFindChild("DefaultPolicy");
    if (!(policy instanceof Policy)) return;
    const cfnRole = node.node.defaultChild as CfnRole;
    const cfnPolicy = policy.node.defaultChild as CfnPolicy;
    // A role that already has inline policies of its own is left alone.
    if (cfnRole.policies !== undefined) return;
    cfnRole.policies = Lazy.any({
      produce: () =>
        policy.document.isEmpty
          ? undefined
          : [{ policyName: INLINE_POLICY_NAME, policyDocument: policy.document }],
    });
    // The CDK's own switch for a policy with nothing to say: the resource is
    // left out of the template, and so are dependencies on it (what waited
    // for the policy already waits for the role, which now carries it).
    Object.defineProperty(cfnPolicy, "shouldSynthesize", { value: () => false });
  }
}
