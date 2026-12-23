import { defineFacet, forbidden, obj, str, sessionOf } from "@earendil-works/pi-roam/v1";
import { thingServer } from "@earendil-works/pi-roam/v1/server";
import { Review } from "./contract.ts";
import { reviews } from "./plugin.ts";
import { ReviewStore, type Address } from "./state.ts";

const Owner = reviews.thingValue(Review, "owner", {
  version: 1,
  schema: obj({ person: str(), session: str() }),
  empty: { person: "", session: "" },
});

export default defineFacet((host) => {
  const store = new ReviewStore();
  thingServer(host, Review, {
    values: [Owner],
    making: async ({ thing, workspace, by }, ctx) => {
      if (by.kind !== "person") throw forbidden("Only a person may create reviews");
      await Owner.start(thing, { person: by.person, session: workspace }, ctx);
    },
    deleted: async (thing) => {
      store.revoke(thing);
    },
    implement: ({ thing, workspace, caller, self }) => {
      const owner = Owner.at(self, thing);
      const session = sessionOf(workspace);
      const current = (address: Address) => {
        if (
          caller.kind !== "person" ||
          caller.person !== owner.value.value.person ||
          owner.value.value.session !== session
        )
          throw forbidden("Review unavailable");
        const live = store.current({ thing, session, person: caller.person }, address);
        if (!live) throw forbidden("Review unavailable");
        return live;
      };
      return {
        mine: () =>
          self.derive(
            [owner.value],
            ([who]) =>
              caller.kind === "person" && who.person === caller.person && who.session === session,
          ),
        present: async ({ source, conversation, call }) => {
          if (
            caller.kind !== "agent" ||
            caller.session !== session ||
            owner.value.value.session !== session
          ) {
            throw forbidden("Wrong review session");
          }
          const receipt = await store.present(
            { thing, session, person: owner.value.value.person, conversation, call },
            source,
          );
          return JSON.stringify(receipt);
        },
        inspect: async (address) => current(address).inspect(),
        finish: async (address) => current(address).finish(address.cancel, address.values),
      };
    },
  });
});
