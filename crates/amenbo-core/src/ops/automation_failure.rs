//! **What a step that fell over hands on through its error way out** (`AMB-D-1234`): the kind of failure,
//! why, and when it can be tried again — the three outputs every error way out carries
//! ([`crate::model::AutomationPortFill`]). Amenbo fills them, never the step: a script, a built-in and an
//! agent alike leave them to the run.
//!
//! **The kind is one word of a fixed list** ([`FailureKind`]). A person splits on it by writing the word
//! as the name of a way out of the built-in that splits by its input, so the words stay as they are
//! whatever language the app is shown in: a word that changed with it would leave a line drawn under the
//! other one never taken. A kind Amenbo adds later leaves by the way out for a value no other way out
//! names ([`crate::ops::automation_builtin_split::UNMATCHED`]) until somebody writes it.

use crate::time::Timestamp;

/// **The kind of failure**, as the error way out's kind output ([`crate::model::AutomationPortFill::Kind`])
/// carries it ([`Self::word`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureKind {
    /// The program, the agent or what it needs could not be started — a file the step reads that was not
    /// there included.
    NotStarted,
    /// The program or the agent ended with an exit code other than 0, or with none.
    ExitCode,
    /// The program was still running when its timeout came, and was stopped.
    TimedOut,
    /// What the step left does not hold: `output.json` or the way-out file missing or unreadable, a way out
    /// the step does not declare, or an output it requires left out.
    BadOutput,
    /// The agent's provider refused it as not logged in.
    Auth,
    /// The agent's provider refused it over payment.
    Billing,
    /// The agent's provider refused it over a usage limit. The time it lifts is the time output
    /// ([`crate::model::AutomationPortFill::Time`]).
    Limit,
    /// Any other — a built-in that could not finish, a step that left by the error way out of its own
    /// accord, a program stopped before it ended, a program nothing was waiting for any more.
    Other,
}

impl FailureKind {
    /// Every kind, in the order a list of them is written.
    pub const ALL: [FailureKind; 8] = [
        FailureKind::NotStarted,
        FailureKind::ExitCode,
        FailureKind::TimedOut,
        FailureKind::BadOutput,
        FailureKind::Auth,
        FailureKind::Billing,
        FailureKind::Limit,
        FailureKind::Other,
    ];

    /// **The word the kind is handed on as** — fixed, and the same in every language the app is shown in.
    pub fn word(self) -> &'static str {
        match self {
            FailureKind::NotStarted => "起動できない",
            FailureKind::ExitCode => "終了コード",
            FailureKind::TimedOut => "時間切れ",
            FailureKind::BadOutput => "出力が不正",
            FailureKind::Auth => "認証",
            FailureKind::Billing => "課金",
            FailureKind::Limit => "上限",
            FailureKind::Other => "そのほか",
        }
    }
}

/// **One failure, as the error way out hands it on**: its kind, why — the sentence the step is reported
/// with — and, where the failure says one, when the step can be tried again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub kind: FailureKind,
    pub reason: String,
    pub until: Option<Timestamp>,
}

impl Failure {
    /// A failure of `kind` that says no time to try again from.
    pub fn new(kind: FailureKind, reason: impl Into<String>) -> Self {
        Self { kind, reason: reason.into(), until: None }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{DONE_EXIT, ERROR_EXIT};
    use crate::ops::automation_builtin_split::UNMATCHED;

    #[test]
    fn every_word_can_be_written_as_a_way_out_of_the_split_by_its_input() {
        let words: Vec<&str> = FailureKind::ALL.iter().map(|k| k.word()).collect();
        let mut unique = words.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), words.len(), "no two kinds share a word: {words:?}");
        for word in words {
            assert_eq!(word, word.trim(), "matched with the spaces around it dropped");
            assert!(!word.is_empty());
            assert!(![ERROR_EXIT, UNMATCHED, DONE_EXIT].contains(&word), "'{word}' is a name Amenbo keeps");
        }
    }
}
