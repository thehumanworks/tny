import type {ExtensionContext} from "@earendil-works/pi-coding-agent";
import {
  CURSOR_MARKER, decodePrintableKey, Key, matchesKey, renderFakeCursor,
  sliceByColumn, truncateToWidth, type TuiMouseEvent,
} from "@earendil-works/pi-tui";
import {Bridge, Issue, safe, type Reply} from "./bridge.ts";

type Input = {type: string; text?: string; x?: number; y?: number; phase?: string};
const segments = new Intl.Segmenter(undefined, {granularity: "grapheme"});

function cursor(row: string, x: number) {
  const before = sliceByColumn(row, 0, x, true);
  const rest = row.slice(before.length);
  const cell = segments.segment(rest).containing(0)?.segment ?? " ";
  return before + CURSOR_MARKER + renderFakeCursor(cell) + rest.slice(cell.length);
}

export function review(ctx: ExtensionContext, bridge: Bridge, opened: Reply) {
  return ctx.ui.custom<Reply | undefined>((tui, theme, keys, done) => {
    let current = opened;
    let width = 72;
    let height = 80;
    let resize = false;
    let working = false;
    let finished = false;
    let focused = false;
    let notice = "";
    let paste: string | undefined;
    const queue: Input[] = [];
    const hint = (action: Parameters<typeof keys.getKeys>[0]) => keys.getKeys(action)[0] || "—";
    const guide = [hint("tui.input.tab") + " move", hint("tui.select.confirm") + " select",
                   hint("tui.select.cancel") + " cancel", "← → adjust", "space toggle"].join(" · ");

    function finish(reply?: Reply) {
      if (finished) return;
      finished = true;
      queue.length = 0;
      bridge.onLost = undefined;
      done(reply);
    }
    bridge.onLost = () => finish();

    // Strict request ordering, with the latest viewport applied before the
    // next input. Don't replay events or apply a click to stale coordinates.
    async function drain() {
      if (working || finished) return;
      working = true;
      try {
        while (!finished && (resize || queue.length)) {
          let request;
          if (resize) {
            resize = false;
            request = {op: "render", viewport: {width, height, images: "text"}};
          } else {
            request = {op: "input", event: queue.shift()};
            notice = "";
          }
          try {
            const reply = await bridge.send(request);
            if (finished) return;
            if (reply.outcome) return finish(reply);
            current = reply;
          } catch (error) {
            if (finished) return;
            if (!(error instanceof Issue) || request.op !== "input") return finish();
            // A queued confirmation must not silently accept a rejected edit.
            queue.length = 0;
            notice = error.message;
            // Validation can change focus, geometry and the visible notice.
            try {
              current = await bridge.send({op: "render", viewport: {width, height, images: "text"}});
            } catch {
              return finish();
            }
          }
          tui.requestRender();
        }
      } finally {
        working = false;
      }
    }

    function send(input: Input) {
      if (finished) return;
      if (queue.length >= 256) return finish();
      const tail = queue.at(-1);
      if (input.type === "text" && tail?.type === "text") {
        tail.text += input.text!;
      } else {
        queue.push(input);
      }
      if ((queue.at(-1)?.text?.length ?? 0) > 16384) return finish();
      void drain();
    }

    function handleInput(data: string) {
      if (!focused || finished) return;
      // Pi normally supplies a complete bracketed paste. Also handle a split
      // paste without interpreting any pasted tabs/enters as navigation.
      if (paste !== undefined || data.startsWith("\x1b[200~")) {
        paste = (paste ?? "") + (paste === undefined ? data.slice(6) : data);
        if (paste.length > 16384) return finish();
        if (paste.endsWith("\x1b[201~")) {
          send({type: "text", text: paste.slice(0, -6)});
          paste = undefined;
        }
        return;
      }
      if (keys.matches(data, "tui.select.cancel")) return send({type: "cancel"});
      if (keys.matches(data, "tui.select.confirm")) return send({type: "activate"});
      if (keys.matches(data, "tui.input.tab")) return send({type: "next"});
      if (matchesKey(data, Key.shift(Key.tab))) return send({type: "prev"});
      if (matchesKey(data, Key.space)) return send({type: "toggle"});
      for (const [binding, type] of [
        ["tui.select.up", "up"], ["tui.select.down", "down"],
        ["tui.select.pageUp", "page_up"], ["tui.select.pageDown", "page_down"],
        ["tui.editor.cursorLeft", "left"], ["tui.editor.cursorRight", "right"],
        ["tui.editor.cursorLineStart", "home"], ["tui.editor.cursorLineEnd", "end"],
        ["tui.editor.deleteCharBackward", "backspace"], ["tui.editor.deleteCharForward", "delete"],
      ] as const) {
        if (keys.matches(data, binding)) return send({type});
      }
      const text = decodePrintableKey(data) ?? data;
      if (text && safe(text) === text) send({type: "text", text});
    }

    return {
      capturesViewportInput: true,
      get focused() { return focused; },
      set focused(value: boolean) {
        if (value === focused) return;
        focused = value;
        paste = undefined;
        send({type: value ? "focus" : "blur"});
      },
      handleInput,
      handleMouse(event: TuiMouseEvent) {
        if (event.button !== "left" || event.type !== "press" || event.y < 1) return;
        if (!working && !resize && focused) {
          send({type: "pointer", x: event.x, y: event.y - 1, phase: "down"});
        }
        return {handled: true, focus: true};
      },
      render(columns: number) {
        const w = Math.max(1, Math.min(512, columns));
        const h = Math.max(1, Math.min(120, tui.terminal.rows - 10));
        if (width !== w || height !== h) {
          width = w;
          height = h;
          resize = true;
          void drain();
        }
        const {cursor: caret, top, total} = current.frame;
        const progress = total > height ? " · " + (top + 1) + "/" + total : "";
        const rows = current.plain.slice(0, height).map((line, i) => {
          let text = truncateToWidth(safe(line), width, "");
          if (focused && caret && caret[1] === i && caret[0] < width) text = cursor(text, caret[0]);
          return theme.fg(line.includes("› ") ? "accent" : "text", text);
        });
        return [
          theme.fg("accent", truncateToWidth("tny review" + progress, width)),
          ...rows,
          theme.fg(notice ? "warning" : "muted", truncateToWidth(notice || guide, width)),
        ];
      },
      invalidate() {}, // All colors and clipping are recalculated at render time.
      dispose() {
        finish();
        bridge.close();
      }
    };
  }, {blocked: {kind: "question", message: "Review the form in Pi"}});
}
