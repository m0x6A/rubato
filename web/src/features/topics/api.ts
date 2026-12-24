import type { NewTopic, Topic, TopicAct, TopicActed, TopicsView } from "../../protocol.ts";
import { ApiError, failureText, request } from "../../shared/api.ts";
import { scoped } from "../../shared/workspace.ts";

/** Map-scoped: a goal and an agreement are one workspace's (ADR 0093). */
export const topicsApi = {
  list: () => request<TopicsView>("GET", scoped("/api/topics")),
  raise: (req: NewTopic) => request<Topic>("POST", scoped("/api/topics"), req),
  act: (id: string, act: TopicAct) => request<TopicActed>("POST", scoped(`/api/topics/${encodeURIComponent(id)}`), act),
};

/** The refusals of the topic routes (`rubato_protocol::topic::reason`), in words. */
const REFUSAL_TEXT: Record<string, string> = {
  empty: "Write something first",
  too_long: "That is longer than Rubato takes",
  too_many: "That is more than Rubato takes",
  not_a_member: "Someone you asked is not in the team",
  unknown_part: "That part is not on the map",
  not_about_anything: "It has to be about an issue, a draft or a seam",
  no_draft: "The draft, or that revision of it, is gone",
  unknown_topic: "It is gone",
  wrong_kind: "That cannot be done to this",
  closed: "Someone settled it first",
  not_yours: "That is for someone else to do",
  reworded: "The wording changed while you were reading; read it again",
  no_answer: "Choose an option or write an answer",
  nothing_to_pass: "It was passed on already",
  id_reused: "It could not be saved; try again",
};

/** Why a call failed, in words: a refusal's, or what the server said. */
export function topicFailureText(e: unknown): string {
  if (e instanceof ApiError) {
    try {
      const { reason } = JSON.parse(e.message) as { reason?: unknown };
      if (typeof reason === "string") {
        return REFUSAL_TEXT[reason] ?? reason;
      }
    } catch {
      // not a refusal with a reason
    }
  }
  return failureText(e);
}
