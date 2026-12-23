import { defineFacet, obj, str } from "@earendil-works/pi-roam/v1";
import { chord, defineExtension } from "@earendil-works/pi-roam/v1/worker";
import { HarnessPlugins, defineTool, getThingWith } from "@earendil-works/pi-roam/v1/worker/harness";
import { Review, ReviewId, TOOL } from "./contract.ts";
import { conversationKey } from "@earendil-works/pi-roam/v1/harness";
import { reviews } from "./plugin.ts";

export default defineFacet((_host, self) => {
  self.contribute(HarnessPlugins, [
    defineExtension({
      name: reviews.id("forms"),
      tools: [
        defineTool({
          name: TOOL,
          direct: true,
          description:
            "Show a validated tny: 1 Markdown form to the creator of a Tiny reviews thing in this session. Supply its review ID and complete source. A preview never collects an answer or grants a permission.",
          parameters: obj({ review: ReviewId, source: str({ min: 1, max: 16384 }) }),
          execute: async ({ review, source }, api, context) => {
            try {
              const raw = await chord(async (ctx) => {
                const channel = await getThingWith(Review, review, "offer", ctx);
                return channel.present(
                  { source, call: api.callId, conversation: conversationKey(api.conversationId) },
                  ctx,
                );
              }, context);
              return {
                output: [
                  {
                    type: "text",
                    text: "Preview only. The person can copy a private draft. No answer collected.",
                  },
                ],
                details: JSON.parse(raw),
              };
            } catch {
              return {
                output: [
                  {
                    type: "text" as const,
                    text: "Review unavailable. Check the document, the session review ID and the local helper. No answer collected.",
                  },
                ],
                details: { version: 1, status: "unavailable" },
              };
            }
          },
        }),
      ],
    }),
  ]);
});
