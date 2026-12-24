// A real Chromium page with the plugin's React result component. Calls from
// this isolated page enter a real Roam test host as one authenticated person.
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";
import { build } from "esbuild";
import { BACKGROUND_CONTEXT as ctx, sessionOf } from "@earendil-works/pi-roam/v1";
import { kindServer, ids } from "@earendil-works/pi-roam/v1/testing";
import { Review } from "../contract.ts";
import server from "../server.ts";

const { chromium } = createRequire(import.meta.url)("playwright");
const root = fileURLToPath(new URL("../", import.meta.url));
const { outputFiles } = await build({
  bundle: true,
  write: false,
  jsx: "automatic",
  platform: "browser",
  stdin: {
    loader: "tsx",
    resolveDir: root,
    contents: `
    import {createRoot} from "react-dom/client";
    import {ReviewCard} from "./card.tsx";
    const route={load:window.readForm,finish:window.sendForm};
    const root = createRoot(document.getElementById("card"));
    window.paint=(person, online, summary=window.preview)=>root.render(
      <ReviewCard summary={summary} person={person} route={online?route:undefined} />
    );
    window.paint("editor", true);
  `,
  },
});

const source = `---
tny: 1
---
## Print review
<form id="print">
<input id="name" label="Name" required />
<choice id="paper" label="Paper" value="matte">
<option value="matte">Matte</option>
<option value="gloss">Gloss</option>
</choice>
<series id="sample" label="Latency" unit="ms" ids="r1,r2,r3" values="10,900,12" />
<check id="rush">Express delivery</check>
<when for="rush"><text>Arrives tomorrow</text></when>
<row><button action="submit">Review</button><button action="reset">Reset</button></row>
</form>`;
const kit = await kindServer({ name: "tny.reviews", root, server }, Review, ctx);
let browser;
try {
  browser = await chromium.launch({ executablePath: process.env.CHROMIUM_BIN, headless: true });
  const place = await kit.workspace(ids.session("card"));
  const session = sessionOf(place);
  await kit.role(place, place, { kind: "agent", session }, "editor");
  const owner = await kit.person("Editor", place);
  const thing = await kit.things.make(
    {
      kind: Review.name,
      workspace: place,
      name: "Proof",
      input: {},
      by: { kind: "person", person: owner.person },
    },
    ctx,
  );
  for (const width of [1140, 375]) {
    const where = { conversation: "1", call: "test-" + width };
    const card = JSON.parse(
      await kit.holding({ kind: "worker", session }, place, thing, (r, c) =>
        r.present({ ...where, source }, c),
      ),
    );
    const address = { ...where, token: card.token };
    const page = await browser.newPage({ viewport: { width, height: 810 } });
    const errors = [];
    page.on("pageerror", (e) => errors.push(String(e)));
    page.setDefaultTimeout(15000);
    await page.exposeFunction("readForm", async () =>
      JSON.parse(await kit.holding(owner, place, thing, (r, c) => r.inspect(address, c))),
    );
    await page.exposeFunction("sendForm", async (cancel, values) =>
      JSON.parse(
        await kit.holding(owner, place, thing, (r, c) =>
          r.finish({ ...address, cancel, values }, c),
        ),
      ),
    );
    await page.setContent(
      '<meta name="viewport" content="width=device-width"><main id="card"></main>',
    );
    await page.evaluate((summary) => {
      window.preview = summary;
    }, card.summary);
    await page.addScriptTag({ content: outputFiles[0].text });
    const button = (name) => page.getByRole("button", { name, exact: true });
    await button("Open review").click();
    await button("Review").click();
    await page.getByRole("alert").waitFor();
    await page.getByLabel("Name").fill("Café 界");
    // Editing the rejected answer retires that attempt's validation notice.
    assert.equal(await page.getByRole("alert").count(), 0);
    await page.evaluate(() => window.paint("editor", false));
    await page.getByText(/Preview only/).waitFor();
    assert.equal(await page.locator("input").count(), 0);
    await page.evaluate(() => window.paint("editor", true));
    assert.equal(await page.getByLabel("Name").inputValue(), "Café 界");
    await page.getByLabel("Paper").selectOption("gloss");
    await page.getByLabel("Latency").selectOption("r2");
    await page.getByLabel("Express delivery").check();
    await page.getByText("Arrives tomorrow", { exact: true }).waitFor();
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
    assert.deepEqual(errors, []);
    if (width === 375) {
      await button("Discard review").click();
      await page.getByText("Cancelled", { exact: true }).waitFor();
      assert.equal(await page.locator("textarea").count(), 0);
    } else {
      await button("Review").click();
      assert.equal(
        await page.getByLabel(/Private draft/).inputValue(),
        "Name = Café 界 · Paper = Gloss · Latency = r2 · 900 ms (2/3) · Express delivery = yes",
      );
      await page.evaluate(() => window.paint("editor", false));
      await page.getByText(/Preview only/).waitFor();
      assert.equal(await page.locator("textarea").count(), 0);
      await page.evaluate(() => window.paint("editor", true));
      assert.equal(
        await page.getByLabel(/Private draft/).inputValue(),
        "Name = Café 界 · Paper = Gloss · Latency = r2 · 900 ms (2/3) · Express delivery = yes",
      );
      await page.evaluate(() => window.paint("other", true));
      await button("Open review").waitFor();
      assert.equal(await page.locator("textarea").count(), 0);
    }
    await assert.rejects(kit.holding(owner, place, thing, (r, c) => r.inspect(address, c)));
    const long =
      "---\ntny: 1\n---\n" +
      "An extended line for the wide preview display.\n".repeat(120) +
      "Unique end 882";
    const display = JSON.parse(
      await kit.holding({ kind: "worker", session }, place, thing, (r, c) =>
        r.present({ ...where, call: "long-" + width, source: long }, c),
      ),
    );
    assert.equal(display.interactive, false);
    await page.evaluate((text) => window.paint("editor", false, text), display.summary);
    await page.getByText(/Unique end 882/).waitFor();
    assert.equal(await page.locator("button").count(), 0);
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
    await page.close();
    console.log(
      "ok",
      width,
      "px Chromium React card, Roam kindServer, native Rust answer validation",
    );
  }
} finally {
  await browser?.close();
  await kit.close();
}
