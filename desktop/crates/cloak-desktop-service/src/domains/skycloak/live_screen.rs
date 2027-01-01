//! Live Screen belongs to one local microphone and one foreground window.
//! Keep the native window on the observer thread. No Accessibility call holds the service lock.

use super::{
    DesktopService, ServiceError, ServiceInner, SkycloakMode, blocked, broadcast_workspace_update,
    local_only,
};
use crate::domains::voice::{DictationSession, VoiceInput, VoiceRevision};
use cloak_core::skycloak::live_screen::{Buttons, Direction};
use cloak_core::voice::dictation::DictationDraft;
use std::time::Instant;
use tokio::sync::watch;
use uuid::Uuid;

const SWITCH: &str = "Switch to the window you want to control, then name a button.";
const STOPPED: &str = "Live Screen stopped.";
const UNSUPPORTED: &str =
    "Live Screen needs on-device voice and window access on macOS 26 or later.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveScreenStatus {
    pub active: bool,
    pub message: &'static str,
    pub presses: u32,
}

pub(super) struct Run {
    id: Uuid,
    policy: u64,
    generation: u64,
    input: watch::Receiver<DictationDraft>,
    queue: Option<(Buttons, VoiceRevision, Instant)>,
    correction: Option<(&'static str, Instant)>,
    first_phrase: u64,
    pressing: bool,
    message: &'static str,
    presses: u32,
}

#[derive(Default)]
pub(super) enum LiveScreen {
    #[default]
    Idle,
    Active(Box<Run>),
    Finishing(Uuid, u32),
    Finished(&'static str, u32),
}

impl LiveScreen {
    pub(super) fn running(&self) -> bool {
        matches!(self, Self::Active(_))
    }

    pub(super) fn status(&self) -> Option<LiveScreenStatus> {
        let (message, presses) = match self {
            Self::Idle => return None,
            Self::Finishing(_, n) => ("Stopped. A press was already sent. Check the window.", *n),
            Self::Finished(note, n) => (*note, *n),
            Self::Active(run) => (run.message, run.presses),
        };
        Some(LiveScreenStatus {
            active: self.running(),
            message,
            presses,
        })
    }

    pub(super) fn finishing(&self) -> Option<Uuid> {
        match self {
            Self::Finishing(id, _) => Some(*id),
            _ => None,
        }
    }

    pub(super) fn stop(&mut self, note: &'static str) {
        if let Self::Active(run) = self {
            let failed = run
                .input
                .borrow()
                .result
                .as_ref()
                .is_some_and(Result::is_err);
            *self = if run.pressing {
                Self::Finishing(run.id, run.presses)
            } else if failed {
                Self::Finished(
                    "Voice stopped. Check microphone access and try again.",
                    run.presses,
                )
            } else {
                Self::Finished(note, run.presses)
            };
        }
    }
}

fn eligible(g: &ServiceInner) -> Result<(), &'static str> {
    if g.meta.locked {
        return Err("Unlock Cloak before starting Live Screen.");
    }
    if !local_only(g) {
        return Err("Choose Local only or start an Offline Session in Settings first.");
    }
    if !g.skycloak.controller.admission_open()
        || g.skycloak
            .controller
            .held_inputs()
            .has_unresolved_releases()
    {
        return Err("Resume Guide in Quill before using Live Screen.");
    }
    Ok(())
}

fn available(g: &ServiceInner) -> Result<(), &'static str> {
    eligible(g)?;
    if g.skycloak.screen.finishing().is_some() {
        return Err("Waiting for the last press to finish.");
    }
    if g.skycloak.screen.running() || g.skycloak.controller.active_lease().is_some() {
        return Err("Stop the current window session first.");
    }
    Ok(())
}

fn current(g: &ServiceInner, id: Uuid) -> bool {
    matches!(&g.skycloak.screen, LiveScreen::Active(run)
        if run.id == id && run.policy == g.meta.policy_epoch
            && run.generation == g.meta.service_generation
            && run.input.borrow().result.is_none() && eligible(g).is_ok())
}

fn end(g: &mut ServiceInner, id: Uuid, note: &'static str) {
    let LiveScreen::Active(run) = &g.skycloak.screen else {
        return;
    };
    if run.id != id {
        return;
    }
    g.skycloak.screen.stop(note);
    let _ = g.skycloak.controller.set_mode(SkycloakMode::Guide, None);
    broadcast_workspace_update(g, None);
}

/// Held by the voice bar. Closing that bar immediately retires this run and its lease.
pub struct ScreenVoice {
    service: DesktopService,
    id: Uuid,
}

impl Drop for ScreenVoice {
    fn drop(&mut self) {
        let mut g = self.service.inner.lock().expect("service lock");
        end(&mut g, self.id, STOPPED);
    }
}

impl ScreenVoice {
    pub fn message(&self) -> &'static str {
        let g = self.service.inner.lock().expect("service lock");
        match &g.skycloak.screen {
            LiveScreen::Active(run) if run.id == self.id => run.message,
            _ => STOPPED,
        }
    }

    /// Consume only this session's microphone. No command is routed through a chat draft.
    pub fn listen(&self, mic: &mut DictationSession) -> bool {
        {
            let g = self.service.inner.lock().expect("service lock");
            if !current(&g, self.id)
                || !matches!(&g.skycloak.screen, LiveScreen::Active(run)
                    if mic.voice_input(&self.service).is_some_and(|rx| run.input.same_channel(rx)))
            {
                return false;
            }
        }
        let words = match mic.next_voice_input() {
            Ok(Some(VoiceInput::Question(text))) if text.chars().count() <= 1024 => Some(text),
            Ok(Some(VoiceInput::Hearing(_))) => None,
            Ok(None) => return true,
            _ => return false,
        };
        let revision = mic.voice_revision();
        let mut g = self.service.inner.lock().expect("service lock");
        if !current(&g, self.id) {
            return false;
        }
        let attached = g.skycloak.controller.active_lease().is_some();
        let LiveScreen::Active(run) = &mut g.skycloak.screen else {
            return false;
        };
        // Every partial withdraws the rest of the old direction. Only a settled
        // utterance spoken in the selected window can supply replacement actions.
        run.queue = None;
        let direction = words.map(|words| {
            let previous = run
                .correction
                .take()
                .filter(|(_, at)| at.elapsed() < std::time::Duration::from_secs(10));
            Direction::corrected(&words, previous.map(|(kind, _)| kind))
        });
        let message = match (direction, revision) {
            // A later word can supersede a press, never a final Stop.
            (Some(Direction::Stop), _) => {
                end(&mut g, self.id, STOPPED);
                return false;
            }
            _ if !attached => SWITCH,
            (_, Some(rev)) if rev.phrase <= run.first_phrase => {
                "Name the button again in this window."
            }
            (None, _) | (_, None) => "Listening…",
            (Some(Direction::Cancel), _) => "Cancelled. Name another button or say “Stop”.",
            (Some(Direction::Clarify), _) => "Say “Click” and the full button name.",
            (Some(Direction::Press(buttons)), Some(revision)) => {
                let now = Instant::now();
                run.correction = buttons.single_category().map(|kind| (kind, now));
                run.queue = Some((buttons, revision, now));
                "Looking for the button…"
            }
        };
        if run.message != message {
            run.message = message;
            broadcast_workspace_update(&mut g, None);
        }
        true
    }
}

impl DesktopService {
    pub fn live_screen_availability(&self) -> Result<(), &'static str> {
        if !self.platform_capabilities().supports_live_screen()
            || !self.local_conversation_available()
        {
            return Err(UNSUPPORTED);
        }
        let g = self.inner.lock().expect("service lock");
        available(&g)
    }

    pub fn check_live_screen_access(&self) -> Result<(), &'static str> {
        self.live_screen_availability()?;
        #[cfg(target_os = "macos")]
        return cloak_platform::macos_live_screen::check_access();
        #[cfg(not(target_os = "macos"))]
        Err(UNSUPPORTED)
    }

    pub fn guide_screen_by_voice(
        &self,
        mic: &DictationSession,
    ) -> Result<ScreenVoice, ServiceError> {
        self.live_screen_availability().map_err(blocked)?;
        let input = mic
            .voice_input(self)
            .cloned()
            .ok_or_else(|| blocked("Start voice in this window first."))?;
        let id = Uuid::new_v4();
        {
            let mut g = self.inner.lock().expect("service lock");
            available(&g).map_err(blocked)?;
            g.skycloak.screen = LiveScreen::Active(Box::new(Run {
                id,
                policy: g.meta.policy_epoch,
                generation: g.meta.service_generation,
                input,
                queue: None,
                correction: None,
                first_phrase: 0,
                pressing: false,
                message: SWITCH,
                presses: 0,
            }));
            broadcast_workspace_update(&mut g, None);
        }
        let owner = ScreenVoice {
            service: self.clone(),
            id,
        };
        let service = self.clone();
        std::thread::Builder::new()
            .name("quill-window".into())
            .spawn(move || {
                let note = observe(&service, id).err().unwrap_or(STOPPED);
                let mut g = service.inner.lock().expect("service lock");
                end(&mut g, id, note);
            })
            .map_err(|_| blocked("Couldn’t start Live Screen. Try again."))?;
        Ok(owner)
    }

    pub fn stop_live_screen(&self) {
        let mut g = self.inner.lock().expect("service lock");
        if let LiveScreen::Active(run) = &g.skycloak.screen {
            let id = run.id;
            end(&mut g, id, STOPPED);
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn observe(_: &DesktopService, _: Uuid) -> Result<(), &'static str> {
    Err(UNSUPPORTED)
}

#[cfg(target_os = "macos")]
use native::observe;

#[cfg(target_os = "macos")]
mod native {
    use super::*;
    use chrono::Utc;
    use cloak_core::skycloak::{
        LiveTargetProbe, TargetLease, WindowBounds, controller::is_protected_surface,
        live_screen::Match,
    };
    use cloak_platform::macos_live_screen::{Bounds, Window};
    use std::time::Duration;

    const LISTEN: &str = "Listening. Say “Click” and the name of a button.";
    const REVIEW: &str = "The window changed. Check it before trying again.";
    const LIMIT: Duration = Duration::from_secs(300);
    const EXPIRED: &str = "The five-minute session ended. Start again to continue.";

    fn rect(b: Bounds) -> WindowBounds {
        WindowBounds {
            x: b.x,
            y: b.y,
            width: b.width,
            height: b.height,
        }
    }

    fn run(g: &mut ServiceInner, id: Uuid) -> Result<&mut Run, &'static str> {
        if current(g, id)
            && let LiveScreen::Active(run) = &mut g.skycloak.screen
        {
            return Ok(run);
        }
        Err(STOPPED)
    }

    fn attach(service: &DesktopService, id: Uuid, start: Instant) -> Result<Window, &'static str> {
        loop {
            if start.elapsed() > Duration::from_secs(30) {
                return Err("No window selected. Start again and switch to the app you want.");
            }
            let ready = {
                let mut g = service.inner.lock().expect("service lock");
                let active = run(&mut g, id)?;
                active.input.borrow().input_level.is_some()
            };
            if ready && let Some(window) = Window::front()? {
                let target = format!("{} {}", window.app, window.title).to_lowercase();
                if is_protected_surface(&window.app, &window.title)
                    || [
                        "cloak",
                        "1password",
                        "bitwarden",
                        "keepass",
                        "keychain",
                        "passkey",
                        "lastpass",
                        "dashlane",
                        "proton pass",
                        "authy",
                        "wallet",
                        "private funds",
                        "seed phrase",
                        "recovery phrase",
                        "password",
                        "securityagent",
                        "system settings",
                        "sign in",
                    ]
                    .iter()
                    .any(|m| target.contains(m))
                {
                    return Err("Use this window yourself. Live Screen stopped.");
                }
                window.current()?;
                let mut g = service.inner.lock().expect("service lock");
                let active = run(&mut g, id)?;
                active.message = LISTEN;
                active.first_phrase = {
                    let input = active.input.borrow();
                    // Speech already underway belongs to the previous window, including
                    // audio heard before the first partial arrived.
                    let underway = input
                        .speech_pending
                        .is_some_and(|at| at.elapsed() < Duration::from_millis(1250));
                    input.revision.phrase
                        + u64::from(underway && (input.text.is_empty() || input.has_final()))
                };
                let now = Utc::now();
                let resource_key = format!("window-{}-{id}", window.pid);
                let approval_digest = cloak_core::jcs::sha256_prefixed_jcs(&(
                    PRINCIPAL,
                    &resource_key,
                    &window.app,
                    active.policy,
                    active.generation,
                ))
                .map_err(|_| REVIEW)?;
                let lease = TargetLease {
                    lease_id: id.to_string(),
                    app_id: window.app.clone(),
                    resource_key,
                    policy_epoch: active.policy,
                    approval_digest,
                    granted_at: now,
                    expires_at: now
                        + chrono::Duration::from_std(LIMIT.saturating_sub(start.elapsed()))
                            .map_err(|_| EXPIRED)?,
                };
                g.skycloak
                    .controller
                    .set_mode(SkycloakMode::Act, Some(lease))
                    .map_err(|_| REVIEW)?;
                broadcast_workspace_update(&mut g, None);
                return Ok(window);
            }
            std::thread::sleep(Duration::from_millis(120));
        }
    }

    /// Read the same microphone feed the bar owns, including the interval between
    /// speech onset and the next transcript. Never execute an older queued step.
    fn pending(active: &mut Run) -> Option<VoiceRevision> {
        let (_, revision, accepted) = active.queue.as_ref()?;
        let input = active.input.borrow();
        if input.revision != *revision
            || !input.text.is_empty()
            || input.speech_pending.is_some()
            || input.result.is_some()
        {
            active.message = "Listening…";
        } else if accepted.elapsed() >= Duration::from_secs(30) {
            active.message = "Button not found. Say the full name to try again.";
        } else {
            return Some(*revision);
        }
        active.queue = None;
        None
    }

    const PRINCIPAL: &str = "quill-screen";

    fn press(
        service: &DesktopService,
        id: Uuid,
        revision: VoiceRevision,
        start: Instant,
        window: &Window,
        observed: Bounds,
        button: cloak_platform::macos_live_screen::Button,
    ) -> Result<(), &'static str> {
        let observed_at = start.elapsed().as_millis() as u64;
        let Some(target) = window.verify(&button)? else {
            return Ok(());
        };
        let (mut probe, state) = {
            let mut g = service.inner.lock().expect("service lock");
            let active = run(&mut g, id)?;
            if pending(active) != Some(revision) {
                return Ok(());
            }
            let control = format!("button-{id}-{}", active.presses);
            let c = &mut g.skycloak.controller;
            let lease = c.active_lease().ok_or(STOPPED)?;
            let probe = LiveTargetProbe {
                resource_key: lease.resource_key.clone(),
                app_id: window.app.clone(),
                target_pid: window.pid,
                resource_epoch: lease.policy_epoch,
                bounds: rect(observed),
                occlusion_clear: true,
                now_mono_ms: observed_at,
                semantic_generation: c.semantic_generation(),
            };
            // The bounded store needs a handle and geometry, never a transcript or button name.
            let controls = vec![(
                control,
                "button".into(),
                String::new(),
                rect(target),
                true,
                false,
            )];
            let state = c.record_observation(PRINCIPAL, &probe, 1500, controls);
            (probe, state)
        };
        probe.bounds = rect(window.current()?);
        // A control can be relabeled or moved while recording the observation.
        // A busy service drops this sample and the next pass reads the window anew.
        if window.verify(&button)? != Some(target) {
            return Ok(());
        }
        let mut sent = None;
        let result = button.press(|| {
            let Ok(mut g) = service.inner.try_lock() else {
                return Ok(false);
            };
            let active = run(&mut g, id)?;
            if start.elapsed() >= LIMIT {
                return Err(EXPIRED);
            }
            if pending(active) != Some(revision) {
                return Ok(false);
            }
            let key = format!("{id}-{}", active.presses);
            probe.now_mono_ms = start.elapsed().as_millis() as u64;
            let permit = g
                .skycloak
                .controller
                .prepare_press(
                    PRINCIPAL,
                    &key,
                    &state.state_id,
                    &probe,
                    &state.semantic_elements[0].handle_id,
                )
                .map_err(|_| REVIEW)?;
            // This is the handoff point shared with Stop and corrections. A stop that
            // wins the service lock first retires the run. Otherwise show the outstanding press.
            if let LiveScreen::Active(active) = &mut g.skycloak.screen {
                active.pressing = true;
            }
            sent = Some(permit);
            Ok(true)
        });
        let Some(permit) = sent else { return result };
        let mut g = service.inner.lock().expect("service lock");
        let receipt = g.skycloak.controller.finish_press(permit, result);
        if let LiveScreen::Finishing(retired, count) = g.skycloak.screen
            && retired == id
        {
            g.skycloak.screen = match result {
                Ok(()) if receipt.is_ok() => LiveScreen::Finished(STOPPED, count + 1),
                _ => LiveScreen::Finished(REVIEW, count),
            };
            broadcast_workspace_update(&mut g, None);
            return Err(STOPPED);
        }
        let LiveScreen::Active(active) = &mut g.skycloak.screen else {
            return Err(STOPPED);
        };
        if active.id != id {
            return Err(STOPPED);
        }
        active.pressing = false;
        result?;
        receipt.map_err(|_| REVIEW)?;
        active.presses += 1;
        if pending(active) == Some(revision)
            && let Some((buttons, _, accepted)) = &mut active.queue
        {
            if buttons.advance() {
                *accepted = Instant::now();
                active.message = "Watching for the next button…";
            } else {
                active.queue = None;
                active.message = "Button pressed. Name another button or say “Stop”.";
            }
        }
        broadcast_workspace_update(&mut g, None);
        Ok(())
    }

    pub(super) fn observe(service: &DesktopService, id: Uuid) -> Result<(), &'static str> {
        let start = Instant::now();
        let window = attach(service, id, start)?;
        while start.elapsed() < LIMIT {
            let direction = {
                let mut g = service.inner.lock().expect("service lock");
                let active = run(&mut g, id)?;
                let prior = active.message;
                let direction = pending(active);
                if prior != active.message {
                    broadcast_workspace_update(&mut g, None);
                }
                direction
            };
            let bounds = window.current()?;
            let mut buttons =
                window.buttons(|| current(&service.inner.lock().expect("service lock"), id))?;
            if let Some(revision) = direction {
                let found = {
                    let mut g = service.inner.lock().expect("service lock");
                    let active = run(&mut g, id)?;
                    if pending(active) != Some(revision) {
                        continue;
                    }
                    let Some((steps, _, _)) = &active.queue else {
                        continue;
                    };
                    steps.locate(buttons.iter().map(|b| (b.name.as_str(), b.enabled)))
                };
                match found {
                    Match::Waiting => {}
                    Match::Ambiguous => {
                        return Err("More than one button has that name. Choose it yourself.");
                    }
                    Match::Manual => {
                        return Err("Finish this action yourself. Live Screen stopped.");
                    }
                    Match::Found(index) => {
                        press(
                            service,
                            id,
                            revision,
                            start,
                            &window,
                            bounds,
                            buttons.swap_remove(index),
                        )?;
                    }
                }
            }
            let cadence = if direction.is_some() { 180 } else { 420 };
            std::thread::sleep(Duration::from_millis(cadence));
        }
        Err(EXPIRED)
    }
}
