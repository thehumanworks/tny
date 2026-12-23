import type {ExtensionAPI, ExtensionContext} from "@earendil-works/pi-coding-agent";
import {Text} from "@earendil-works/pi-tui";
import {Type} from "typebox";
import {Bridge, Issue, safe, type Reply} from "./bridge.ts";
import {review} from "./review.ts";

const header = "---\ntny: 1\n---\n";
const example = header + [
  '<form id="reply">',
  '  <input id="note" label="Note" required />',
  '  <check id="follow">Follow up</check>',
  '  <button action="submit">Stage reply</button>',
  '</form>',
].join("\n");

function failure(error: unknown) {
  const message = error instanceof Issue ? error.message : "Review lost. Start a fresh review.";
  return {
    content: [{type: "text" as const, text: message}],
    details: {version: 1, status: "unavailable", outcome: null},
  };
}

function bounded(text: string, incomplete = false) {
  const max = 65536;
  if (text.length <= max && !incomplete) return text;
  return text.slice(0, max).replace(/[\uD800-\uDBFF]$/, "") + "\n[Shortened. See the full source in the tool details.]";
}

function receipt(source: string, opened: Reply, result?: Reply) {
  const outcome = result?.outcome ?? null;
  const status = outcome?.status ?? "preview";
  const preview = bounded(opened.plain.map(safe).join("\n"),
    opened.frame.top > 0 || opened.plain.length < opened.frame.total);
  const summary = outcome?.status === "submitted" ? result?.draft : undefined;
  const text = outcome ? JSON.stringify(outcome) : "Preview only. No answer was collected.\n" + preview;
  return {
    content: [{type: "text" as const, text}],
    details: {version: 1, source, document: opened.document, status, outcome, summary},
  };
}

export default function tny(pi: ExtensionAPI) {
  let active: Bridge | undefined;
  const used = new Set<string>();
  pi.on("session_shutdown", () => active?.close());
  pi.on("session_tree", () => active?.close());

  async function run(source: string, ctx: ExtensionContext, signal?: AbortSignal) {
    if (active || signal?.aborted) throw new Issue("No available interaction. Start a fresh review.");
    if (typeof source !== "string" || Buffer.byteLength(source) > 16384) {
      throw new Issue("Provide one tny-md document of at most 16,384 UTF-8 bytes.");
    }
    const bridge = active = new Bridge();
    const abort = () => bridge.close();
    signal?.addEventListener("abort", abort, {once: true});
    try {
      const opened = await bridge.open(source);
      if (!opened.interactive || ctx.mode !== "tui" || !ctx.hasUI) {
        // Fit the complete preview where possible. A longer document still
        // carries its full validated source and an explicit truncation notice.
        const view = opened.frame.total <= opened.plain.length ? opened :
          await bridge.send({op: "render", viewport: {width: 72, height: 512, images: "text"}});
        return {receipt: receipt(source, {...view, document: opened.document}), draft: null};
      }
      const result = await review(ctx, bridge, opened);
      if (!result?.outcome || signal?.aborted) throw new Issue("Review interrupted. Start a fresh review.");
      return {receipt: receipt(source, opened, result), draft: result.draft};
    } finally {
      signal?.removeEventListener("abort", abort);
      bridge.close();
      active = undefined;
    }
  }

  pi.registerTool({
    name: "tny_review",
    label: "tny review",
    description: "Ask once for a structured form answer. Supply a complete tny: 1 Markdown file. A preview or cancellation is never an answer or permission.",
    parameters: Type.Object({
      source: Type.String({description: "UTF-8 Markdown beginning with ---\\ntny: 1\\n---\\n. Use built-in components only."}),
    }, {additionalProperties: false}),
    executionMode: "sequential",
    async execute(call, {source}, signal, _update, ctx) {
      const key = JSON.stringify([ctx.sessionManager.getSessionId(), call]);
      if (used.has(key) || ctx.sessionManager.getEntries().some(e =>
        e.type === "message" && e.message.role === "toolResult" && e.message.toolCallId === call)) {
        return failure(new Issue("This tool call has already finished. Request a fresh review."));
      }
      used.add(key);
      try {
        return (await run(source, ctx, signal)).receipt;
      } catch (error) {
        return failure(error);
      }
    },
    renderCall(_args, theme) {
      // Streaming arguments and archived messages are untrusted and inert.
      return new Text(theme.fg("toolTitle", theme.bold("tny review")), 0, 0);
    },
    renderResult(result, {isPartial}, theme) {
      const message = result.content[0];
      const text = message?.type === "text" ? message.text : "";
      const details = result.details as {status?: string; summary?: string} | undefined;
      if (details?.status === "submitted" && typeof details.summary === "string") {
        return new Text(theme.fg("success", "Submitted · ") + bounded(safe(details.summary)), 0, 0);
      }
      if (details?.status === "cancelled") return new Text(theme.fg("warning", "Cancelled"), 0, 0);
      const row = isPartial ? "Review in progress" : bounded(text.split("\n").map(safe).join("\n"));
      return new Text(theme.fg("muted", row), 0, 0);
    },
  });

  // A locally opened example returns to the composer. It never starts a turn.
  pi.registerCommand("tny", {
    description: "Review a local example or /tny <markup> and stage an unsent draft",
    async handler(args, ctx) {
      if (ctx.mode !== "tui" || !ctx.hasUI) return;
      const source = !args || args === "review" ? example : args.startsWith("---") ? args : header + args;
      try {
        const {receipt, draft} = await run(source, ctx);
        if (draft) {
          const current = ctx.ui.getEditorText();
          ctx.ui.setEditorText((current ? current + "\n" : "") + "Reviewed · " + draft);
        } else {
          ctx.ui.notify(receipt.content[0].text);
        }
      } catch (error) {
        ctx.ui.notify(failure(error).content[0].text, "warning");
      }
    },
  });
}
