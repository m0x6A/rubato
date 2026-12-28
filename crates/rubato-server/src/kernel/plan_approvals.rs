//! The port through which slice `launch` asks where a branch's plan stands, so the session it
//! starts is told to plan, to wait for its approval, or to build (#315's approval was lost to a
//! session told to plan again). `approve` answers, and names `launch` itself, so `launch` cannot
//! name it.
//!
//! The composition root installs the real adapter (`approve::PlanApprovals`) at start; until
//! then, and in tests that do not install it, every plan is open.

use super::state::App;
use crate::kernel::tenancy::TenantId;
use anyhow::Result;
use async_trait::async_trait;
use rubato_protocol::IssueRef;

/// Where the plan on a branch stands, as an approval in Rubato leaves it (ADR 0054, ADR 0055).
/// Derived on each read, never stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanStanding {
    /// No approval of the plan as it is now: it is written, reviewed and approved as ever.
    Open,
    /// Approved as it is now and not on the branch yet: any change to it voids the approval.
    ApprovalWaits,
    /// The branch holds the approved plan with its record: it is there to be built.
    HandedOff,
}

impl PlanStanding {
    pub fn name(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::ApprovalWaits => "approval_waits",
            Self::HandedOff => "handed_off",
        }
    }
}

#[async_trait]
pub trait PlanApprovals: Send + Sync {
    /// The plan of `issue` on `branch`, for a session of `user`'s: only the draft's owner is
    /// given a waiting approval, so for anyone else it reads as open.
    async fn standing(
        &self,
        app: &App,
        t: &TenantId,
        issue: &IssueRef,
        branch: &str,
        user: &str,
    ) -> Result<PlanStanding>;
}

/// No adapter installed: every plan is open.
pub struct Unwired;

#[async_trait]
impl PlanApprovals for Unwired {
    async fn standing(
        &self,
        _: &App,
        _: &TenantId,
        _: &IssueRef,
        _: &str,
        _: &str,
    ) -> Result<PlanStanding> {
        Ok(PlanStanding::Open)
    }
}
