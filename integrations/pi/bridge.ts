import {spawn, type ChildProcessWithoutNullStreams} from "node:child_process";
import {randomUUID} from "node:crypto";
import {dirname, isAbsolute} from "node:path";

export type Outcome =
  | {status: "submitted"; id: string; values: Record<string, unknown>}
  | {status: "cancelled"};

export interface Reply {
  instance: string;
  revision: number;
  document?: {version: 1; nodes: unknown[]; formId: string};
  interactive: boolean;
  plain: string[];
  frame: {cursor: [number, number] | null; top: number; total: number};
  outcome: Outcome | null;
  draft: string | null;
}

export class Issue extends Error {}
const limit = 1 << 20;
const lost = "Review unavailable. Check the local tny-ui installation and start a fresh review.";

export function safe(s: string) {
  return s.replace(/[\x00-\x1f\x7f-\x9f\u061c\u200e\u200f\u2028-\u202e\u2066-\u2069]/gu, "�");
}

interface Request {
  resolve: (result: any) => void;
  reject: (error: Error) => void;
  timer: ReturnType<typeof setTimeout>;
  bytes: number;
  chunks: Buffer[];
}

// One private process and one outstanding request per live invocation. No
// restart or replay on a lost pipe, even if it closed during confirmation.
export class Bridge {
  private child: ChildProcessWithoutNullStreams;
  private instance = randomUUID();
  private session?: string;
  private id = 0;
  private pending?: Request;
  private closed = false;
  onLost?: () => void;

  constructor() {
    const configured = process.env.TNY_UI_BIN;
    if (configured && !isAbsolute(configured)) throw new Issue("TNY_UI_BIN must be an absolute path.");
    this.child = spawn(configured || "tny-ui", ["bridge", "--stdio"], {
      cwd: dirname(process.execPath),
      env: {PATH: process.env.PATH, SystemRoot: process.env.SystemRoot},
      windowsHide: true,
    });
    this.child.stderr.resume();
    this.child.stdout.on("data", (chunk: Buffer) => this.receive(chunk));
    for (const emitter of [this.child, this.child.stdin, this.child.stdout, this.child.stderr]) {
      emitter.on("error", () => this.close());
    }
    this.child.once("exit", () => this.close());
    this.child.stdout.once("end", () => this.close());
  }

  close() {
    if (this.closed) return;
    this.closed = true;
    if (this.pending) {
      clearTimeout(this.pending.timer);
      this.pending.reject(new Issue(lost));
      this.pending = undefined;
    }
    this.child.kill();
    this.onLost?.();
  }

  private receive(chunk: Buffer) {
    const request = this.pending;
    if (!request || (request.bytes += chunk.length) > limit + 1) return this.close();
    request.chunks.push(chunk);
    const newline = chunk.indexOf(10);
    if (newline < 0) return;
    if (newline !== chunk.length - 1) return this.close();
    let message;
    try {
      message = JSON.parse(Buffer.concat(request.chunks).toString("utf8"));
    } catch {
      return this.close();
    }
    if (message?.v !== 1 || message?.id !== this.id) return this.close();
    clearTimeout(request.timer);
    this.pending = undefined;
    if (message.ok === true && message.result) {
      request.resolve(message.result);
    } else if (["event", "document"].includes(message.error?.code) &&
               typeof message.error.message === "string") {
      request.reject(new Issue(safe(message.error.message).slice(0, 256)));
    } else {
      request.reject(new Issue(lost));
      this.close();
    }
  }

  private request(body: object) {
    return new Promise<any>((resolve, reject) => {
      if (this.closed || this.pending) throw new Issue(lost);
      const line = JSON.stringify({...body, v: 1, id: ++this.id}) + "\n";
      if (Buffer.byteLength(line) > limit) throw new Issue("Reduce the size of this request.");
      this.pending = {resolve, reject, timer: setTimeout(() => this.close(), 5000), chunks: [], bytes: 0};
      this.child.stdin.write(line);
    });
  }

  async open(source: string) {
    const hello = await this.request({op: "hello"});
    if (hello.maxLine !== limit || typeof hello.session !== "string" || !hello.session) {
      throw new Issue(lost);
    }
    this.session = hello.session;
    const reply = await this.send({op: "open", source, viewport: {width: 72, height: 80, images: "text"}});
    if (reply.document?.version !== 1 || reply.outcome !== null) throw new Issue(lost);
    return reply;
  }

  async send(op: object): Promise<Reply> {
    const reply = await this.request({...op, session: this.session, instance: this.instance, revision: 1});
    if (reply.instance !== this.instance || reply.revision !== 1) {
      this.close();
      throw new Issue(lost);
    }
    return reply;
  }
}
