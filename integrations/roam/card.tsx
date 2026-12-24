import { useState, type CSSProperties, type ReactNode } from "react";

type Value = string | number | boolean | null;
type Values = Record<string, Value>;
type Node = { kind: string; attrs: Record<string, string>; text: string; children: Node[] };
type Destination = { session: string; conversation: string; call: string };
type Page = { destination: Destination; document: { version: 1; nodes: Node[] }; values: Values };
type Result =
  | { status: "submitted"; draft: string; destination: Destination }
  | { status: "cancelled" | "invalid" };
export type Route = {
  load: () => Promise<Page>;
  finish: (cancel: boolean, values: string) => Promise<Result>;
};

const stack: CSSProperties = { display: "grid", gap: 10, minWidth: 0, overflowWrap: "anywhere" };
const wrap: CSSProperties = { whiteSpace: "pre-wrap", overflowWrap: "anywhere", margin: 0 };
const control: CSSProperties = {
  font: "inherit",
  color: "inherit",
  background: "transparent",
  border: "1px solid currentColor",
  borderRadius: 6,
  padding: "8px 12px",
  minWidth: 0,
  maxWidth: "100%",
  boxSizing: "border-box",
  minHeight: 44,
};
const btn: CSSProperties = { ...control, cursor: "pointer" };

function markdown(text: string) {
  // Text nodes only. Do not execute embedded HTML or fetch linked content.
  return text
    .trim()
    .split("\n")
    .map((line, i) =>
      /^#{1,6} /.test(line) ? (
        <strong key={i} style={{ fontSize: "1.15em" }}>
          {line.replace(/^#+ /, "")}
        </strong>
      ) : (
        <span key={i}>{line}</span>
      ),
    );
}

/** Only the owner's server response supplies interactive nodes. Transcript
 * data and an expired review always have a descriptive, inert fallback. */
export function ReviewCard({
  summary,
  person,
  route,
}: {
  summary: string;
  person?: string;
  route?: Route;
}) {
  // Temporary loss of a route must not discard local edits or a returned
  // draft. Hide them while disconnected and forget them on actor change.
  return <Body key={person ?? "anonymous"} summary={summary} route={person ? route : undefined} />;
}

function Body({ summary, route }: { summary: string; route?: Route }) {
  const [page, setPage] = useState<Page>();
  const [values, setValues] = useState<Values>({});
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<Result>();
  const [lost, setLost] = useState(false);

  async function run(action: "load" | "submit" | "cancel") {
    if (busy || !route || lost) return;
    setBusy(true);
    try {
      if (action === "load") {
        const data = await route.load();
        if (data.document.version !== 1) throw Error("Unknown review");
        setPage(data);
        setValues(data.values);
      } else {
        const next = await route.finish(
          action === "cancel",
          action === "cancel" ? "{}" : JSON.stringify(values),
        );
        setResult(next);
        if (next.status !== "invalid") {
          setValues({});
          setPage(undefined);
        }
      }
    } catch {
      setLost(true);
      setValues({});
      setPage(undefined);
    } finally {
      setBusy(false);
    }
  }

  function node(n: Node, index: number): ReactNode {
    const { kind, attrs: a, text, children } = n;
    const set = (value: Value) => {
      if (result?.status === "invalid") setResult(undefined);
      setValues((prev) => ({ ...prev, [a.id]: value }));
    };
    const label = a.label || text;
    const val = values[a.id];
    switch (kind) {
      case "markdown":
        return (
          <div key={index} style={{ ...stack, gap: 4 }}>
            {markdown(text)}
          </div>
        );
      case "text":
        return <span key={index}>{text}</span>;
      case "image":
        return <span key={index}>Image · {a.alt}</span>;
      case "input":
        return (
          <label key={index} style={stack}>
            <span>
              {label}
              {a.required === "true" && " (required)"}
            </span>
            <input
              style={control}
              value={String(val ?? "")}
              required={a.required === "true"}
              disabled={busy}
              onChange={(e) => set(e.target.value)}
            />
          </label>
        );
      case "check":
        return (
          <label
            key={index}
            style={{ display: "flex", gap: 10, alignItems: "center", minHeight: 44 }}
          >
            <input
              type="checkbox"
              disabled={busy}
              checked={val === true}
              onChange={(e) => set(e.target.checked)}
            />
            {label}
          </label>
        );
      case "slider":
        return (
          <label key={index} style={stack}>
            {label} · {String(val)}
            <input
              type="range"
              min={a.min}
              max={a.max}
              value={Number(val)}
              disabled={busy}
              onChange={(e) => set(e.target.valueAsNumber)}
            />
          </label>
        );
      case "series": {
        if (a.ref) return <span key={index}>{label} · Missing local samples</span>;
        const ids = a.ids?.split(",");
        const samples = a.values.split(",").map((sample, i) => {
          const id = ids?.[i].trim() ?? `#${i + 1}`;
          return {id, text: `${id} · ${sample.trim()} ${a.unit}`};
        });
        if (!a.id) {
          return <div key={index} style={stack}>{label}{samples.map(s => <span key={s.id}>{s.text}</span>)}</div>;
        }
        return (
          <label key={index} style={stack}>
            {label}
            <select style={control} value={String(val ?? "")} disabled={busy}
              onChange={(e) => set(e.target.value || null)}>
              <option value="">Choose…</option>
              {samples.map(s => <option key={s.id} value={s.id}>{s.text}</option>)}
            </select>
          </label>
        );
      }
      case "choice":
        return (
          <label key={index} style={stack}>
            {label}
            <select
              style={control}
              value={String(val ?? "")}
              disabled={busy}
              onChange={(e) => set(e.target.value || null)}
            >
              <option value="">Choose…</option>
              {children.map((c) => (
                <option key={c.attrs.value} value={c.attrs.value}>
                  {c.text}
                </option>
              ))}
            </select>
          </label>
        );
      case "divider":
        return <hr key={index} style={{ width: "100%" }} />;
      case "output":
        return <output key={index}>{String(values[a.for] ?? "")}</output>;
      case "when":
        return values[a.for] === true ? (
          <div key={index} style={stack}>
            {children.map(node)}
          </div>
        ) : null;
      case "progress":
        return (
          <label key={index} style={stack}>
            {label} · {a.value}%<progress max="100" value={a.value} style={{ width: "100%" }} />
          </label>
        );
      case "button":
        return (
          <button
            type="button"
            style={
              a.action === "submit" && a.variant !== "secondary"
                ? { ...btn, fontWeight: 600, background: "CanvasText", color: "Canvas" }
                : btn
            }
            key={index}
            disabled={busy}
            onClick={() => {
              if (a.action === "reset" && page) {
                setValues(page.values);
                setResult(undefined);
              }
              if (a.action === "submit" || a.action === "cancel") void run(a.action);
            }}
          >
            {text}
          </button>
        );
      case "row":
        return (
          <div key={index} style={{ ...stack, display: "flex", flexWrap: "wrap" }}>
            {children.map(node)}
          </div>
        );
      default:
        return (
          <div key={index} style={stack}>
            {a.title && <strong>{a.title}</strong>}
            {children.map(node)}
          </div>
        );
    }
  }

  return (
    <section
      aria-label="Tiny review"
      style={{
        ...stack,
        border: "1px solid currentColor",
        borderRadius: 12,
        padding: 16,
        maxWidth: 560,
      }}
    >
      {!route || lost ? (
        <>
          <div style={wrap}>{summary}</div>
          <small>Preview only · request a new review to respond</small>
        </>
      ) : result?.status === "submitted" ? (
        <label style={stack}>
          Private draft · conversation {result.destination.conversation} · copy to share
          <textarea readOnly value={result.draft} rows={3} style={control} />
        </label>
      ) : result?.status === "cancelled" ? (
        <span role="status">Cancelled</span>
      ) : !page ? (
        <>
          <div style={wrap}>{summary}</div>
          <button type="button" style={btn} disabled={busy} onClick={() => void run("load")}>
            Open review
          </button>
        </>
      ) : (
        <>
          <small>Conversation {page.destination.conversation} · private draft</small>
          {page.document.nodes.map(node)}
          {result?.status === "invalid" && (
            <span role="alert">Check required fields and limits.</span>
          )}
          <button type="button" style={btn} disabled={busy} onClick={() => void run("cancel")}>
            Discard review
          </button>
        </>
      )}
    </section>
  );
}
