// Internal Unix edge client. Node 22.17+ with --experimental-strip-types.
import { randomBytes } from "node:crypto";
import { lstatSync } from "node:fs";
import { createConnection } from "node:net";
import { dirname, isAbsolute } from "node:path";

const MAX = 8192;
const CODES = new Set(`
    invalid_argument not_found conflict unsupported_capability resource_exhausted
    deadline_exceeded outcome_unknown unavailable internal cancelled idempotency_key_reused
    precondition_failed unauthenticated forbidden stale_fence incompatible_template
    payload_too_large method_not_allowed unsupported_media_type
`.trim().split(/\s+/));

export type Component = "read" | "increment" | "identity" | "fail" | "echo";
export type Cursor = {
  exec_id: string; resume_token: string; sequence: number; ack_sequence: number;
};
export type Exit = {
  type: "exit"; code: number | null; signal: null; reason: string;
  started_ms: number; ended_ms: number; duration_us: number;
  stdout_bytes: number; stderr_bytes: number;
};
export type Frame = {
  sequence: number; stream_id: 0 | 1 | 2;
  event: { type: "status"; state: "started" } | { type: "stdout" | "stderr"; data: string } | Exit;
};
export type Batch = { version: 1; exec_id: string; next_sequence: number; frames: Frame[] };
type Request = Cursor & { version: 1; event: { type: string; [key: string]: unknown } };
type Send = (frame: Request) => Promise<Batch>;

export class EdgeError extends Error {
  readonly code: string;
  readonly retry_after_ms: number | null;
  constructor(code: string, delay: number | null = null) {
    super(code);
    this.code = code;
    this.retry_after_ms = delay;
  }
}

function check(value: unknown, code = "invalid_response"): asserts value {
  if (!value) throw new EdgeError(code);
}

function integer(n: number, min = 0, max = 0xffffffff) {
  return Number.isSafeInteger(n) && n >= min && n <= max;
}

function size(s: unknown) {
  return typeof s === "string" && s.length <= 256 && Buffer.from(s).toString() === s
    ? Buffer.byteLength(s) : -1;
}

function newCursor(): Cursor {
  const bytes = randomBytes(16);
  bytes.writeUIntBE(Date.now(), 0, 6);
  bytes[6] = (bytes[6] & 15) | 0x70;
  bytes[8] = (bytes[8] & 63) | 0x80;
  const id = bytes.toString("hex");
  return {
    exec_id: "req_" + [id.slice(0, 8), id.slice(8, 12), id.slice(12, 16),
      id.slice(16, 20), id.slice(20)].join("-"),
    resume_token: randomBytes(32).toString("hex"), sequence: 1, ack_sequence: 0,
  };
}

function socketId(path: string, uid: number) {
  // Reject symlink substitution and writable ancestors except a root sticky directory.
  for (let dir = dirname(path); ; dir = dirname(dir)) {
    const st = lstatSync(dir);
    check(st.isDirectory() && (st.uid === 0 || st.uid === uid), "forbidden");
    if (dir === dirname(path)) check((st.mode & 0o027) === 0, "forbidden");
    else if (st.mode & 0o022) check(st.uid === 0 && (st.mode & 0o1000), "forbidden");
    if (dir === dirname(dir)) break;
  }
  const st = lstatSync(path, { bigint: true });
  check(st.isSocket() && st.uid === BigInt(uid) && (st.mode & 7n) === 0n, "forbidden");
  return [st.dev, st.ino].join("/");
}

function decode(raw: Buffer): Batch {
  const reply = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(raw));
  check(reply && typeof reply === "object");
  if ("error" in reply) {
    const delay = reply.retry_after_ms ?? null;
    check(CODES.has(reply.error) && (delay === null || integer(delay)));
    throw new EdgeError(reply.error, delay);
  }
  check(Object.keys(reply).length === 1 && reply.batch && typeof reply.batch === "object");
  return reply.batch;
}

function validate(batch: Batch, cursor: Cursor) {
  check(batch.exec_id === cursor.exec_id && batch.version === 1 && Array.isArray(batch.frames));
  check(integer(batch.next_sequence, cursor.sequence + 1, 4097));
  let ack = cursor.ack_sequence;
  check(ack !== 0 || batch.frames.length > 0);
  let remaining = 256;
  for (const [i, frame] of batch.frames.entries()) {
    check(frame?.event && frame.sequence === ++ack);
    const event = frame.event;
    check((ack === 1) === (event.type === "status"));
    switch (event.type) {
      case "status":
        check(frame.stream_id === 0 && event.state === "started");
        break;
      case "stdout":
      case "stderr": {
        check(frame.stream_id === (event.type === "stdout" ? 1 : 2));
        const n = size(event.data);
        check(n >= 1 && n <= Math.min(16, remaining));
        remaining -= n;
        break;
      }
      case "exit":
        check(frame.stream_id === 0 && i + 1 === batch.frames.length && event.signal === null);
        check(event.reason === "exited"
          ? event.code !== null && integer(event.code, 0, 1)
          : CODES.has(event.reason) && event.code === null);
        check([event.started_ms, event.ended_ms, event.duration_us, event.stdout_bytes,
          event.stderr_bytes].every(n => integer(n, 0, Number.MAX_SAFE_INTEGER)));
        break;
      default:
        throw new EdgeError("invalid_response");
    }
  }
  return ack;
}

export class Client {
  #path: string;
  #token: string;
  #uid: number;

  constructor(path: string, token: string, edgeUid = 60976) {
    check(isAbsolute(path) && !path.split("/").includes("..") && integer(edgeUid)
      && typeof token === "string" && /^[a-f0-9]{1,3072}$/.test(token), "invalid_argument");
    this.#path = path;
    this.#token = token;
    this.#uid = edgeUid;
  }

  async #exchange(frame: Request): Promise<Batch> {
    const data = Buffer.from(JSON.stringify({ token: this.#token, frame }));
    check(data.length <= MAX, "payload_too_large");
    const header = Buffer.alloc(4);
    header.writeUInt32BE(data.length);
    let sent = false;
    try {
      const inode = socketId(this.#path, this.#uid);
      return await new Promise<Batch>((resolve, reject) => {
        const socket = createConnection(this.#path);
        const buffer = Buffer.alloc(MAX + 4);
        let offset = 0;
        const timer = setTimeout(() => finish(), 4000);
        function finish(err?: unknown, batch?: Batch) {
          clearTimeout(timer);
          socket.destroy();
          if (batch) resolve(batch);
          else reject(err instanceof EdgeError ? err
            : new EdgeError(sent ? "outcome_unknown" : "unavailable"));
        }
        socket.once("connect", () => {
          try {
            check(socketId(this.#path, this.#uid) === inode, "forbidden");
            sent = true;
            socket.write(Buffer.concat([header, data]));
          } catch (error) { finish(error); }
        });
        socket.on("data", (part: Buffer) => {
          try {
            check(offset + part.length <= buffer.length);
            offset += part.copy(buffer, offset);
            if (offset < 4) return;
            const count = buffer.readUInt32BE();
            check(count > 0 && count <= MAX && offset <= count + 4);
            if (offset === count + 4) finish(null, decode(buffer.subarray(4, offset)));
          } catch (error) {
            finish(error instanceof EdgeError ? error : new EdgeError("invalid_response"));
          }
        });
        socket.once("error", finish);
        socket.once("end", () => finish());
      });
    } catch (error) {
      if (error instanceof EdgeError) throw error;
      throw new EdgeError(sent ? "outcome_unknown" : "unavailable");
    }
  }

  session(cursor?: Cursor) {
    return new Session(frame => this.#exchange(frame), cursor);
  }

  async execute(component: Component, data?: string, timeoutMs = 500, limit = 256) {
    check(component === "echo" ? size(data) >= 1 && size(data) <= 128 : data === undefined,
      "invalid_argument");
    const call = this.session();
    const { frames } = await call.start(component, timeoutMs, limit);
    if (data !== undefined && frames.at(-1)?.event.type !== "exit") {
      frames.push(...(await call.stdin(data, true)).frames);
    }
    const exit = frames.at(-1)?.event;
    check(exit?.type === "exit");
    const result = { stdout: "", stderr: "", exit_code: exit.code, exit };
    for (const { event } of frames) {
      if (event.type === "stdout" || event.type === "stderr") result[event.type] += event.data;
    }
    check(size(result.stdout) === exit.stdout_bytes && size(result.stderr) === exit.stderr_bytes);
    return result;
  }
}

// A session has one sequential producer. Each request acknowledges the last delivered batch.
export class Session {
  #position: Cursor;
  #send: Send;
  #started: boolean;
  #busy = false;
  #ended = false;

  constructor(send: Send, cursor?: Cursor) {
    this.#send = send;
    this.#started = cursor !== undefined;
    const { exec_id, resume_token, sequence, ack_sequence } = cursor ?? newCursor();
    check(typeof exec_id === "string" && typeof resume_token === "string" && /^req_[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(exec_id)
      && /^[a-f0-9]{64}$/.test(resume_token) && resume_token !== "0".repeat(64)
      && integer(sequence, 1, 4096) && integer(ack_sequence),
      "invalid_argument");
    this.#position = { exec_id, resume_token, sequence, ack_sequence };
  }

  /** Secret reconnect state. Never log the cursor. */
  cursor(): Cursor { return { ...this.#position }; }

  async #event(event: Request["event"]) {
    check(!this.#busy && !this.#ended && this.#started !== (event.type === "start"), "conflict");
    this.#started = true;
    this.#busy = true;
    try {
      const batch = await this.#send({ ...this.#position, version: 1, event });
      this.#position.ack_sequence = validate(batch, this.#position);
      this.#position.sequence = batch.next_sequence;
      this.#ended = event.type === "close" || batch.frames.at(-1)?.event.type === "exit";
      return batch;
    } finally {
      this.#busy = false;
    }
  }

  start(component: Component, timeout_ms = 500, limit = 256, window = 256) {
    check(["read", "increment", "identity", "fail", "echo"].includes(component)
      && integer(timeout_ms, 10, 3000) && integer(limit, 1, 256) && integer(window, 0, 256),
      "invalid_argument");
    return this.#event({ type: "start", component, timeout_ms, limit, window });
  }

  stdin(data: string, end = false) {
    check(size(data) >= 0 && size(data) <= 128 && typeof end === "boolean" && (data || end),
      "invalid_argument");
    return this.#event({ type: "stdin", data, end });
  }

  windowUpdate(window = 256) {
    check(integer(window, 0, 256), "invalid_argument");
    return this.#event({ type: "window_update", window });
  }

  resume(window = 256) {
    check(integer(window, 0, 256), "invalid_argument");
    return this.#event({ type: "resume", window });
  }

  heartbeat() { return this.#event({ type: "heartbeat" }); }
  cancel() { return this.#event({ type: "cancel" }); }
  close() { return this.#event({ type: "close" }); }
}
