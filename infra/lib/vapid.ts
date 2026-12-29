import { ArnFormat, Stack } from "aws-cdk-lib";
import { PolicyStatement } from "aws-cdk-lib/aws-iam";
import type { IFunction } from "aws-cdk-lib/aws-lambda";
import { telegramParameterName, vapidParameterName, type Stage } from "./stage";

/**
 * Lets `fn` read (and decrypt) the parameter `name`, and nothing else in
 * Parameter Store. Decryption with the AWS-managed `aws/ssm` key needs no KMS
 * grant: its key policy allows use through SSM to principals of the account.
 */
export function grantReadParameter(fn: IFunction, name: string): void {
  const parameterArn = Stack.of(fn).formatArn({
    service: "ssm",
    resource: "parameter",
    resourceName: name.slice(1),
    arnFormat: ArnFormat.SLASH_RESOURCE_NAME,
  });
  fn.addToRolePolicy(
    new PolicyStatement({ actions: ["ssm:GetParameter"], resources: [parameterArn] }),
  );
}

/** This stage's VAPID parameter. */
export function grantReadVapid(fn: IFunction, stage: Stage): void {
  grantReadParameter(fn, vapidParameterName(stage));
}

/** What a function that notifies people reads: the VAPID keys and the Telegram bot. */
export function grantReadNotify(fn: IFunction, stage: Stage): void {
  grantReadVapid(fn, stage);
  grantReadParameter(fn, telegramParameterName(stage));
}

/**
 * Lets `fn` read the Secrets Manager secret `name` (this account, this
 * region), and no other. The ARN ends in a random suffix that changes if the
 * secret is ever recreated, hence the `-*`; the code reads it by name, through
 * Parameter Store's reference to Secrets Manager, which needs `GetParameter`
 * on that one reference besides `GetSecretValue` on the secret.
 */
export function grantReadSecret(fn: IFunction, name: string): void {
  const secretArn = Stack.of(fn).formatArn({
    service: "secretsmanager",
    resource: "secret",
    resourceName: `${name}-*`,
    arnFormat: ArnFormat.COLON_RESOURCE_NAME,
  });
  fn.addToRolePolicy(
    new PolicyStatement({ actions: ["secretsmanager:GetSecretValue"], resources: [secretArn] }),
  );
  grantReadParameter(fn, `/aws/reference/secretsmanager/${name}`);
}
