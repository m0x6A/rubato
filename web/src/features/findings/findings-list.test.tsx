import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { Finding } from "../../protocol.ts";
import { Findings } from "./Findings.tsx";

const ref = (number: number) => ({ repo: "m0x6A/rubato", number });

describe("the list of findings (UX review 2026-12-23)", () => {
  it("leads to the issues Rubato has and to the seam, and offers nothing for an issue it does not have", () => {
    const onOpenIssue = vi.fn();
    const onShow = vi.fn();
    const findings: Finding[] = [{ kind: "seam_collision", seam: "web-server", issues: [ref(1), ref(2)] }];
    render(<Findings findings={findings} onOpenIssue={onOpenIssue} canOpen={(r) => r.number === 1} onShow={onShow} />);
    fireEvent.click(screen.getByRole("button", { name: "Open #1" }));
    expect(onOpenIssue).toHaveBeenCalledWith(ref(1));
    expect(screen.queryByRole("button", { name: "Open #2" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Show web-server" }));
    expect(onShow).toHaveBeenCalledWith({ kind: "seam", id: "web-server" });
  });
});
