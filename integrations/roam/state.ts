// A live server owns one private child per review. A lost process cannot be
// reconstructed from an old tool result. The browser supplies only values.
import { spawn } from "node:child_process";
import { randomUUID } from "node:crypto";
import { dirname, isAbsolute } from "node:path";
import type { Readable } from "node:stream";

const limit = 1 << 20;

async function* lines(stream: Readable) {
  let line = Buffer.alloc(0);
  for await (const bytes of stream) {
    if (line.length + bytes.length > limit) throw Error("Oversized response");
    line = Buffer.concat([line, bytes]);
    const end = line.indexOf(10);
    if (end < 0) continue;
    if (end !== line.length - 1) throw Error("Unexpected response");
    yield JSON.parse(line.toString("utf8"));
    line = Buffer.alloc(0);
  }
}

export type Owner = { thing: string; session: string; person: string };
export type Origin = Owner & { conversation: string; call: string };
export type Address = { token: string; conversation: string; call: string };

async function start(origin: Origin, source: string, signal: AbortSignal) {
  const binary = process.env.TNY_UI_BIN;
  if (!binary || !isAbsolute(binary)) throw Error("Configure an absolute TNY_UI_BIN");
  if (Buffer.byteLength(source) > 16384) throw Error("Oversized document");
  const token = randomUUID();
  const child = spawn(binary, ["bridge", "--stdio"], { cwd: dirname(binary), env: {}, stdio: "pipe" });
  const messages = lines(child.stdout);
  child.stderr.resume();
  let id = 0;
  let busy = false;
  let closed = false;
  const lifetime = setTimeout(stop, 15 * 60 * 1000);
  lifetime.unref();
  function stop() {
    if (closed) return;
    closed = true;
    signal.removeEventListener("abort", stop);
    clearTimeout(lifetime);
    child.kill();
  }
  signal.addEventListener("abort", stop, { once: true });
  child.once("error", stop);
  child.once("exit", stop);
  child.stdin.on("error", stop);

  async function request(body: object) {
    const data = JSON.stringify({ v: 1, id: ++id, ...body }) + "\n";
    if (closed || Buffer.byteLength(data) > limit) throw Error("Review unavailable");
    const timer = setTimeout(stop, 5000);
    try {
      child.stdin.write(data);
      const { value } = await messages.next();
      if (value?.id !== id || value?.v !== 1 || closed) throw Error("Review lost");
      if (!value.ok) {
        if (value.error?.code === "event") return null;
        throw Error("Review rejected");
      }
      return value.result;
    } catch (error) {
      stop();
      throw error;
    } finally {
      clearTimeout(timer);
    }
  }

  try {
    const hello = await request({ op: "hello" });
    const address = { session: hello.session, instance: token, revision: 1 };
    const opened = await request({
      ...address,
      op: "open",
      source,
      viewport: { width: 72, height: 80, images: "text" },
    });
    if (opened?.document?.version !== 1 || opened.outcome !== null) throw Error("No document");
    type Node = { kind: string; attrs: Record<string, string>; children: Node[] };
    const submits = (nodes: Node[]): number =>
      nodes.reduce(
        (n, node) =>
          n + Number(node.kind === "button" && node.attrs.action === "submit") + submits(node.children),
        0,
      );
    // The bridge's answer operation is unambiguous only with one submit.
    const interactive = opened.interactive && submits(opened.document.nodes) === 1;
    const destination = {
      session: origin.session,
      conversation: origin.conversation,
      call: origin.call,
    };
    const document = JSON.stringify({ document: opened.document, values: opened.values, destination });
    // A viewport can hide even short lines above or below its focus.
    // Fall back to the bounded validated source, presented as literal text.
    const preview = opened.plain.join("\n");
    const complete = opened.frame.top === 0 && opened.frame.total === opened.plain.length;
    const receipt = {
      version: 1,
      status: "preview",
      interactive,
      review: origin.thing,
      token,
      call: origin.call,
      conversation: origin.conversation,
      summary: complete && Buffer.byteLength(preview) <= 16384 ? preview : source,
    };
    if (!interactive) stop();
    const allowed = (who: Owner, address: Address) =>
      !closed &&
      !busy &&
      address.token === token &&
      who.thing === origin.thing &&
      who.session === origin.session &&
      who.person === origin.person &&
      address.conversation === origin.conversation &&
      address.call === origin.call;
    return {
      receipt,
      allowed,
      stop,
      get closed() {
        return closed;
      },
      inspect: () => document,
      finish: async (cancel: boolean, fields: string) => {
        if (closed || busy) throw Error("Already closed");
        busy = true;
        try {
          const response = await request(
            cancel
              ? { ...address, op: "input", event: { type: "cancel" } }
              : { ...address, op: "answer", values: JSON.parse(fields) },
          );
          if (signal.aborted) throw Error("Review withdrawn");
          if (!response) return JSON.stringify({ status: "invalid" });
          stop();
          if (cancel && response.outcome?.status === "cancelled")
            return JSON.stringify({ status: "cancelled" });
          if (
            !cancel &&
            response.outcome?.status === "submitted" &&
            typeof response.draft === "string"
          ) {
            return JSON.stringify({ status: "submitted", draft: response.draft, destination });
          }
          throw Error("Unexpected outcome");
        } finally {
          busy = false;
        }
      },
    };
  } catch (error) {
    stop();
    throw error;
  }
}

type Slot = { controller: AbortController; origin: Origin; live?: Awaited<ReturnType<typeof start>> };

// Index solely by the trusted Roam thing. A receipt never selects a session,
// conversation, person or process. Rotating the slot before awaiting launch
// revokes even an entire copied receipt from the preceding conversation.
export class ReviewStore {
  private slots = new Map<string, Slot>();

  revoke(thing: string) {
    const previous = this.slots.get(thing);
    this.slots.delete(thing);
    previous?.controller.abort();
  }

  async present(origin: Origin, source: string) {
    const previous = this.slots.get(origin.thing);
    if (previous?.origin.call === origin.call && previous.origin.conversation === origin.conversation) {
      throw Error("Repeated call");
    }
    this.revoke(origin.thing);
    for (const [key, slot] of this.slots) if (slot.live?.closed) this.slots.delete(key);
    if (this.slots.size >= 32) throw Error("Reviews busy");
    const slot: Slot = { controller: new AbortController(), origin };
    this.slots.set(origin.thing, slot);
    try {
      const live = await start(origin, source, slot.controller.signal);
      if (slot.controller.signal.aborted || this.slots.get(origin.thing) !== slot) {
        live.stop();
        throw Error("Review withdrawn");
      }
      slot.live = live;
      return live.receipt;
    } catch (error) {
      if (this.slots.get(origin.thing) === slot) this.revoke(origin.thing);
      throw error;
    }
  }

  current(owner: Owner, address: Address) {
    const live = this.slots.get(owner.thing)?.live;
    return live?.allowed(owner, address) ? live : undefined;
  }
}
