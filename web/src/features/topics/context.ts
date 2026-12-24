import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState } from "react";
import type { Me, NewTopic, Topic, TopicAct, TopicActed, TopicsView } from "../../protocol.ts";
import { onWebEvent } from "../live/index.ts";
import { uuid } from "../../shared/uuid.ts";
import { topicsApi } from "./api.ts";

/** The workspace's topics as every view reads them, and the two things a person does with them. */
export interface Topics {
  /** Null until the first read, and from a server that has no topics: then nothing about them shows. */
  view: TopicsView | null;
  me: Me | null;
  raise: (req: Omit<NewTopic, "id">) => Promise<Topic>;
  act: (id: string, act: TopicAct) => Promise<TopicActed>;
}

const none = () => Promise.reject(new Error("no topics here"));

export const TopicsContext = createContext<Topics>({ view: null, me: null, raise: none, act: none });

export const useTopics = (): Topics => useContext(TopicsContext);

export const same = (a: string, b: string): boolean => a.toLowerCase() === b.toLowerCase();

/**
 * Reads the topics for the shell, which hands them down through [`TopicsContext`]. Read again when
 * the server says they changed, when `key` does (the workspace, a draft's revision: whom a request
 * for changes waits for follows from it), and when the socket is back.
 */
export function useTopicsSource(me: Me | null, key: string | null, live: boolean): Topics {
  const [view, setView] = useState<TopicsView | null>(null);
  const latest = useRef(0);
  const reload = useCallback(async () => {
    const n = ++latest.current;
    try {
      const v = await topicsApi.list();
      // An older server answers the page's own 404, or nothing that is a list.
      if (n === latest.current && Array.isArray(v?.topics)) {
        setView(v);
      }
    } catch {
      // What was read stays; the overview's own error says when the server is not there.
    }
  }, []);
  useEffect(() => {
    if (key !== null) {
      void reload();
    }
  }, [key, live, reload]);
  useEffect(
    () =>
      onWebEvent((ev) => {
        if (key !== null && ev.type === "updated" && ev.resource.kind === "topics") {
          void reload();
        }
      }),
    [key, reload],
  );
  const raise = useCallback(
    async (req: Omit<NewTopic, "id">) => {
      const t = await topicsApi.raise({ ...req, id: uuid() });
      await reload();
      return t;
    },
    [reload],
  );
  const act = useCallback(
    async (id: string, what: TopicAct) => {
      try {
        return await topicsApi.act(id, what);
      } finally {
        // Also after a refusal: someone else was first, and what shows must be how it is now.
        await reload();
      }
    },
    [reload],
  );
  return useMemo(() => ({ view, me, raise, act }), [view, me, raise, act]);
}

/**
 * Whether a topic waits for `login` now: it is theirs to answer, or their agent has not been told.
 * Changes they have sent on wait for their agent; an answer to a question they asked themselves
 * is theirs to send on, and asks nothing of them.
 */
export function waitsOn(t: Topic, login: string): boolean {
  if (t.pass_by && same(t.pass_by, login)) {
    return t.kind === "changes" || Boolean(t.launch_id);
  }
  const underWay = t.kind === "changes" && Boolean(t.passed_at) && !t.to_check;
  return !underWay && (t.waits_for ?? []).some((p) => same(p, login));
}
