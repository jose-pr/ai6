//! `ai6ctl reviews`: what a Mission's review panel decided and why, and a person's overrule,
//! through the gateway's routes. A refusal prints the gateway's reason.

use ai6::wire::reviews::{OverruleDecision, OverruleRequest, ReviewView};
use clap::Subcommand;
use reqwest::{Client, Method, Url};

use crate::access::{exchange_typed, url};
use crate::plain;

#[derive(Debug, Subcommand)]
pub(crate) enum ReviewsCommand {
    /// Show each gate's review of a Mission: the panel, every vote with its weight, model, round
    /// and reasons (needs mission.read).
    Show {
        /// The Mission's Operation.
        #[arg(long)]
        operation: String,
        /// The Mission ID.
        mission_id: String,
    },
    /// Decide over a Mission's panel, with a reason, audited (needs mission.review).
    Overrule {
        /// The Mission's Operation.
        #[arg(long)]
        operation: String,
        /// The Mission ID.
        mission_id: String,
        /// `plan` or `output`.
        #[arg(long, default_value = "output")]
        gate: String,
        /// `pass`, `redo` (the reason goes to the author) or `refuse` (the Mission fails).
        #[arg(long)]
        decision: OverruleDecision,
        /// Why.
        #[arg(long)]
        reason: String,
    },
}

pub(crate) async fn run(
    client: &Client,
    server: &Url,
    token: &str,
    command: ReviewsCommand,
) -> Result<(), String> {
    match command {
        ReviewsCommand::Show {
            operation,
            mission_id,
        } => {
            let reviews: Vec<ReviewView> = exchange_typed(
                client,
                token,
                Method::GET,
                url(
                    server,
                    &["operations", &operation, "missions", &mission_id, "reviews"],
                )?,
                None,
                None::<&()>,
            )
            .await?;
            for review in &reviews {
                print_review(review);
            }
        }
        ReviewsCommand::Overrule {
            operation,
            mission_id,
            gate,
            decision,
            reason,
        } => {
            let review: ReviewView = exchange_typed(
                client,
                token,
                Method::POST,
                url(
                    server,
                    &[
                        "operations",
                        &operation,
                        "missions",
                        &mission_id,
                        "reviews",
                        &gate,
                        "overrule",
                    ],
                )?,
                None,
                Some(&OverruleRequest { decision, reason }),
            )
            .await?;
            print_review(&review);
        }
    }
    Ok(())
}

fn print_review(review: &ReviewView) {
    println!(
        "{}\t{}\t{}\titeration {}\tround {}\tsent back {}\tturns {}\ttokens {}",
        review.gate.as_str(),
        plain(&review.policy),
        review.status.as_str(),
        review.iteration,
        review.round,
        review.sent_back,
        review.turns,
        review.tokens,
    );
    if let Some(why) = &review.why {
        println!("  why\t{}", plain(why));
    }
    for seat in &review.panel {
        println!(
            "  seat {}\t{}\tweight {}{}\t{}",
            seat.seat,
            plain(&seat.agent),
            seat.weight,
            if seat.veto { " veto" } else { "" },
            plain(&seat.model),
        );
    }
    for vote in &review.votes {
        let reasons = vote
            .reasons
            .iter()
            .map(|reason| plain(reason))
            .collect::<Vec<_>>()
            .join("; ");
        println!(
            "  {}.{}\t{}\t{}\tweight {}\t{}\t{}",
            vote.iteration,
            vote.round,
            plain(&vote.agent),
            vote.vote.as_str(),
            vote.weight,
            plain(&vote.model),
            reasons,
        );
    }
    if let Some(overrule) = &review.overrule {
        println!(
            "  overruled by {}: {}, {}",
            plain(&overrule.by),
            plain(&overrule.decision),
            plain(&overrule.reason),
        );
    }
}
