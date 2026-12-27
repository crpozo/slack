import { expect, it } from "vitest";
import { ddb } from "../src/lib/ddb";

it("opens at most 8 connections to DynamoDB, and keeps them open", async () => {
  const handler = ddb.config.requestHandler as unknown as {
    configProvider: Promise<{ httpsAgent: { maxSockets: number; keepAlive: boolean } }>;
  };
  const { httpsAgent } = await handler.configProvider;
  expect(httpsAgent.maxSockets).toBe(8);
  expect(httpsAgent.keepAlive).toBe(true);
});
