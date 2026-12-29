/**
 * Links someone's Telegram, so what they get as a push also reaches them there.
 * The bot is created once, by hand, with @BotFather (`/newbot`); this asks for
 * its token the first time (typed here, not shown) and keeps it, with who
 * linked their chat, in ONE SecureString parameter `/slack/<stage>/telegram`
 * (Parameter Store standard tier: free). CloudFormation never sees it: the
 * Lambdas read it at runtime, at most five minutes later.
 *
 *   pnpm --filter infra telegram <dev|prod> --email you@example.com
 *   ... --email you@example.com --remove   # stop sending to that person
 *   ... --email you@example.com --token    # ask for the token again (it was changed)
 */
import { randomBytes } from "node:crypto";
import { createInterface } from "node:readline/promises";
import { Writable } from "node:stream";
import { CloudFormationClient, DescribeStacksCommand } from "@aws-sdk/client-cloudformation";
import { DynamoDBClient } from "@aws-sdk/client-dynamodb";
import {
  GetParameterCommand,
  ParameterNotFound,
  PutParameterCommand,
  SSMClient,
} from "@aws-sdk/client-ssm";
import { DynamoDBDocumentClient, paginateScan } from "@aws-sdk/lib-dynamodb";
import { telegramParameterName } from "../lib/stage";
import { botApi, waitForStart, type TelegramConfig } from "./telegram/link";

const LINK_MINUTES = 5;

function fail(message: string): never {
  console.error(message);
  process.exit(1);
}

const args = process.argv.slice(2);
const stage = args[0];
const emailIndex = args.indexOf("--email");
const email = emailIndex >= 0 ? args[emailIndex + 1]?.trim().toLowerCase() : undefined;
if ((stage !== "dev" && stage !== "prod") || !email?.includes("@")) {
  fail("Usage: telegram.ts <dev|prod> --email you@example.com [--remove] [--token]");
}

const region = process.env.AWS_REGION ?? "us-east-1";
const name = telegramParameterName(stage);
const ssm = new SSMClient({ region });

async function readConfig(): Promise<TelegramConfig | null> {
  try {
    const { Parameter } = await ssm.send(
      new GetParameterCommand({ Name: name, WithDecryption: true }),
    );
    return JSON.parse(Parameter?.Value ?? "null") as TelegramConfig | null;
  } catch (err) {
    if (err instanceof ParameterNotFound) return null;
    throw err;
  }
}

async function saveConfig(config: TelegramConfig): Promise<void> {
  await ssm.send(
    new PutParameterCommand({
      Name: name,
      Type: "SecureString",
      Tier: "Standard",
      Overwrite: true,
      Description: "Telegram bot {botToken, appUrl, chats} (see infra/scripts/telegram.ts)",
      Value: JSON.stringify(config),
    }),
  );
}

async function userIdOf(address: string): Promise<string | undefined> {
  const client = DynamoDBDocumentClient.from(new DynamoDBClient({ region }));
  for await (const page of paginateScan({ client }, { TableName: `slack-${stage}-users` })) {
    const row = page.Items?.find((item) => String(item.email).toLowerCase() === address);
    if (row) return String(row.userId);
  }
  return undefined;
}

/** The stack's `AppUrl` output: where the notifications' button leads. */
async function appUrl(): Promise<string> {
  const StackName = stage === "prod" ? "SlackProd" : "SlackDev";
  const { Stacks } = await new CloudFormationClient({ region }).send(
    new DescribeStacksCommand({ StackName }),
  );
  const url = Stacks?.[0]?.Outputs?.find((o) => o.OutputKey === "AppUrl")?.OutputValue;
  return url?.replace(/\/$/, "") ?? fail(`${StackName} has no AppUrl output: is it deployed?`);
}

/** Asks without showing what is typed. */
async function askHidden(question: string): Promise<string> {
  process.stdout.write(question);
  const output = new Writable({ write: (_chunk, _encoding, done) => done() });
  const prompt = createInterface({ input: process.stdin, output, terminal: true });
  // Ctrl+C on the hidden prompt would otherwise be swallowed by it.
  prompt.on("SIGINT", () => process.exit(130));
  const answer = await prompt.question("");
  prompt.close();
  console.log();
  return answer.trim();
}

const userId = (await userIdOf(email)) ?? fail(`Nobody in slack-${stage}-users has that email.`);
const current = await readConfig();

if (args.includes("--remove")) {
  if (!current?.chats[userId]) fail("That person has no Telegram linked.");
  delete current.chats[userId];
  await saveConfig(current);
  console.log("Unlinked. The last notifications may still arrive for up to five minutes.");
  process.exit(0);
}

const botToken =
  current && !args.includes("--token")
    ? current.botToken
    : await askHidden("Bot token from @BotFather (it won't be shown): ");
if (!/^\d+:[\w-]+$/.test(botToken)) fail("That doesn't look like a bot token.");

const call = botApi(botToken);
const url = await appUrl();
const bot = await call<{ username: string }>("getMe");

const code = randomBytes(12).toString("hex");
console.log(`\nOpen this on the Telegram to link and press Start (${LINK_MINUTES} minutes):`);
console.log(`\n  https://t.me/${bot.username}?start=${code}\n`);
const chatId =
  (await waitForStart(call, code, Date.now() + LINK_MINUTES * 60_000)) ??
  fail("Nobody pressed Start. Nothing was saved; run it again.");

// Before saving: if Telegram refuses this one, it would refuse every notification.
await call("sendMessage", {
  chat_id: chatId,
  text: "Listo: aquí te llegarán tus avisos cuando no tengas la app al frente.",
  reply_markup: { inline_keyboard: [[{ text: "Abrir", url: `${url}/app` }]] },
});
await saveConfig({ botToken, appUrl: url, chats: { ...current?.chats, [userId]: chatId } });
console.log(`Linked, and saved in ${name}. Notifications start within five minutes.`);
