// Offline test provider. Loaded only in an isolated Pi process by ui_pi.py.
import {appendFileSync} from "node:fs";
import {createAssistantMessageEventStream, getCurrentTools} from "@earendil-works/pi-ai";
import {Type} from "typebox";
import {Text} from "@earendil-works/pi-tui";

const name = process.env.TNY_PI_PROBE ? "native_probe" : "tny_review";
const log = (entry) => appendFileSync(process.env.TNY_PI_LOG, JSON.stringify(entry) + "\n");

export default function (pi) {
  // Prove the host API separately, before involving the bridge.
  if (name === "native_probe") {
    pi.registerTool({
      name, label: "Native probe", description: "Test the focused input API",
      parameters: Type.Object({}),
      async execute(_id, _args, _signal, _update, ctx) {
        if (ctx.mode !== "tui") throw new Error("Expected a real terminal");
        const text = await ctx.ui.custom((tui, _theme, keys, done) => {
          let value = "";
          return {
            invalidate() {},
            render(width) { return [("Native probe > " + value).slice(0, width)] },
            handleInput(data) {
              if (keys.matches(data, "tui.select.confirm")) return done(value);
              value += data;
              tui.requestRender();
            },
          };
        });
        return {content: [{type: "text", text}], details: {text}};
      },
      renderResult(result) { return new Text("Probe answer " + result.details.text, 0, 0) },
    });
  }
  let turn = 0;
  let firstCall;
  pi.on("tool_call", (_event, ctx) => {
    if (turn === 1 && name === "tny_review" && ctx.mode === "tui") ctx.ui.setEditorText("Unsent draft");
  });
  pi.on("tool_result", (event, ctx) => {
    log({event: "result", mode: ctx.mode, details: event.details, content: event.content, error: event.isError});
  });
  pi.on("input", event => { log({event: "input", text: event.text}); });
  pi.registerProvider("tny-local", {
    baseUrl: "http://127.0.0.1:1",
    apiKey: "offline-fixture",
    api: "tny-local-script",
    models: [{
      id: "script", name: "Local script", reasoning: false, input: ["text"],
      cost: {input: 0, output: 0, cacheRead: 0, cacheWrite: 0},
      contextWindow: 65536, maxTokens: 2000
    }],
    streamSimple(model, context) {
      const stream = createAssistantMessageEventStream();
      const message = {
        role: "assistant", content: [], api: model.api, provider: model.provider,
        model: model.id, timestamp: Date.now(), stopReason: "pending",
        usage: {input: 0, output: 0, cacheRead: 0, cacheWrite: 0, totalTokens: 0,
          cost: {input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0}},
      };
      const last = context.messages.at(-1);
      const tools = getCurrentTools(context.messages).map(t => t.name);
      log({event: "provider", tools, role: last.role, result: last.role === "toolResult" ? last.content : null});
      stream.push({type: "start", partial: message});
      const emit = (type, data = {}) => stream.push({type, contentIndex: 0, partial: message, ...data});
      if (last.role === "user" && tools.includes(name)) {
        const prompt = JSON.stringify(last.content);
        const id = "call-" + ++turn;
        firstCall ??= id;
        const block = {type: "toolCall", id: prompt.includes("repeat") ? firstCall : id, name, arguments: {}};
        message.content.push(block);
        emit("toolcall_start");
        if (name === "tny_review") {
          const source = prompt.includes("invalid") ? "---\ntny: 1\n---\n\x1b]52;invalid\x07" :
            prompt.includes("proof") ? process.env.TNY_PI_PRINT : process.env.TNY_PI_SOURCE;
          block.arguments = {source};
        }
        emit("toolcall_delta", {delta: JSON.stringify(block.arguments)});
        emit("toolcall_end", {toolCall: block});
        message.stopReason = "toolUse";
      } else {
        const text = process.env.TNY_PI_DASHBOARD ?? (last.role === "toolResult" ? "LOCAL RECEIVED " + turn : "NO TOOL");
        message.content.push({type: "text", text});
        emit("text_start");
        emit("text_delta", {delta: text});
        emit("text_end", {content: text});
        message.stopReason = "stop";
      }
      stream.push({type: "done", reason: message.stopReason, message});
      stream.end();
      return stream;
    },
  });
}
