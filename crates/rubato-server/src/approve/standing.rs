//! Where the plan on a branch stands (`kernel::plan_approvals`): one reading for the prompt a
//! launch gets and for the approval bound to it, so the two never disagree: a session told to
//! plan is not sent an approval, and a waiting approval meets a session told to wait for it. When
//! another live session of the owner's has the approval, the new one is told to wait as well: the
//! plan must not change under it.

use super::link::keys_match;
use super::records::{self, RubatoApproval};
use crate::kernel::plan_approvals::{self, PlanStanding};
use crate::kernel::state::App;
use crate::kernel::tenancy::TenantId;
use crate::plan_drafts::{self, LatestDraft};
use crate::plans::{self, PlanRow};
use anyhow::Result;
use async_trait::async_trait;
use rubato_protocol::{HandoffOutcome, IssueRef};

/// The newest approval of the branch, and where it leaves the plan for `user`. Pure.
pub(super) fn standing<'a>(
    approvals: &'a [RubatoApproval],
    drafts: &[LatestDraft],
    plans: &[PlanRow],
    issue: &IssueRef,
    branch: &str,
    user: &str,
) -> (PlanStanding, Option<&'a RubatoApproval>) {
    let Some(a) = approvals
        .iter()
        .filter(|a| a.issue == *issue && a.branch == branch)
        // `approved_at` is in whole seconds: within one, the later revision is the newer approval.
        .max_by_key(|a| (a.approved_at, a.rev, a.id))
    else {
        return (PlanStanding::Open, None);
    };
    // The branch says it best: this approval's record is there, and the text is as approved.
    let on_branch = plans
        .iter()
        .find(|p| p.issue == *issue && p.branch == branch)
        .filter(|p| {
            p.plan
                .as_ref()
                .and_then(|x| x.approval.as_ref())
                .is_some_and(|keys| keys_match(keys, a))
        });
    if let Some(p) = on_branch {
        let same = p
            .approval_sha
            .as_deref()
            .is_some_and(|s| s.eq_ignore_ascii_case(&a.plan_sha));
        let s = if same {
            PlanStanding::HandedOff
        } else {
            // Edited after the handoff: it needs a new approval, like any changed plan.
            PlanStanding::Open
        };
        return (s, Some(a));
    }
    let current = drafts.iter().find(|d| {
        d.summary.draft_id == a.draft_id && d.summary.plan_sha.eq_ignore_ascii_case(&a.plan_sha)
    });
    let committed = a
        .handoff
        .as_ref()
        .is_some_and(|h| h.outcome == HandoffOutcome::Committed.name());
    let s = match current {
        // Reported by the companion, not read on the branch by a poll yet.
        Some(_) if committed => PlanStanding::HandedOff,
        // The whole bundle: a design note changed since is a version nobody approved.
        Some(d)
            if d.summary.bundle_hash.eq_ignore_ascii_case(&a.bundle_hash)
                && d.summary.owner.eq_ignore_ascii_case(user) =>
        {
            PlanStanding::ApprovalWaits
        }
        _ => PlanStanding::Open,
    };
    (s, Some(a))
}

/// [`standing`] from what is stored now.
pub(super) async fn read(
    app: &App,
    t: &TenantId,
    issue: &IssueRef,
    branch: &str,
    user: &str,
) -> Result<(PlanStanding, Option<RubatoApproval>)> {
    let approvals = records::all(&app.db, t).await?;
    let drafts = plan_drafts::latest_drafts(app, t).await?;
    let plans = plans::all(&app.db, t).await?;
    let (s, a) = standing(&approvals, &drafts, &plans, issue, branch, user);
    Ok((s, a.cloned()))
}

/// The adapter the composition root installs.
pub struct PlanApprovals;

#[async_trait]
impl plan_approvals::PlanApprovals for PlanApprovals {
    async fn standing(
        &self,
        app: &App,
        t: &TenantId,
        issue: &IssueRef,
        branch: &str,
        user: &str,
    ) -> Result<PlanStanding> {
        // Approvals in Rubato count only after the cutover (ADR 0054).
        if app.config.comment_approvals_until.is_none() {
            return Ok(PlanStanding::Open);
        }
        Ok(read(app, t, issue, branch, user).await?.0)
    }
}
