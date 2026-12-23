import { defineFacet, Translations, type IdOf } from "@earendil-works/pi-roam/v1";
import { HowToVoteIcon, thingPage, useAction, useThing, useMe } from "@earendil-works/pi-roam/v1/web";
import { toolCard, type ToolCall } from "@earendil-works/pi-roam/v1/web/transcript";
import { messages, Review, TOOL } from "./contract.ts";
import { ReviewCard, type Route } from "./card.tsx";

export function Result({ call }: { call: ToolCall }) {
  const details = call.details;
  if (
    call.status !== "done" ||
    !details ||
    typeof details !== "object" ||
    Array.isArray(details) ||
    details.version !== 1 ||
    details.status !== "preview" ||
    details.call !== call.toolCall ||
    typeof details.review !== "string" ||
    typeof details.token !== "string" ||
    typeof details.conversation !== "string" ||
    typeof details.summary !== "string" ||
    details.summary.length > 16384
  ) {
    return <span>Preview only · no live review</span>;
  }
  if (details.interactive !== true) {
    return <ReviewCard summary={details.summary} />;
  }
  const address = { token: details.token, conversation: details.conversation, call: call.toolCall };
  return (
    <HeldCard
      key={JSON.stringify([call.session, address])}
      call={call}
      thing={details.review as IdOf<typeof Review>}
      address={address}
      summary={details.summary}
    />
  );
}

function HeldCard({
  call,
  thing,
  address,
  summary,
}: {
  call: ToolCall;
  thing: IdOf<typeof Review>;
  summary: string;
  address: { token: string; conversation: string; call: string };
}) {
  const me = useMe();
  const hold = useThing(Review, call.session, thing, ["mine"]);
  const held = hold.kind === "ready" ? hold.held : undefined;
  const action = useAction(held);
  const allowed = held?.data.mine && me?.kind === "person" ? held.can.answer : undefined;
  const route: Route | undefined = allowed && {
    async load() {
      const response = await action.run((ctx) => allowed.inspect(address, ctx));
      if (response.kind !== "done") throw Error("Review unavailable");
      return JSON.parse(response.value);
    },
    async finish(cancel, values) {
      const response = await action.run((ctx) => allowed.finish({ ...address, cancel, values }, ctx));
      if (response.kind !== "done") throw Error("Review unavailable");
      return JSON.parse(response.value);
    },
  };
  return (
    <ReviewCard
      person={me?.kind === "person" ? me.person : undefined}
      summary={summary}
      route={route}
    />
  );
}

export default defineFacet((_host, self) => {
  thingPage(self, Review, {
    title: messages.message("title"),
    icon: HowToVoteIcon,
    configuration: true,
    views: [],
  });
  self.contribute(Translations, messages.translations);
  toolCard(self, TOOL, { result: Result });
});
