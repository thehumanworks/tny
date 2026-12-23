import { bool, editor, method, obj, participant, str, type IdOf } from "@earendil-works/pi-roam/v1";
import { reviews } from "./plugin.ts";

export const messages = reviews.messages({
  en: { title: "Tiny reviews", offer: "Present a form", answer: "Review and stage a draft" },
});
export const TOOL = "tny_review";
const id = str({ min: 1, max: 256 });
const origin = { conversation: id, call: id };
const address = { ...origin, token: id };
export const Review = reviews.thing("review", {
  version: 1,
  make: { for: "people", atLeast: editor },
  state: { mine: bool() },
  methods: {
    present: method(obj({ ...origin, source: str({ min: 1, max: 16384 }) }), str()),
    inspect: method(obj(address), str()),
    finish: method(obj({ ...address, cancel: bool(), values: str({ max: 262144 }) }), str()),
  },
  ticks: {
    offer: {
      for: "agents",
      label: messages.message("offer"),
      gives: ["present"],
      atLeast: participant,
    },
    answer: {
      for: "people",
      label: messages.message("answer"),
      gives: ["mine", "inspect", "finish"],
      atLeast: participant,
    },
  },
});
export const ReviewId = str<IdOf<typeof Review>>();
