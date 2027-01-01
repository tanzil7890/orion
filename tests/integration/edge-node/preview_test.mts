import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { Client } from "../../../sdk/typescript/orion_edge.mts";

const path = process.argv[2];
const token = readFileSync(0, "utf8");
const make = (socket: string) => new Client(socket, token, process.getuid!());
const client = make(path);
assert(!JSON.stringify(client).includes(token));
await assert.rejects(make(join(dirname(path), "link")).execute("read"), { code: "forbidden" });
await assert.rejects(client.execute("echo", "λ".repeat(65)), { code: "invalid_argument" });
assert.equal((await client.execute("echo", "λ")).stdout, "λ");
const failed = await client.execute("fail");
assert.equal(failed.stderr, "bad");
assert.equal(failed.exit_code, 1);

const call = client.session();
const first = await call.start("identity", 500, 256, 16);
assert.deepEqual(first.frames[1].event, { type: "stdout", data: "a".repeat(16) });
const second = await make(path).session(call.cursor()).resume();
assert.deepEqual(second.frames[0].event, { type: "stdout", data: "b".repeat(16) });

const interactive = client.session();
await interactive.start("echo");
await interactive.stdin("a");
await interactive.heartbeat();
await interactive.windowUpdate(32);
const terminal = (await interactive.cancel()).frames[0].event;
assert.equal(terminal.type, "exit");
assert.equal(terminal.reason, "cancelled");

const uncertain = client.session();
await assert.rejects(uncertain.start("increment"), { code: "outcome_unknown" });
assert.deepEqual((await uncertain.resume()).frames[1].event, { type: "stdout", data: "1" });
await assert.rejects(client.execute("read"), { code: "unavailable", retry_after_ms: 100 });
await assert.rejects(client.execute("read"), { code: "precondition_failed" });
for (let i = 0; i < 5; i++) {
  await assert.rejects(client.execute("read"), { code: "invalid_response", message: "invalid_response" });
}
