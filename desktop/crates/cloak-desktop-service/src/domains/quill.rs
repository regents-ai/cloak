//! Owner-only forecast journal. Never projected into a worker, transcript, notes or IPC.
pub mod daily;
mod h100;
mod store;
use cloak_core::predict::forecast;
pub use cloak_core::predict::{chains, products, replay};

use super::workspace_agent::{ConversationThread, WorkspaceAgentState, WorkspaceMessage};
use crate::service::{DesktopService, ServiceInner, broadcast_workspace_update};
use chrono::{DateTime, FixedOffset, Local, Utc};
use forecast::Forecast;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

use cloak_core::predict::daily::Source;
pub fn eligible(t: &ConversationThread) -> bool {
    t.saved
        && !t.exclude_personal_context
        && t.return_destination.is_none()
        && t.work_task_id.is_none()
        && t.work_source_context.is_none()
        && t.persistence_error.is_none()
        && t.save.last_save_error.is_none()
}

fn available(g: &ServiceInner) -> bool {
    !g.meta.locked && !g.workspace_agent.paranoid_mode && !g.door_gateway.is_paranoid_enabled()
}

fn message<'a>(source: &Source, g: &'a ServiceInner) -> Option<&'a WorkspaceMessage> {
    if !available(g) {
        return None;
    }
    resolve(&g.workspace_agent, source, "user")
}

fn resolve_text<'a>(wa: &'a WorkspaceAgentState) -> impl Fn(&Source, &str) -> Option<&'a str> {
    |source, role| resolve(wa, source, role).map(|m| m.content.as_str())
}

fn resolve<'a>(
    wa: &'a WorkspaceAgentState,
    source: &Source,
    role: &str,
) -> Option<&'a WorkspaceMessage> {
    if wa.gate_store.is_tombstoned(&source.thread) {
        return None;
    }
    let t = wa.thread_by_id(&source.thread)?;
    if !eligible(t) || t.save.sent_files.contains_key(&source.message) {
        return None;
    }
    t.messages.iter().find(|m| {
        m.id == source.message
            && m.role == role
            && m.completion_status.is_none()
            && !m.streaming
            && source.digest == <[u8; 32]>::from(Sha256::digest(m.content.as_bytes()))
    })
}

#[derive(Serialize, Deserialize)]
enum Event {
    Saved { source: Source, call: Forecast },
    Reversed(DateTime<Utc>),
    Invalidated(DateTime<Utc>),
    Corrected(DateTime<Utc>, bool),
    Reviewed,
}

struct Record {
    id: Uuid,
    version: Uuid,
    source: Source,
    call: Forecast,
    revisions: Vec<(DateTime<Utc>, &'static str)>,
    current: Option<bool>,
    unread: bool,
}

impl Record {
    fn new(id: Uuid, version: Uuid, source: Source, call: Forecast) -> Self {
        Self {
            id,
            version,
            source,
            current: Some(call.yes),
            call,
            revisions: Vec::new(),
            unread: true,
        }
    }
    fn apply(&mut self, version: Uuid, event: Event) -> Result<(), String> {
        match event {
            Event::Reversed(time) => {
                let yes = !self.current.ok_or("This forecast was withdrawn.")?;
                self.current = Some(yes);
                self.revisions.push((time, side(yes)));
            }
            Event::Invalidated(time) if self.current.is_some() => {
                self.current = None;
                self.revisions.push((time, "Withdrawn"));
            }
            Event::Corrected(time, yes) if self.current.is_none() => {
                self.current = Some(yes);
                self.revisions.push((
                    time,
                    if yes {
                        "Corrected to Yes"
                    } else {
                        "Corrected to No"
                    },
                ));
            }
            Event::Reviewed => self.unread = false,
            _ => return Err("This forecast needs review.".into()),
        }
        if !matches!(event, Event::Reviewed) {
            self.unread = true;
        }
        self.version = version;
        Ok(())
    }
}

struct Pending {
    run: u64,
    source: Source,
    personal: bool,
    match_markets: bool,
    research_model: Option<String>,
}

#[derive(Default)]
pub(crate) struct Quill {
    daily: daily::Daily,
    discover: BTreeSet<String>,
    pending: BTreeMap<String, Pending>,
    suggestions: BTreeMap<String, Record>,
    journal: Option<Vec<Record>>,
    watch: Option<store::Watch>,
    paused: bool,
    cleanup_failed: bool,
}

pub struct Prediction {
    pub id: Uuid,
    pub version: Uuid,
    pub thread: String,
    pub title: String,
    pub statement: String,
    pub source: String,
    pub history: String,
    pub invalidated: bool,
    pub unread: bool,
}

#[derive(Default)]
pub struct QuillView {
    pub board: daily::Board,
    pub research: bool,
    pub thread: String,
    pub chat: String,
    pub eligible: bool,
    pub discover: bool,
    pub enabled_chats: usize,
    pub paused: bool,
    pub open: bool,
    pub records: Vec<Prediction>,
    pub hidden_records: usize,
    pub cleanup_failed: bool,
}

#[derive(Clone, Copy)]
pub enum Edit {
    Reverse,
    Invalidate,
    Correct(bool),
    Review,
    Forget,
}

#[derive(Clone)]
pub enum QuillAction {
    Discover(String, bool),
    Research(String, bool),
    Markets(daily::Change),
    Pause(bool),
    Open,
    Close,
    Save(Uuid),
    Dismiss(Uuid),
    Edit(Uuid, Uuid, Edit),
}

fn side(yes: bool) -> &'static str {
    if yes { "Yes" } else { "No" }
}

impl Record {
    fn view(&self, g: &ServiceInner) -> Option<Prediction> {
        let src = &self.source;
        let msg = message(src, g)?;
        let t = g.workspace_agent.thread_by_id(&src.thread)?;
        let quote = forecast::sentence(&msg.content, self.call.sentence)?;
        let mut history = format!("First call · {}", side(self.call.yes));
        for (at, change) in &self.revisions {
            history.push_str(&format!(
                "  →  {change} · {}",
                at.with_timezone(&Local).format("%b %-d, %Y %H:%M")
            ));
        }
        Some(Prediction {
            id: self.id,
            version: self.version,
            thread: src.thread.clone(),
            title: format!(
                "{} public by {}?  ·  {}",
                self.call.subject,
                self.call.by.format("%b %-d, %Y"),
                self.current.map(side).unwrap_or("Withdrawn")
            ),
            statement: format!("“{quote}”"),
            source: format!(
                "{}  ·  {}  ·  {}",
                t.display_title(),
                src.sent.format("%b %-d, %Y %H:%M:%S\u{a0}%:z"),
                if src.queued {
                    "Queued message"
                } else {
                    "Your message"
                }
            ),
            history,
            invalidated: self.current.is_none(),
            unread: self.unread,
        })
    }
}

// Keep only a source reference between actual dispatch and the durable reply.
pub(crate) fn sent(
    g: &mut ServiceInner,
    thread: &str,
    run: u64,
    m: &WorkspaceMessage,
    queued: bool,
    has_files: bool,
) {
    let Some(t) = g.workspace_agent.thread_by_id(thread) else {
        return;
    };
    let q = &mut g.skycloak.quill;
    q.suggestions.remove(thread);
    q.pending.remove(thread);
    let personal = q.discover.contains(thread);
    let research_model = q
        .daily
        .research
        .contains(thread)
        .then(|| t.selected_model.clone());
    if has_files
        || (!personal && research_model.is_none())
        || q.paused
        || !eligible(t)
        || m.role != "user"
        || !available(g)
    {
        return;
    }
    let source = new_source(thread, m, queued, Local::now().fixed_offset());
    g.skycloak.quill.pending.insert(
        thread.into(),
        Pending {
            run,
            source,
            personal,
            match_markets: true,
            research_model,
        },
    );
}

fn new_source(
    thread: &str,
    m: &WorkspaceMessage,
    queued: bool,
    sent: DateTime<FixedOffset>,
) -> Source {
    Source {
        thread: thread.into(),
        message: m.id,
        digest: Sha256::digest(m.content.as_bytes()).into(),
        sent,
        queued,
    }
}

pub(crate) fn finish(
    g: &mut ServiceInner,
    thread: &str,
    run: u64,
    reply: Option<u64>,
    success: bool,
) {
    let q = &mut g.skycloak.quill;
    if q.pending.get(thread).is_none_or(|p| p.run != run) {
        return;
    }
    let Some(p) = q.pending.remove(thread) else {
        return;
    };
    if !success || q.paused || message(&p.source, g).is_none() {
        return;
    }
    let Some(t) = g.workspace_agent.thread_by_id(thread) else {
        return;
    };
    // A reply that crosses midnight must not size a new day without its opposing prompt.
    let completed = Local::now().fixed_offset();
    let match_markets = p.match_markets && p.source.sent.date_naive() == completed.date_naive();
    let q = &mut g.skycloak.quill;
    if p.personal
        && q.discover.contains(thread)
        && let Some(m) = t.messages.iter().find(|m| m.id == p.source.message)
    {
        if match_markets {
            q.daily.observe(p.source.clone(), None, &m.content);
        }
        if let Some(call) = forecast::suggest(&m.content, p.source.sent) {
            let id = Uuid::new_v4();
            q.suggestions
                .insert(thread.into(), Record::new(id, id, p.source, call));
        }
    }
    if match_markets
        && let (Some(model), Some(id)) = (p.research_model, reply)
        && q.daily.research.contains(thread)
        && let Some(m) = t.messages.iter().find(|m| {
            m.id == id && m.role == "assistant" && !m.streaming && m.completion_status.is_none()
        })
    {
        q.daily.observe(
            new_source(thread, m, false, completed),
            Some(model),
            &m.content,
        );
    }
}

// Reconcile committed source removals before any journal presentation, including after a crash.
fn reconcile_journal(g: &mut ServiceInner, removed: Option<&str>) -> Result<Vec<Record>, String> {
    let wa = &g.workspace_agent;
    let mut current = BTreeMap::new();
    let mut deferred = false;
    let entries = store::reconcile(&wa.workspace_root, |item| {
        let id = &item.source.thread;
        let thread = wa.thread_by_id(id);
        let missing = thread.is_none() && wa.gate_store.loaded_session(id).is_none();
        if removed != Some(id) && !wa.gate_store.is_tombstoned(id) {
            let absent = missing
                || thread.is_some_and(|t| {
                    !t.saved || (eligible(t) && message(&item.source, g).is_none())
                });
            if !absent {
                return true;
            }
            if !available(g) || (missing && !wa.gate_store.load_errors().is_empty()) {
                deferred = true;
                return true;
            }
            // A second process may have saved this chat or turn since we loaded history.
            let same = current
                .entry(id.clone())
                .or_insert_with(|| wa.gate_store.saved_history_is_current(id));
            if !matches!(same, Ok(true)) {
                deferred |= same.is_err();
                return true;
            }
        }
        false
    })?;
    g.skycloak.quill.cleanup_failed = deferred;
    Ok(entries)
}

// A change of mind or withdrawal in another window retires the original match.
// Marking a call reviewed leaves its forecast unchanged.
fn refresh_forecasts(g: &mut ServiceInner) -> Result<(), String> {
    let q = &mut g.skycloak.quill;
    if q.journal.as_ref().is_none_or(Vec::is_empty) && !q.daily.has_saved() {
        q.watch = None;
        return Ok(());
    }
    let watch = match &mut q.watch {
        Some(watch) => watch,
        None => q
            .watch
            .insert(store::Watch::open(&g.workspace_agent.workspace_root)?),
    };
    if let Some(records) = watch.records_if_changed(&g.workspace_agent.workspace_root)? {
        let unchanged = records
            .iter()
            .filter(|record| record.revisions.is_empty())
            .map(|record| record.id)
            .collect();
        q.daily.retain_saved(&unchanged);
        if let Some(open) = &mut q.journal {
            *open = records;
        }
    }
    Ok(())
}

fn clear_source(q: &mut Quill, thread: &str) {
    q.discover.remove(thread);
    q.daily.research.remove(thread);
    q.daily.revoke(thread, None, q.discover.is_empty());
    q.suggestions.remove(thread);
    q.pending.remove(thread);
}

fn check_source(g: &mut ServiceInner, thread: &str) -> Result<(), String> {
    let history = &g.workspace_agent.gate_store;
    if history.loaded_session(thread).is_some()
        && history
            .saved_history_is_current(thread)
            .map_err(|_| "Quill couldn’t verify the saved chat. Try again.")?
    {
        return Ok(());
    }
    clear_source(&mut g.skycloak.quill, thread);
    Err("The saved chat changed. Reopen Cloak to load the latest history.".into())
}

pub(crate) fn remove_thread(g: &mut ServiceInner, thread: &str) {
    clear_source(&mut g.skycloak.quill, thread);
    let open = g.skycloak.quill.journal.take().is_some();
    if !available(g) {
        // The next explicit open reconciles committed removals before showing anything.
        g.skycloak.quill.cleanup_failed = true;
        return;
    }
    let result = reconcile_journal(g, Some(thread));
    if result.is_err() {
        g.skycloak.quill.cleanup_failed = true;
    }
    if open {
        g.skycloak.quill.journal = result.ok()
    }
}

impl DesktopService {
    pub fn quill_chat_status(&self, thread: &str) -> Option<&'static str> {
        let g = self.lock_inner();
        let q = &g.skycloak.quill;
        if q.paused
            || !available(&g)
            || !g.workspace_agent.thread_by_id(thread).is_some_and(eligible)
        {
            return None;
        }
        match (
            q.discover.contains(thread),
            q.daily.research.contains(thread),
        ) {
            (true, true) => Some("Conviction + Research"),
            (true, false) => Some("Conviction"),
            (false, true) => Some("External Research"),
            _ => None,
        }
    }

    pub fn quill_suggestion(&self, thread: &str) -> Option<Prediction> {
        let g = self.lock_inner();
        g.skycloak.quill.suggestions.get(thread)?.view(&g)
    }

    pub fn quill_view(&self) -> Option<QuillView> {
        self.quill_view_for(daily::desk::Mode::Predict)
    }

    pub fn quill_view_for(&self, mode: daily::desk::Mode) -> Option<QuillView> {
        let mut g = self.lock_inner();
        if !available(&g) {
            return None;
        }
        let verified = refresh_forecasts(&mut g).is_ok();
        let q = &g.skycloak.quill;
        let board = daily::view(&g, mode, verified);
        if !mode.markets() {
            return Some(QuillView {
                board,
                paused: q.paused,
                ..Default::default()
            });
        }
        let id = &g.workspace_agent.active_thread_id;
        let t = g.workspace_agent.thread_by_id(id);
        let journal = q.journal.as_deref().unwrap_or_default();
        let records: Vec<_> = if verified {
            journal.iter().rev().filter_map(|r| r.view(&g)).collect()
        } else {
            Vec::new()
        };
        Some(QuillView {
            thread: id.clone(),
            chat: t.map(ConversationThread::display_title).unwrap_or_default(),
            eligible: t.is_some_and(eligible),
            discover: q.discover.contains(id),
            research: q.daily.research.contains(id),
            board,
            enabled_chats: q.discover.union(&q.daily.research).count(),
            paused: q.paused,
            open: q.journal.is_some(),
            hidden_records: journal.len() - records.len(),
            records,
            cleanup_failed: q.cleanup_failed || !verified,
        })
    }

    pub fn quill_action(&self, action: QuillAction) -> Result<(), String> {
        let mut g = self.lock_chat_history();
        if !available(&g) {
            return Err("Unlock Cloak and leave Paranoid Mode to use Quill.".into());
        }
        let root = g.workspace_agent.workspace_root.clone();
        let stale = "This forecast changed. Reopen the journal to review it.";
        match action {
            QuillAction::Markets(change) => daily::change(&mut g, change)?,
            QuillAction::Discover(ref id, on) | QuillAction::Research(ref id, on) => {
                let research = matches!(action, QuillAction::Research(..));
                let id = id.clone();
                if on && g.skycloak.quill.paused {
                    return Err("Resume discovery to enable a source.".into());
                }
                if on
                    && (g.workspace_agent.active_thread_id != id
                        || !g.workspace_agent.thread_by_id(&id).is_some_and(eligible))
                {
                    return Err("Select a saved personal chat to enable predictions.".into());
                }
                let q = &mut g.skycloak.quill;
                let selected = if research {
                    &mut q.daily.research
                } else {
                    &mut q.discover
                };
                if on {
                    selected.insert(id);
                } else {
                    selected.remove(&id);
                    q.daily.revoke(&id, Some(research), q.discover.is_empty());
                    if let Some(turn) = q.pending.get_mut(&id) {
                        if research {
                            turn.research_model = None;
                        } else {
                            turn.personal = false;
                        }
                    }
                    if !research {
                        q.suggestions.remove(&id);
                    }
                }
            }
            QuillAction::Pause(paused) => {
                let q = &mut g.skycloak.quill;
                q.paused = paused;
                if paused {
                    q.pending.clear();
                    q.daily.pause();
                    q.suggestions.clear()
                }
            }
            QuillAction::Open => {
                let records = reconcile_journal(&mut g, None)?;
                g.skycloak.quill.journal = Some(records);
            }
            QuillAction::Close => g.skycloak.quill.journal = None,
            QuillAction::Save(id) | QuillAction::Dismiss(id) => {
                let q = &g.skycloak.quill;
                let item = q.suggestions.values().find(|r| r.id == id).ok_or(stale)?;
                let thread = item.source.thread.clone();
                if matches!(action, QuillAction::Save(_)) {
                    if q.paused
                        || !q.discover.contains(&thread)
                        || message(&item.source, &g).is_none()
                    {
                        return Err(stale.into());
                    }
                    let event = Event::Saved {
                        source: item.source.clone(),
                        call: item.call.clone(),
                    };
                    let version =
                        store::write(&root, id, None, &event, || check_source(&mut g, &thread))?;
                    let mut saved = g.skycloak.quill.suggestions.remove(&thread).ok_or(stale)?;
                    saved.version = version;
                    g.skycloak.quill.daily.link_saved(&saved.source, id);
                    if let Some(items) = &mut g.skycloak.quill.journal {
                        items.push(saved)
                    }
                } else if let Some(item) = g.skycloak.quill.suggestions.remove(&thread) {
                    g.skycloak.quill.daily.ignore(&thread, item.source.message);
                }
            }
            QuillAction::Edit(id, prior, edit) => {
                let entries = g.skycloak.quill.journal.as_ref().ok_or(stale)?;
                let i = entries
                    .iter()
                    .position(|r| {
                        r.id == id && r.version == prior && message(&r.source, &g).is_some()
                    })
                    .ok_or(stale)?;
                let record = &entries[i];
                let source = (record.source.thread.clone(), record.source.message);
                let event = match edit {
                    Edit::Forget => None,
                    Edit::Review if record.unread => Some(Event::Reviewed),
                    Edit::Reverse if record.current.is_some() => Some(Event::Reversed(Utc::now())),
                    Edit::Invalidate if record.current.is_some() => {
                        Some(Event::Invalidated(Utc::now()))
                    }
                    Edit::Correct(yes) if record.current.is_none() => {
                        Some(Event::Corrected(Utc::now(), yes))
                    }
                    _ => return Err(stale.into()),
                };
                if let Some(event) = event {
                    let version = store::write(&root, id, Some(prior), &event, || {
                        check_source(&mut g, &source.0)
                    })?;
                    g.skycloak.quill.journal.as_mut().ok_or(stale)?[i].apply(version, event)?;
                } else {
                    store::forget(&root, id, prior)?;
                    g.skycloak.quill.journal.as_mut().ok_or(stale)?.remove(i);
                }
                // A withdrawn or revised personal forecast can no longer size the original side.
                if !matches!(edit, Edit::Review) {
                    g.skycloak.quill.daily.ignore(&source.0, source.1);
                }
            }
        }
        broadcast_workspace_update(&mut g, None);
        Ok(())
    }
}
