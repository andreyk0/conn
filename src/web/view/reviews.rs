//! Review requests as inbox cards: each pull request waiting on the user, the message that
//! asked, and what reading the queue could not see; and the review log, of what was done from
//! the cards.

use maud::{Html, html};

use super::Ctx;
use super::card::post_button;
use super::fmt::{ago, clock, external_link, redact};
use crate::model::{
    CardVerdict, Dismissal, Reaction, ReviewCard, ReviewLogRow, ReviewOutcome, ReviewsView,
};
use crate::reviews::Ask;
use crate::reviews::classify::FlaggedBy;
use crate::types::SafeUrl;
use crate::web::route::{Page, PostRoute};

/// The review part of the inbox: what could not be read, then a card per request, then how
/// many requests are dismissed, linking the log that can restore them.
pub(super) fn section(ctx: &Ctx<'_>) -> Html {
    match &ctx.model.reviews {
        ReviewsView::Off | ReviewsView::NeverRead => html! {},
        ReviewsView::Failed { at, reason } => html! {
            p.problem {
                "Review requests could not be read " (ago(*at, ctx.now)) " (" (clock(ctx.zone, *at)) "): " (reason)
            }
        },
        ReviewsView::Listed {
            cards,
            dismissed,
            problems,
            failure,
            read_at,
        } => html! {
            @if let Some((at, reason)) = failure {
                p.problem {
                    "Review requests could not be read again " (ago(*at, ctx.now)) ": " (reason)
                    "; the cards below are from " (ago(*read_at, ctx.now)) "."
                }
            }
            @for problem in problems {
                p.problem { "Review requests: " (problem) }
            }
            @for card in cards { (review_card(ctx, card)) }
            @if *dismissed > 0 {
                p.muted {
                    (dismissed) @if *dismissed == 1 { " review request is" } @else { " review requests are" }
                    " dismissed; the " a href=(Page::ReviewLog.to_string()) { "Review log" } " can restore them."
                }
            }
        },
    }
}

/// What the classifier said: a highlighted list of reasons to look, or a quiet line.
fn verdict(card: &ReviewCard) -> Html {
    match &card.verdict {
        CardVerdict::Pending => html! { p.muted.verdict { "Not classified yet." } },
        CardVerdict::Routine => html! { p.muted.verdict { "Routine: nothing flagged." } },
        CardVerdict::Unclassified(reason) => html! {
            p.verdict.unclassified { "Not classified: " (reason) }
        },
        CardVerdict::Look(flags) => html! {
            div.verdict.look {
                strong { "Look here" }
                @if let Some(url) = &card.pr_url {
                    " · " (external_link(&files_url(url), &html! { "files changed" }))
                }
                ul {
                    @for flag in flags {
                        li {
                            span.flag-by { @match flag.by { FlaggedBy::Rule => "rule", FlaggedBy::Model => "model" } }
                            " "
                            @if let Some(file) = &flag.file { code { (file) } ": " }
                            (flag.why)
                        }
                    }
                }
            }
        },
    }
}

/// The pull request's "Files changed" tab.
fn files_url(pr: &SafeUrl) -> SafeUrl {
    SafeUrl::parse(&format!("{}/files", pr.as_str())).unwrap_or_else(|_| pr.clone())
}

/// A button posting `ask` to `route`, as Dismiss and Restore do.
fn ask_button(route: PostRoute, ask: &Ask, label: &str) -> Html {
    let pr = ask.pr.to_string();
    let fields = [
        ("pr", pr.as_str()),
        ("channel", ask.channel.as_str()),
        ("ts", ask.ts.as_str()),
    ];
    post_button(route, &fields, label, "")
}

fn review_card(ctx: &Ctx<'_>, card: &ReviewCard) -> Html {
    let pr = card.ask.pr.to_string();
    let pr_text = redact(&pr);
    html! {
        article.card.review {
            div.card-head {
                span.badge.review { "Review" }
                h2 {
                    @if let Some(url) = &card.pr_url {
                        (external_link(url, &html! { (pr_text) }))
                    } @else {
                        (pr_text)
                    }
                }
                span.muted { "by " (card.author) }
                span.muted {
                    "+" (card.additions) " −" (card.deletions) " · " (card.files)
                    @if card.files == 1 { " file" } @else { " files" }
                    " · " (card.head.short())
                }
            }
            p.review-title { (card.title) }
            (verdict(card))
            div.body { (ctx.markdown(&card.request)) }
            p.muted {
                (card.requester) " asked"
                @if let Some(at) = card.requested_at { " " (ago(at, ctx.now)) }
                @if let Some(url) = &card.message_url {
                    " in " (external_link(url, &html! { "Slack" }))
                }
            }
            div.actions {
                (post_button(
                    PostRoute::ApproveReview,
                    &[("pr", &pr), ("head", card.head.as_str())],
                    "Approve",
                    "primary",
                ))
                (ask_button(PostRoute::DismissReview, &card.ask, "Dismiss"))
            }
        }
    }
}

/// What was done from review cards, newest first: each approval with how its 👍 went, each
/// dismissal with a Restore while it stands.
pub(super) fn log_page(ctx: &Ctx<'_>) -> Html {
    let Some(rows) = &ctx.model.review_log else {
        return html! {
            p.empty { "No [reviews] section is configured, so there are no review cards to approve or dismiss." }
        };
    };
    html! {
        @if rows.is_empty() {
            p.empty { "Nothing approved or dismissed from a review card yet." }
        } @else {
            table.items {
                tr { th { "When" } th { "Pull request" } th { "Asked by" } th { "Done" } th { "Outcome" } }
                @for row in rows {
                    tr {
                        td.when { (clock(ctx.zone, row.at)) }
                        td {
                            @if let Some(url) = &row.pr_url {
                                (external_link(url, &html! { (redact(&row.pr)) }))
                            } @else {
                                (redact(&row.pr))
                            }
                            " " span.muted { (row.title) " · by " (row.author) }
                        }
                        td {
                            @if let Some(url) = &row.message_url {
                                (external_link(url, &html! { (row.requester) }))
                            } @else {
                                (row.requester)
                            }
                        }
                        (done_cells(ctx, row))
                    }
                }
            }
        }
    }
}

/// What a log row did, and how that went: an approval's verdict and its 👍, or a dismissal and
/// where it stands.
fn done_cells(ctx: &Ctx<'_>, row: &ReviewLogRow) -> Html {
    match &row.outcome {
        ReviewOutcome::Approved {
            head,
            verdict,
            flags,
            reaction,
        } => html! {
            td.verdict {
                "approved · " (verdict)
                @if !flags.is_empty() {
                    details.flags {
                        summary.muted { (flags.len()) @if flags.len() == 1 { " point" } @else { " points" } }
                        ul { @for flag in flags { li { (flag) } } }
                    }
                }
            }
            td.reaction {
                @match reaction {
                    Reaction::Pending => span.muted { "👍 adding…" },
                    Reaction::Added { at } => span { "👍 added " (ago(*at, ctx.now)) },
                    Reaction::Failed { reason, .. } => {
                        span.problem { "👍 failed: " (reason) }
                        " "
                        (post_button(PostRoute::RetryReaction, &[("pr", &row.pr), ("head", head)], "Retry", ""))
                    }
                }
            }
        },
        ReviewOutcome::Dismissed(dismissal) => html! {
            td { "dismissed" }
            td {
                @match dismissal {
                    Dismissal::Standing(ask) => (ask_button(PostRoute::RestoreReview, ask, "Restore")),
                    Dismissal::Restored(at) => span.muted { "restored " (ago(*at, ctx.now)) },
                    Dismissal::Lapsed => span.muted { "lapsed: holds no card back" },
                    Dismissal::Unreadable => span.problem { "the journal's line names no ask" },
                }
            }
        },
    }
}
