// Pi 1.11+ read-only dashboard renderer. See integrations/pi-inline for the Rust source.
import {gunzipSync} from "node:zlib";
import type {ExtensionAPI} from "@earendil-works/pi-coding-agent";

type Api = {
  memory: WebAssembly.Memory;
  input(): number;
  render(bytes: number, width: number): number;
  length(): number;
};

const example = [
  "```tny-md", "---", "tny: 1", "---",
  '<box title="Release"><progress label="Tests" value="75" /><text>3 of 4 checks</text></box>',
  "```",
].join("\n");

// Use an inline code span per line. The longest backtick run in a label
// determines its delimiter, so labels cannot introduce Markdown or links.
function literal(line: string) {
  const clean = line.trimEnd().replace(/[\u0000-\u001f\u007f-\u009f\u061c\u200e\u200f\u2028-\u202e\u2066-\u2069]/gu, "�");
  let length = 1;
  for (const run of clean.matchAll(/`+/g)) length = Math.max(length, run[0].length+1);
  const delimiter = "`".repeat(length);
  return delimiter + " " + (clean || "\u00a0") + " " + delimiter;
}

export default function inline(pi: ExtensionAPI) {
  const code = gunzipSync(Buffer.from("__BINARY__", "base64"));
  const module = new WebAssembly.Module(code);
  if (WebAssembly.Module.imports(module).length !== 0) throw Error("Unexpected imports");
  let api: Api | undefined;
  const cache = new Map<string,string>();
  pi.on("session_start", () => { cache.clear(); api = undefined; });
  pi.on("before_agent_start", (event, ctx) => {
    if (ctx.mode !== "tui") return;
    return {systemPrompt: event.systemPrompt +
      "\nWhen asked for a dashboard, use a top-level tny-md fenced block in your answer, between paragraphs. Pi renders it inline. Use real data only. This is read-only. Tags: stack, row, box, divider, text, progress (value is a quoted integer 0–100). No scripts or interactive fields. Example markup with illustrative data:\n" + example};
  });
  pi.registerMarkdownTransformer((md, ctx) => {
    if (ctx.messageType !== "assistant" || ctx.isStreaming || md.length>65536 || !md.includes("tny-md")) return md;
    const width = Math.min(160, Math.floor(ctx.availableWidth)-1);
    if (!Number.isFinite(width) || width<12) return md;
    const key = width + "\n" + md;
    const hit = cache.get(key);
    if (hit !== undefined) return hit;
    const input = Buffer.from(md, "utf8");
    if (input.length>65536) return md;
    try {
      api ??= new WebAssembly.Instance(module, {}).exports as unknown as Api;
      const start = api.input();
      new Uint8Array(api.memory.buffer,start,input.length).set(input);
      const ptr = api.render(input.length,width);
      const len = api.length();
      if (len>131072) return md;
      const blocks: [number,number,string[]][] = JSON.parse(Buffer.from(api.memory.buffer,ptr,len).toString("utf8"));
      let offset=0, result="";
      for (const [from,to,rows] of blocks) {
        if (!rows.length || from<offset || to>input.length || to<=from) continue;
        result+=input.toString("utf8",offset,from)+"\n\n"+rows.map(literal).join("  \n")+"\n\n";
        offset=to;
      }
      result+=input.toString("utf8",offset);
      if (cache.size>=24) cache.delete(cache.keys().next().value!);
      cache.set(key,result);
      return result;
    } catch {
      api=undefined;
      return md;
    }
  }, {messageTypes:["assistant"]});
}
