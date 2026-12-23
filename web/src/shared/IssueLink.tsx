import type { IssueRef } from "../protocol.ts";
import { issueKey } from "./format.ts";

/**
 * An issue as every list names it: by its title, which says what it is. Its key is what GitHub
 * calls it, so it is quiet beside or under the title (`issue-meta`) and part of the button's name
 * for a screen reader. An issue Rubato has no title for is named by its key.
 */
export function IssueLink({ issue, title, onOpen }: { issue: IssueRef; title?: string | null | undefined; onOpen?: (() => void) | undefined }) {
  const key = issueKey(issue);
  return (
    <button type="button" className="link issue-link" title={key} onClick={onOpen}>
      {title ? (
        <>
          {title}
          <span className="sr-only"> {key}</span>
        </>
      ) : (
        key
      )}
    </button>
  );
}
