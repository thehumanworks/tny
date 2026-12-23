import assert from "node:assert/strict";
import { cp, mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { BACKGROUND_CONTEXT as context, sessionOf } from "@earendil-works/pi-roam/v1";
import { ids, kindServer, testPlugin } from "@earendil-works/pi-roam/v1/testing";
import { HarnessPlugins } from "@earendil-works/pi-roam/v1/worker/harness";
import { Review, TOOL } from "../contract.ts";
import server from "../server.ts";
import { ReviewStore } from "../state.ts";

const source =
  '---\ntny: 1\n---\n<form id="draft"><input id="note" label="Note" required /><button action="submit">Submit</button></form>';

test("only the maker in the original session and conversation can answer once", async (t) => {
  // Production loads plugin source outside the host's dependencies. Roam
  // 1.11 rejects its own harness contract as a private path if nested here.
  const root = await mkdtemp(join(tmpdir(), "tny-reviews-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  await cp(fileURLToPath(new URL("../", import.meta.url)), root, {
    recursive: true,
    filter: (path) => basename(path) !== "node_modules",
  });
  const built = await testPlugin(root, { kind: "server" }, context);
  await built.close(context);
  const kit = await kindServer({ name: "tny.reviews", root, server }, Review, context);
  try {
    const place = await kit.workspace(ids.session("alpha"));
    const session = sessionOf(place);
    const agent = { kind: "worker" as const, session };
    await kit.role(place, place, { kind: "agent", session }, "editor");
    const person = await kit.person("Alex", place);
    const other = await kit.person("Taylor", place);
    const thing = await kit.things.make(
      {
        kind: Review.name,
        workspace: place,
        name: "Review",
        input: {},
        by: { kind: "person", person: person.person },
      },
      context,
    );
    const extensions = (await kit.worker(session)).contributions(HarnessPlugins);
    assert.ok(extensions.some(({ value }) => value.some((e) => e.tools?.some((t) => t.name === TOOL))));
    const present = (call: string) =>
      kit.holding(agent, place, thing, async (ref, ctx) =>
        JSON.parse(await ref.present!({ conversation: "1", call, source }, ctx)),
      );
    const outsider = ids.session("outside");
    await kit.role(place, place, { kind: "agent", session: outsider }, "editor");
    await kit.holding({ kind: "worker", session: outsider }, place, thing, async (ref, ctx) => {
      await assert.rejects(ref.present!({ conversation: "1", call: "wrong", source }, ctx));
    });
    const old = await present("stale");
    const card = await present("call1");
    assert.equal(card.status, "preview");
    const address = { token: card.token, conversation: "1", call: "call1" };
    await kit.holding(other, place, thing, async (ref, ctx) => {
      assert.equal(ref.mine!.value, false);
      await assert.rejects(ref.inspect!(address, ctx));
      await assert.rejects(ref.finish!({ ...address, cancel: true, values: "{}" }, ctx));
    });
    await kit.holding(person, place, thing, async (ref, ctx) => {
      await assert.rejects(ref.inspect!({ ...address, token: old.token, call: old.call }, ctx));
      const opened = JSON.parse(await ref.inspect!(address, ctx));
      assert.equal(ref.mine!.value, true);
      assert.equal(opened.document.version, 1);
      const submit = { ...address, cancel: false, values: JSON.stringify({ note: "Café 界" }) };
      await assert.rejects(ref.finish!({ ...submit, conversation: "2" }, ctx));
      assert.equal(JSON.parse(await ref.finish!({ ...submit, values: "{}" }, ctx)).status, "invalid");
      const settled = await Promise.allSettled([ref.finish!(submit, ctx), ref.finish!(submit, ctx)]);
      const results = settled.filter((r) => r.status === "fulfilled");
      assert.equal(results.length, 1);
      const accepted = JSON.parse(results[0].value);
      assert.equal(accepted.draft, "Note = Café 界");
      assert.deepEqual(accepted.destination, { session, conversation: "1", call: "call1" });
      await assert.rejects(ref.inspect!(address, ctx));
    });
    const next = await present("call2");
    await kit.holding(person, place, thing, async (ref, ctx) => {
      const result = await ref.finish!(
        { token: next.token, conversation: "1", call: "call2", cancel: true, values: "{}" },
        ctx,
      );
      assert.deepEqual(JSON.parse(result), { status: "cancelled" });
      await assert.rejects(
        ref.finish!(
          { token: next.token, conversation: "1", call: "call2", cancel: true, values: "{}" },
          ctx,
        ),
      );
    });
  } finally {
    await kit.close();
  }
});

test("rotation invalidates copied receipts before launch and deletion cancels a pending helper", async () => {
  const book = new ReviewStore();
  const owner = { session: "s", thing: "t", person: "p" };
  const one = await book.present({ ...owner, conversation: "1", call: "a" }, source);
  const old = book.current(owner, one);
  assert.ok(old);
  await assert.rejects(book.present({ ...owner, conversation: "1", call: "a" }, source));
  assert.equal(book.current({ ...owner, session: "s2" }, one), undefined);
  assert.equal(book.current({ ...owner, person: "p2" }, one), undefined);
  assert.equal(book.current({ ...owner, thing: "t2" }, one), undefined);
  assert.equal(new ReviewStore().current(owner, one), undefined);
  const replacement = book.present({ ...owner, conversation: "2", call: "b" }, source);
  assert.equal(book.current(owner, one), undefined);
  await assert.rejects(old.finish(false, '{"note":"stale"}'));
  const two = await replacement;
  assert.equal(book.current(owner, one), undefined);
  assert.equal(book.current(owner, { ...two, conversation: "1" }), undefined);
  assert.equal(book.current(owner, { ...two, call: "a" }), undefined);
  const later = book.present({ ...owner, conversation: "2", call: "c" }, source);
  book.revoke(owner.thing);
  await assert.rejects(later);
  assert.equal(book.current(owner, two), undefined);
});

test("no helper means no writable review", async () => {
  const book = new ReviewStore();
  const binary = process.env.TNY_UI_BIN;
  try {
    delete process.env.TNY_UI_BIN;
    await assert.rejects(
      book.present({ session: "s", thing: "t", person: "p", conversation: "1", call: "a" }, source),
    );
  } finally {
    if (binary) process.env.TNY_UI_BIN = binary;
  }
});

test("a long display-only receipt carries the unique final line", async () => {
  const book = new ReviewStore();
  const owner = { session: "s", thing: "t", person: "p" };
  const lines = Array.from(
    { length: 120 },
    (_, i) => "- Line " + i + " with several words for a long preview",
  );
  const source = "---\ntny: 1\n---\n" + lines.join("\n") + "\nLast line 7786";
  const card = await book.present({ ...owner, conversation: "1", call: "long" }, source);
  assert.equal(card.interactive, false);
  assert.ok(card.summary.includes("Last line 7786"), "preview lost its final line");
  assert.equal(book.current(owner, card), undefined);
});
