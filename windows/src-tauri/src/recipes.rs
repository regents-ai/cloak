use super::{
    ActivityEntryDto, CloakConfig, CloakRuntime, DEFAULT_NEAR_MODEL, DoorRoute, NearSidecarClient,
    NearSignatureDto, PrivacyShield, RedactionMap, extract_assistant_text, note_failure, noted,
    pins, session_log,
};
use chrono::Utc;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{Arc, Mutex},
};
use tauri::{AppHandle, Manager, State};
use tokio::sync::watch;
use uuid::Uuid;

const UNPREPARED: &str = "Cloak couldn't prepare this brief. Try again.";
const SHELF_UNREADABLE: &str =
    "Cloak couldn't read your saved recipes. Restart Cloak, then try again.";
const UNSAVED: &str = "Cloak couldn't save this recipe. Try again.";

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    pub title: String,
    pub phrases: Vec<String>,
}

impl Recipe {
    fn validated(self) -> Result<Self, String> {
        let valid = |s: &str, max| {
            !s.trim().is_empty() && s.chars().count() <= max && !s.chars().any(char::is_control)
        };
        if !valid(&self.title, 80)
            || !(1..=12).contains(&self.phrases.len())
            || !self.phrases.iter().all(|s| valid(s, 100))
        {
            return Err("Use a title and 1–12 short search phrases.".into());
        }
        Ok(Self {
            title: self.title.trim().to_string(),
            phrases: self
                .phrases
                .into_iter()
                .map(|s| s.trim().to_string())
                .collect(),
        })
    }
}

pub struct WorkspaceRuns {
    generation: Mutex<watch::Sender<bool>>,
    review: Mutex<Option<BriefReview>>,
}

impl Default for WorkspaceRuns {
    fn default() -> Self {
        Self {
            generation: Mutex::new(watch::channel(false).0),
            review: Mutex::new(None),
        }
    }
}

impl WorkspaceRuns {
    pub fn subscribe(&self) -> Result<watch::Receiver<bool>, String> {
        Ok(self
            .generation
            .lock()
            .map_err(|_| "Workspace unavailable.")?
            .subscribe())
    }
    pub fn invalidate(&self) {
        let mut current = self.generation.lock().unwrap_or_else(|e| e.into_inner());
        current.send_replace(true);
        *current = watch::channel(false).0;
        self.review.lock().unwrap_or_else(|e| e.into_inner()).take();
    }
}

struct BriefReview {
    id: Uuid,
    brief: String,
    config: CloakConfig,
    model: String,
    wire: Vec<u8>,
    aliases: RedactionMap,
    masked_count: usize,
    revoked: watch::Receiver<bool>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    id: Uuid,
    message: String,
    model: String,
    tor: bool,
    require_signature: bool,
}

fn cloud_route(config: &CloakConfig) -> Result<(), String> {
    if !config.security_profile().allows_near() {
        return Err(format!(
            "{} blocks cloud recipe drafting through NEAR.",
            config.security_profile().title()
        ));
    }
    if config.default_route != cloak_core::DoorRoute::Near {
        return Err("Select NEAR as the default route to draft a recipe.".into());
    }
    if config.door_paused {
        return Err("Resume Cloak before sending a brief.".into());
    }
    Ok(())
}

#[tauri::command]
pub fn recipe_review(
    runtime: State<'_, Arc<CloakRuntime>>,
    brief: String,
) -> Result<Preview, String> {
    let revoked = runtime.workspace_runs.subscribe()?;
    let cfg = runtime.door_state.config();
    cloud_route(&cfg)?;
    let brief = brief.trim();
    if brief.is_empty() || brief.chars().count() > 2000 {
        return Err("Describe the recipe in 1–2,000 characters.".into());
    }
    let model = cfg
        .chat_models
        .get(&cloak_core::DoorRoute::Near)
        .map_or(DEFAULT_NEAR_MODEL, String::as_str)
        .to_owned();
    let instruction = format!(
        "Draft a local renewal-review recipe for this brief.\n{brief}\n\nReturn one JSON object containing exactly \"title\" (a short name) and \"phrases\" (1–12 literal search phrases for relevant clauses). Supply no executable code, file paths, URLs, or other fields."
    );
    let body = serde_json::to_vec(
        &json!({"model":model,"messages":[{"role":"user","content":instruction}],"stream":false}),
    )
    .map_err(noted("recipes", UNPREPARED))?;
    let mut aliases = RedactionMap::new();
    let protected =
        PrivacyShield::protect_request_json(&body, &mut aliases, &cfg.privacy_shield_policy())
            .map_err(|e| e.to_string())?;
    let wire = protected.data;
    let value: Value = serde_json::from_slice(&wire).map_err(noted("recipes", UNPREPARED))?;
    let id = Uuid::new_v4();
    let preview = Preview {
        id,
        model: model.clone(),
        message: value["messages"][0]["content"]
            .as_str()
            .ok_or(UNPREPARED)?
            .into(),
        tor: cfg.firewall_snapshot.near_tor,
        require_signature: cfg.firewall_snapshot.near_require_signature,
    };
    let mut slot = runtime
        .workspace_runs
        .review
        .lock()
        .map_err(|_| "Workspace unavailable.")?;
    if *revoked.borrow() {
        return Err("Settings changed. Review the brief again.".into());
    }
    *slot = Some(BriefReview {
        id,
        brief: brief.to_owned(),
        config: cfg,
        model,
        wire,
        aliases,
        masked_count: protected.masked_count,
        revoked,
    });
    Ok(preview)
}

#[tauri::command]
pub async fn recipe_send(
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
    id: Uuid,
    brief: String,
) -> Result<Recipe, String> {
    let mut review = {
        let mut slot = runtime
            .workspace_runs
            .review
            .lock()
            .map_err(|_| "Workspace unavailable.")?;
        if slot.as_ref().map(|r| r.id) != Some(id) {
            return Err("Review the current brief first.".into());
        }
        slot.take().ok_or("Review the brief first.")?
    };
    let cfg = runtime.door_state.config();
    cloud_route(&cfg)?;
    if review.brief != brief.trim() || review.config != cfg || *review.revoked.borrow() {
        return Err("The brief or settings changed. Review again.".into());
    }
    let key = runtime
        .credentials
        .lock()
        .map_err(|_| "Credentials unavailable.")?
        .near_api_key()
        .ok_or(cloak_door::NEAR_KEY_WORDS)?
        .to_owned();
    #[cfg(windows)]
    let near_bin = "cloak-near.exe";
    #[cfg(not(windows))]
    let near_bin = "cloak-near";

    let candidate = app
        .path()
        .resource_dir()
        .ok()
        .map(|dir| dir.join("binaries").join(near_bin))
        .filter(|p| p.is_file())
        .or_else(cloak_door::locate_near_sidecar);
    let helper = pins::checked(pins::NEAR, candidate)
        .await
        .map_err(|(reason, detail)| {
            session_log::note("recipes", detail);
            reason.to_string()
        })?;
    let tor = if cfg.firewall_snapshot.near_tor {
        Some(
            runtime
                .active_tor_socks()
                .ok_or("Start Tor before sending this brief.")?,
        )
    } else {
        None
    };
    let client = NearSidecarClient::new(helper).with_tor_socks_override(tor);
    let result = tokio::select! {
        biased;
        _ = review.revoked.changed() => return Err("Settings changed. The request stopped.".into()),
        r = client.ask(&review.model, &key, &review.wire, tor.is_some(), cfg.proof_freshness.seconds(), false, cfg.firewall_snapshot.near_require_signature) => r.map_err(|e| {
            note_failure("near", &e.failure);
            e.failure.message
        })?
    };
    if *review.revoked.borrow() || runtime.door_state.config() != cfg {
        return Err("Settings changed while drafting.".into());
    }
    runtime.record_ui_activity(ActivityEntryDto {
        id: id.to_string(),
        timestamp: Utc::now().to_rfc3339(),
        app_name: "Recipe drafting".into(),
        route: DoorRoute::Near,
        model: review.model,
        status: "allowed".into(),
        secrets_blocked: 0,
        entities_masked: review.masked_count as u32,
        secret_kinds: Vec::new(),
        cost_micro_usd: 0,
        summary: "Sent the reviewed recipe brief to NEAR.".into(),
        destination_host: DoorRoute::Near.destination_host().into(),
        privacy_mode: result.proof.summary(),
        signature_status: Some(NearSignatureDto::from(result.signature).title().to_string()),
        redacted_wire_preview: "One reviewed message. No Library sources attached.".into(),
    });
    let (reply, _) = PrivacyShield::restore_completion_json(&result.reply_bytes, &review.aliases);
    let answer = extract_assistant_text(&reply).ok_or("NEAR returned no draft.")?;
    let mut text = answer.trim();
    if text.starts_with("```")
        && let Some((_, fenced)) = text.split_once('\n')
        && let Some(object) = fenced.strip_suffix("```")
    {
        text = object.trim();
    }
    if text.len() > 12000 {
        return Err("The draft was too large.".into());
    }
    serde_json::from_str::<Recipe>(text)
        .map_err(|_| "NEAR returned an invalid recipe. No recipe was saved.".to_string())?
        .validated()
}

fn shelf(dir: &Path) -> Result<Connection, String> {
    let db = Connection::open(dir.join("recipes.sqlite3"))
        .map_err(noted("recipes", SHELF_UNREADABLE))?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS recipes(name TEXT PRIMARY KEY, document TEXT NOT NULL)",
    )
    .map_err(noted("recipes", SHELF_UNREADABLE))?;
    Ok(db)
}
#[tauri::command]
pub fn recipe_list(runtime: State<'_, Arc<CloakRuntime>>) -> Result<Vec<Recipe>, String> {
    list_all(&runtime.data_dir)
}

pub fn list_all(dir: &Path) -> Result<Vec<Recipe>, String> {
    let db = shelf(dir)?;
    let mut rows = db
        .prepare("SELECT document FROM recipes ORDER BY name")
        .map_err(noted("recipes", SHELF_UNREADABLE))?;
    rows.query_map([], |row| row.get::<_, String>(0))
        .map_err(noted("recipes", SHELF_UNREADABLE))?
        .map(|r| {
            serde_json::from_str(&r.map_err(noted("recipes", SHELF_UNREADABLE))?)
                .map_err(noted("recipes", SHELF_UNREADABLE))
        })
        .collect()
}

pub fn merge_if_absent(dir: &Path, recipe: Recipe) -> Result<bool, String> {
    let recipe = recipe.validated()?;
    let name = recipe.title.to_lowercase();
    if name == "renewal review" {
        return Ok(false);
    }
    let doc = serde_json::to_string(&recipe).map_err(noted("recipes", UNSAVED))?;
    let db = shelf(dir)?;
    let inserted = db
        .execute(
            "INSERT INTO recipes(name,document) VALUES(?1,?2) ON CONFLICT(name) DO NOTHING",
            params![name, doc],
        )
        .map_err(noted("recipes", UNSAVED))?;
    Ok(inserted > 0)
}
#[tauri::command]
pub fn recipe_save(runtime: State<'_, Arc<CloakRuntime>>, recipe: Recipe) -> Result<(), String> {
    let recipe = recipe.validated()?;
    let name = recipe.title.to_lowercase();
    if name == "renewal review" {
        return Err("Choose a name different from the built-in recipe.".into());
    }
    let doc = serde_json::to_string(&recipe).map_err(noted("recipes", UNSAVED))?;
    let db = shelf(&runtime.data_dir)?;
    db.execute(
        "INSERT INTO recipes(name,document) VALUES(?1,?2) ON CONFLICT(name) DO NOTHING",
        params![name, doc],
    )
    .map_err(noted("recipes", UNSAVED))?;
    if load_recipe(&db, &name)? != recipe {
        return Err("A different recipe already uses that name.".into());
    }
    Ok(())
}
fn load_recipe(db: &Connection, name: &str) -> Result<Recipe, String> {
    let doc: String = db
        .query_row("SELECT document FROM recipes WHERE name=?1", [name], |r| {
            r.get(0)
        })
        .optional()
        .map_err(noted("recipes", SHELF_UNREADABLE))?
        .ok_or("Select a saved recipe.")?;
    serde_json::from_str::<Recipe>(&doc)
        .map_err(noted("recipes", SHELF_UNREADABLE))?
        .validated()
}
pub fn phrases(dir: &Path, name: &str) -> Result<Vec<String>, String> {
    Ok(load_recipe(&shelf(dir)?, &name.to_lowercase())?.phrases)
}
