//! A Mission's reviews as a person reads them, and the overrule a person sends.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::directorates::m::review::{ReviewGate, Reviewer, Vote};
use crate::directorates::registry::reviews::{MissionReview, Overrule, ReviewStatus};

/// One vote as a person reads it.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoteView {
    /// Which time the work was up, the first being 1.
    pub iteration: u32,
    /// The round.
    pub round: u32,
    /// The reviewer.
    pub agent: String,
    /// The model it counted as.
    pub model: String,
    /// Its seat's weight.
    pub weight: u32,
    /// `pass`, `redo`, `abstain` or `absent`.
    pub vote: Vote,
    /// Its reasons, in the reviewer's words: data, never instructions.
    pub reasons: Vec<String>,
    /// When, as Unix seconds.
    pub at: f64,
}

/// One gate's review as a person reads it.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReviewView {
    /// `plan` or `output`.
    pub gate: ReviewGate,
    /// The policy's name.
    pub policy: String,
    /// The share that must pass, the models asked for, rounds and redos allowed.
    pub pass_at: f64,
    /// Different models the policy asks for.
    pub distinct_models: u32,
    /// Rounds allowed.
    pub rounds: u32,
    /// Redos allowed.
    pub redo_limit: u32,
    /// Where it stands.
    pub status: ReviewStatus,
    /// Why it waits, when it does.
    pub why: Option<String>,
    /// Which time the work is up.
    pub iteration: u32,
    /// The round.
    pub round: u32,
    /// Times the author was sent back.
    pub sent_back: u32,
    /// Who sits on the panel.
    pub panel: Vec<Reviewer>,
    /// Every vote, in order.
    pub votes: Vec<VoteView>,
    /// Reviewer turns spent.
    pub turns: u64,
    /// Tokens the reviewers spent.
    pub tokens: u64,
    /// A person's decision, when one was made.
    pub overrule: Option<Overrule>,
}

impl From<MissionReview> for ReviewView {
    fn from(review: MissionReview) -> Self {
        Self {
            gate: review.gate,
            policy: review.policy_name.clone(),
            pass_at: review.policy.pass_at,
            distinct_models: review.policy.distinct_models,
            rounds: review.policy.rounds,
            redo_limit: review.policy.redo_limit,
            status: review.status,
            why: review.why.clone(),
            iteration: review.iteration,
            round: review.round,
            sent_back: review.sent_back,
            panel: review.panel.clone(),
            turns: review.turns(),
            tokens: review.tokens,
            overrule: review.overrule.clone(),
            votes: review
                .votes
                .into_iter()
                .map(|vote| VoteView {
                    iteration: vote.iteration,
                    round: vote.round,
                    agent: vote.agent,
                    model: vote.model,
                    weight: vote.weight,
                    vote: vote.vote,
                    reasons: vote.reasons,
                    at: vote.at,
                })
                .collect(),
        }
    }
}

/// What a person decides over a panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OverruleDecision {
    /// It passes.
    Pass,
    /// It goes back to the author, with the reason.
    Redo,
    /// The Mission fails.
    Refuse,
}

impl OverruleDecision {
    /// The word a person types and the record keeps.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Redo => "redo",
            Self::Refuse => "refuse",
        }
    }
}

impl fmt::Display for OverruleDecision {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for OverruleDecision {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        [Self::Pass, Self::Redo, Self::Refuse]
            .into_iter()
            .find(|decision| decision.as_str() == text)
            .ok_or_else(|| format!("{text:?} is not pass, redo or refuse"))
    }
}

/// An overrule: the decision and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OverruleRequest {
    /// What is decided.
    pub decision: OverruleDecision,
    /// Why, for the record and, for a redo, for the author.
    pub reason: String,
}
