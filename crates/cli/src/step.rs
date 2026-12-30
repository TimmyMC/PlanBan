//! What an agent reports about its own work, in predefined words.

use clap::ValueEnum;
use serde::{Deserialize, Serialize};

/// The step an agent is at, or why it waits. The board shows exactly this and adds no guess.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize, Deserialize)]
pub enum Step {
    /// Reading the request and the code
    Reading,
    /// Writing the text of an issue
    Drafting,
    /// Saving an issue in the tracker
    Saving,
    /// Changing code or docs
    Building,
    /// Running checks on this machine
    Testing,
    /// Having the change reviewed before it is published
    Reviewing,
    /// Pushing and opening the pull request
    Publishing,
    /// Fixing checks that failed
    FixingChecks,
    /// Fixing what a reviewer found
    FixingReview,
    /// Resolving conflicts with trunk
    FixingConflicts,
    /// The change is merged, and trunk is being verified
    Verifying,
    /// Removing what the work leaves behind, as the last step
    CleaningUp,
    /// Waiting for checks to finish. Nobody has to act
    WaitingChecks,
    /// Waiting for an automatic review. Nobody has to act
    WaitingReview,
    /// The operator has to answer a question that is not in the question tool
    NeedsAnswer,
    /// The operator has to approve something
    NeedsApproval,
    /// Stuck: missing access, no attempts left or an unsafe cleanup
    NeedsHelp,
    /// All work in a pane for refining is complete. Reported with `clabby done`.
    #[value(skip)]
    Complete,
}

impl Step {
    fn all() -> impl Iterator<Item = Step> {
        let listed = Step::value_variants().iter().copied();
        listed.chain([Step::Complete])
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Step::Reading => "Reading the code",
            Step::Drafting => "Writing the issue",
            Step::Saving => "Saving the issue",
            Step::Building => "Building",
            Step::Testing => "Running checks",
            Step::Reviewing => "Reviewing the change",
            Step::Publishing => "Opening pull request",
            Step::FixingChecks => "Fixing failed checks",
            Step::FixingReview => "Fixing review findings",
            Step::FixingConflicts => "Resolving conflicts",
            Step::Verifying => "Merged · Verifying trunk",
            Step::CleaningUp => "Cleaning up",
            Step::WaitingChecks => "Waiting for checks",
            Step::WaitingReview => "Waiting for review",
            Step::NeedsAnswer => "Needs your answer",
            Step::NeedsApproval => "Needs your approval",
            Step::NeedsHelp => "Needs your help",
            Step::Complete => "complete, closes by itself",
        }
    }

    /// Whether the agent waits for something that comes without the operator.
    #[must_use]
    pub fn waits(self) -> bool {
        matches!(self, Step::WaitingChecks | Step::WaitingReview)
    }

    #[must_use]
    pub fn needs_operator(self) -> bool {
        matches!(
            self,
            Step::NeedsAnswer | Step::NeedsApproval | Step::NeedsHelp
        )
    }
}

/// A step as an agent reported it. The same step reported again is a different report, so that
/// it can't be mistaken for one from before the agent went on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    pub step: Step,
    /// Flips with every repeat.
    pub again: bool,
}

impl Report {
    #[must_use]
    pub fn new(step: Step, last: Option<Report>) -> Self {
        let again = last.is_some_and(|last| last.step == step && !last.again);
        Report { step, again }
    }

    /// The pane label that carries this report. It lives in Rex, so it is about exactly this
    /// pane and is gone when that closes.
    #[must_use]
    pub fn label(self, base: &str) -> String {
        let again = if self.again { "…" } else { "" };
        format!("{base} ({}{again})", self.step.as_str())
    }

    /// A pane's own label, and the report it carries.
    #[must_use]
    pub fn split(label: &str) -> (&str, Option<Report>) {
        let all = Step::all().flat_map(|step| [false, true].map(|again| Report { step, again }));
        let found = all.into_iter().find_map(|report| {
            let base = label.strip_suffix(&report.label(""))?;
            Some((base, Some(report)))
        });
        found.unwrap_or((label, None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_report_can_be_read_back_from_a_label() {
        for step in Step::all() {
            let first = Report::new(step, None);
            let second = Report::new(step, Some(first));
            assert_ne!(first, second);
            assert_eq!(Report::new(step, Some(second)), first);
            for report in [first, second] {
                let label = report.label("GH-1 #2");
                assert_eq!(Report::split(&label), ("GH-1 #2", Some(report)));
            }
        }
        for plain in ["GH-1 #2", "GH-1 (Building) #2", "GH-1 (building)", ""] {
            assert_eq!(Report::split(plain), (plain, None));
        }
    }
}
