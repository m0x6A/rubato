import { useRef, useState } from "react";
import { ApiError } from "../../shared/api.ts";
import { topicFailureText } from "./api.ts";

/** Runs one write at a time, and says why one failed. */
export function useAct() {
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<string | null>(null);
  const running = useRef(false);
  const run = async (what: () => Promise<unknown>): Promise<boolean> => {
    if (running.current) {
      return false;
    }
    running.current = true;
    setBusy(true);
    setFailed(null);
    try {
      await what();
      return true;
    } catch (e) {
      // A 401 raised needs-login in `request`; the login page follows.
      if (!(e instanceof ApiError && e.status === 401)) {
        setFailed(topicFailureText(e));
      }
      return false;
    } finally {
      running.current = false;
      setBusy(false);
    }
  };
  return { busy, failed, run };
}
