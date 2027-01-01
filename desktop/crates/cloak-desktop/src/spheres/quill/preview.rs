//! Offline examples for the existing development toolbar. Never read the owner's journal.
use super::{Local, Page, QuillView};
use chrono::Duration;
use cloak_desktop_service::domains::quill::{
    Prediction,
    daily::{Board, Evidence, Feed, Lane, Limit, Row},
};
use cloak_ui_kit::{BreakUiHarness as H, BreakUiMode};
use uuid::Uuid;

pub(super) fn view(mode: BreakUiMode, page: Option<Page>) -> QuillView {
    let count = match mode {
        BreakUiMode::Empty | BreakUiMode::Normal => 0,
        BreakUiMode::One => 1,
        BreakUiMode::WorstCase => 4,
        BreakUiMode::Huge => 1_000,
    };
    let worst = mode == BreakUiMode::WorstCase;
    let now = Local::now();
    let chat = if worst {
        format!(
            "Research notes · {} · {} · {}",
            H::WORST_NAME,
            H::WORST_CJK_RTL,
            H::WORST_ZWJ_EMOJI
        )
    } else {
        "Release research".into()
    };
    let records = if page == Some(Page::Memory) {
        (0..count).map(|i| {
            let id = Uuid::from_u128(i as u128 + 1);
            let invalidated = i % 3 == 1;
            let status = if invalidated { "Withdrawn" } else { "Yes" };
            let title = if worst && i == 0 { "Northwind-Research-Enterprise-Edition-2029.12".into() }
                else { format!("Atlas {}", i + 4) };
            Prediction {
                id, version: id, thread: format!("preview-{i}"),
                title: format!("{title} public by Jan 31, 2030?  ·  {status}"),
                statement: format!("“I think {title} will be public by January 31, 2030.”"),
                source: format!("{}  ·  Dec 24, 2026 15:42:19\u{a0}-08:00  ·  Your message",
                    if worst && i == 1 { H::WORST_SHORT_NAME } else { &chat }),
                history: match (worst, i) {
                    (true, 0) => "First call · Yes → No · Dec 19, 2026 10:24 → Yes · Dec 20, 2026 07:38 \
                        → Withdrawn · Dec 21, 2026 14:50 → Corrected to No · Dec 22, 2026 16:15 → Yes · Dec 24, 2026 08:30".into(),
                    _ if invalidated => "First call · Yes → Withdrawn · Dec 25, 2026 09:40".into(),
                    _ => "First call · Yes".into(),
                },
                invalidated, unread: i % 2 == 0,
            }
        }).collect()
    } else {
        Vec::new()
    };
    let rows = (0..count.min(100)).map(|i| {
        let long = worst && i == 0;
        let subject = if long {
            "Northwind-Labs/Atlas-Research-Enterprise-Edition-2029.12-Preview-128K-Instruct-Q4_K_M-Apple-Silicon".into()
        } else { format!("Atlas {}", i + 4) };
        let mut evidence = Vec::new();
        if i == 0 {
            evidence.push(Evidence {
                lane: Lane::Conviction, thread: "preview".into(), message: 1,
                attribution: "You · 09:42".into(), grade: 100, yes: true, probability: None,
                quote: format!("{subject} will be public by January 31, 2030."),
            });
            if long {
                evidence.push(Evidence {
                    lane: Lane::Research, thread: "preview".into(), message: 2,
                    attribution: format!("{} · 09:43", H::WORST_URL), grade: 100, yes: false, probability: None,
                    quote: format!("{subject} will not be public by January 31, 2030."),
                });
            }
        }
        Row {
            id: if long { format!("RELEASE-20300131-NORTHWIND-{}", "A".repeat(101)) } else { format!("RELEASE-{i}") },
            title: format!("Will {subject} be public by January 31, 2030?"),
            closes: now + Duration::days(7 + i as i64), binary: true, issuer: None, evidence,
            cents: if i == 0 && !long { 500 } else { 0 },
            conflict: long, reason: long.then_some("Forecasts disagree"), estimate: None,
        }
    }).collect();
    QuillView {
        board: Board {
            desk: Default::default(),
            feed: Feed::Samples,
            limits: [Limit { grade: 98, bps: 50 }, Limit::default()],
            bankroll: 1_000,
            rows,
            loaded: Some(now),
            stale: false,
            busy: false,
            discovering: false,
            refresh_due: None,
            blocked: None,
            error: None,
        },
        thread: "preview".into(),
        chat,
        eligible: count > 0,
        discover: count > 0,
        research: worst,
        enabled_chats: usize::from(count > 0),
        paused: false,
        open: true,
        records,
        hidden_records: 0,
        cleanup_failed: false,
    }
}
