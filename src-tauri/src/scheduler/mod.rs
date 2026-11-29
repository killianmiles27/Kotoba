//! Scheduled tasks: 5-field cron matching, a 60-second background ticker
//! that materializes due tasks as conversations, and on-demand task runs.
//!
//! The ticker wakes once a minute, evaluates every enabled task against
//! the local wall clock, and turns each due task into a fresh conversation
//! seeded with the task prompt. The run is then announced to the frontend
//! over the `scheduler://task_due` event so the agent loop can execute it.
//!
//! The cron matcher is intentionally small and dependency-free: five
//! whitespace-separated fields (`minute hour day-of-month month
//! day-of-week`) supporting `*`, `*/n`, single numbers, ranges `a-b`,
//! ranges with steps `a-b/n`, and comma lists `a,b,c`. Sunday may be
//! written as either `0` or `7`. As in classic cron, when *both*
//! day-of-month and day-of-week are restricted the task fires when either
//! field matches.

use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use chrono::{DateTime, Datelike, Local, Timelike};
use serde_json::{json, Value};

use crate::storage::{Conversation, CreateConversationInput, Database};
use crate::AppState;
use tauri::Manager;

// ---------------------------------------------------------------------------
// Cron matching
// ---------------------------------------------------------------------------

/// Return `true` when the 5-field cron `expr` matches the supplied wall
/// clock values.
///
/// Field order is `minute hour dom month dow`. `dow` is Sunday-based
/// (`0`/`7` = Sunday, `1` = Monday). Malformed expressions, wrong field
/// counts, and out-of-range values never match and never panic.
pub fn cron_matches_now(expr: &str, minute: u32, hour: u32, dom: u32, month: u32, dow: u32) -> bool {
    let fields: Vec<&str> = expr.split_whitespace().collect();
    if fields.len() != 5 {
        return false;
    }

    let minute_set = match field_set(fields[0], 0, 59, false) {
        Some(set) => set,
        None => return false,
    };
    let hour_set = match field_set(fields[1], 0, 23, false) {
        Some(set) => set,
        None => return false,
    };
    let dom_set = match field_set(fields[2], 1, 31, false) {
        Some(set) => set,
        None => return false,
    };
    let month_set = match field_set(fields[3], 1, 12, false) {
        Some(set) => set,
        None => return false,
    };
    // Day-of-week accepts 7 as an alias for Sunday (`sunday_wrap`).
    let dow_set = match field_set(fields[4], 0, 7, true) {
        Some(set) => set,
        None => return false,
    };

    if !allowed(&minute_set, minute) || !allowed(&hour_set, hour) || !allowed(&month_set, month) {
        return false;
    }

    // `7` and `0` both mean Sunday; normalise the caller's value.
    let dow_value = dow % 7;
    // Vixie cron only applies the day-of-month OR day-of-week rule when both
    // fields are genuinely restricted, and treats a leading `*` (`*`, `*/2`)
    // as unrestricted.
    let dom_restricted = !fields[2].trim().starts_with('*');
    let dow_restricted = !fields[4].trim().starts_with('*');
    let dom_hit = allowed(&dom_set, dom);
    let dow_hit = allowed(&dow_set, dow_value) || (dow_value == 0 && allowed(&dow_set, 7));

    if dom_restricted && dow_restricted {
        dom_hit || dow_hit
    } else {
        dom_hit && dow_hit
    }
}

fn allowed(set: &[bool], value: u32) -> bool {
    set.get(value as usize).copied().unwrap_or(false)
}

/// Expand one cron field into a bitmap of allowed values (`0..=max`).
///
/// Returns `None` for any syntax or range error so a malformed
/// expression simply never fires. When `sunday_wrap` is set, the value
/// `7` also marks `0` (Sunday).
fn field_set(field: &str, min: u32, max: u32, sunday_wrap: bool) -> Option<Vec<bool>> {
    let field = field.trim();
    if field.is_empty() {
        return None;
    }
    let mut set = vec![false; (max + 1) as usize];
    for item in field.split(',') {
        let item = item.trim();
        if item.is_empty() {
            return None;
        }
        let (base, step, has_step) = match item.split_once('/') {
            Some((base, step)) => {
                let step = step.trim().parse::<u32>().ok().filter(|step| *step > 0)?;
                (base.trim(), step, true)
            }
            None => (item, 1, false),
        };
        let (low, high) = if base == "*" {
            (min, max)
        } else if let Some((start, end)) = base.split_once('-') {
            let start = start.trim().parse::<u32>().ok()?;
            let end = end.trim().parse::<u32>().ok()?;
            if start < min || end > max || start > end {
                return None;
            }
            (start, end)
        } else {
            let value = base.parse::<u32>().ok()?;
            if value < min || value > max {
                return None;
            }
            // Vixie cron reads a bare `a/n` as `a-max/n`.
            (value, if has_step { max } else { value })
        };

        let mut value = low;
        while value <= high {
            set[value as usize] = true;
            if sunday_wrap && value == 0 {
                set[7] = true;
            }
            value += step;
        }
    }
    Some(set)
}

// ---------------------------------------------------------------------------
// Background ticker
// ---------------------------------------------------------------------------

/// Spawn a Tokio background task that wakes every 60s, materializes every
/// due scheduled task, and emits `scheduler://task_due` for each one.
///
/// The app handle is injected separately (see [`register_app_handle`] and
/// [`spawn_background_ticker_with_app`]) so this signature stays stable;
/// without a registered handle due tasks are still materialized in the
/// database and logged, they just are not announced to the UI.
///
/// The production call site (`lib::run`) spawns this only from the Tauri
/// `setup` hook, after registration, because the first `interval.tick()`
/// fires immediately: spawning before registration would materialize a
/// due task whose `scheduler://task_due` event and headless run are then
/// silently dropped. [`spawn_background_ticker_with_app`] (register +
/// spawn) is therefore the preferred entry point at call sites.
pub fn spawn_background_ticker(db: Database) {
    tauri::async_runtime::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(60));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut triggered: HashSet<String> = HashSet::new();
        loop {
            interval.tick().await;
            let runs = run_due_tasks_detailed(&db, Local::now(), &mut triggered);
            if runs.is_empty() {
                tracing::debug!(target: "kotoba::scheduler", "scheduled-task ticker tick");
                continue;
            }
            for run in runs {
                let payload = json!({
                    "task_id": run.task_id,
                    "conversation_id": run.conversation.id,
                    "prompt": run.prompt,
                });
                emit_task_due(payload);
                // Headless agent execution for due tasks (mirrors
                // `commands::run_scheduled_task_now`): run the real
                // streaming/tool loop in the background once an app
                // handle + state are available.
                match registered_app_handle() {
                    Some(app) => {
                        let state: AppState = app.state::<AppState>().inner().clone();
                        let conversation_id = run.conversation.id.clone();
                        let prompt = run.prompt.clone();
                        let task_id = run.task_id.clone();
                        tauri::async_runtime::spawn(async move {
                            if let Err(err) = crate::commands::run_chat_turn_headless(
                                app,
                                state,
                                conversation_id,
                                prompt,
                            )
                            .await
                            {
                                tracing::warn!(
                                    target: "kotoba::scheduler",
                                    task_id = %task_id,
                                    error = %err,
                                    "headless scheduled task run failed"
                                );
                            }
                        });
                    }
                    None => tracing::warn!(
                        target: "kotoba::scheduler",
                        task_id = %run.task_id,
                        "scheduled task due but no app handle is registered; skipping headless run"
                    ),
                }
            }
        }
    });
}

/// Register the running app handle before starting the ticker.
///
/// Call this from the Tauri `setup` hook (or use
/// [`spawn_background_ticker_with_app`]) so due tasks can be emitted as
/// `scheduler://task_due` events. The ticker must be spawned only after
/// this returns; see [`spawn_background_ticker`].
pub fn register_app_handle(app: tauri::AppHandle) {
    if let Ok(mut slot) = app_handle_slot().lock() {
        *slot = Some(app);
    }
}

/// Convenience wrapper: register `app` and spawn the ticker in one call.
///
/// This is the startup path used by `lib::run` (from `setup`) so the
/// handle is guaranteed to be registered before the ticker's first
/// immediate tick can materialize a due task.
pub fn spawn_background_ticker_with_app(db: Database, app: tauri::AppHandle) {
    register_app_handle(app);
    spawn_background_ticker(db);
}

fn app_handle_slot() -> &'static Mutex<Option<tauri::AppHandle>> {
    static SLOT: OnceLock<Mutex<Option<tauri::AppHandle>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

fn registered_app_handle() -> Option<tauri::AppHandle> {
    app_handle_slot().lock().ok().and_then(|slot| slot.as_ref().cloned())
}

fn emit_task_due(payload: Value) {
    let task_id = payload.get("task_id").and_then(Value::as_str).unwrap_or_default().to_string();
    match registered_app_handle() {
        Some(app) => {
            use tauri::Emitter;
            match app.emit("scheduler://task_due", payload) {
                Ok(()) => tracing::info!(target: "kotoba::scheduler", task_id = %task_id, "scheduled task is due"),
                Err(err) => tracing::warn!(target: "kotoba::scheduler", task_id = %task_id, error = %err, "could not emit scheduler://task_due"),
            }
        }
        None => tracing::warn!(
            target: "kotoba::scheduler",
            task_id = %task_id,
            "scheduled task is due but no app handle is registered (call scheduler::register_app_handle during setup)"
        ),
    }
}

// ---------------------------------------------------------------------------
// Due-task evaluation
// ---------------------------------------------------------------------------

/// One due scheduled task materialized as a conversation, ready for
/// headless agent execution: the created conversation plus the exact
/// prompt text seeded into it. A background runner (e.g. in
/// `commands/mod.rs`) can feed `(conversation.id, prompt)` straight into
/// the headless chat path (`send_chat_message_headless`) to run the real
/// agent without any UI interaction.
#[derive(Debug, Clone)]
pub struct DueTaskRun {
    pub task_id: String,
    pub conversation: Conversation,
    pub prompt: String,
}

/// Materialize every enabled task whose cron matches `now`.
///
/// Each firing creates a conversation seeded with the task prompt, marks
/// `last_run_at`, and returns a `{task_id, conversation_id, prompt}`
/// payload so the caller can notify the frontend. `triggered` holds
/// `task_id@YYYY-MM-DDTHH:MM` keys and prevents double firing within the
/// same minute (the ticker wakes every 60s and may drift slightly).
pub fn run_due_tasks(db: &Database, now: DateTime<Local>, triggered: &mut HashSet<String>) -> Vec<Value> {
    run_due_tasks_detailed(db, now, triggered)
        .into_iter()
        .map(|run| {
            json!({
                "task_id": run.task_id,
                "conversation_id": run.conversation.id,
                "prompt": run.prompt,
            })
        })
        .collect()
}

/// Like [`run_due_tasks`], but returns structured [`DueTaskRun`]s
/// (created `Conversation` + seeded prompt text) instead of JSON payloads,
/// so a headless runner can execute each due task through the real agent.
pub fn run_due_tasks_detailed(
    db: &Database,
    now: DateTime<Local>,
    triggered: &mut HashSet<String>,
) -> Vec<DueTaskRun> {
    let minute_key = now.format("%Y-%m-%dT%H:%M").to_string();
    // Keys look like `task-id@2025-03-10T09:30`; keeping only the current
    // minute keeps the guard set from growing without bound.
    let suffix = format!("@{minute_key}");
    triggered.retain(|key| key.ends_with(&suffix));

    let tasks = match db.list_scheduled_tasks() {
        Ok(tasks) => tasks,
        Err(err) => {
            tracing::warn!(target: "kotoba::scheduler", error = %err, "could not load scheduled tasks");
            return Vec::new();
        }
    };

    let minute = now.minute();
    let hour = now.hour();
    let dom = now.day();
    let month = now.month();
    let dow = now.weekday().num_days_from_sunday();

    let mut runs = Vec::new();
    for task in tasks {
        if !task.enabled || !cron_matches_now(&task.cron_expr, minute, hour, dom, month, dow) {
            continue;
        }
        let key = format!("{}@{}", task.id, minute_key);
        if triggered.contains(&key) {
            continue;
        }
        if ran_in_minute(task.last_run_at.as_deref(), &minute_key) {
            triggered.insert(key);
            continue;
        }
        match run_task_now_with_prompt(db, &task.id) {
            Ok((conversation, prompt)) => {
                triggered.insert(key);
                runs.push(DueTaskRun { task_id: task.id.clone(), conversation, prompt });
            }
            Err(err) => tracing::error!(
                target: "kotoba::scheduler",
                task_id = %task.id,
                error = %err,
                "scheduled task could not be materialized"
            ),
        }
    }
    runs
}

fn ran_in_minute(last_run_at: Option<&str>, minute_key: &str) -> bool {
    let Some(stamp) = last_run_at else { return false };
    match DateTime::parse_from_rfc3339(stamp) {
        Ok(parsed) => parsed.with_timezone(&Local).format("%Y-%m-%dT%H:%M").to_string() == minute_key,
        Err(_) => false,
    }
}

/// Materialize `task_id` as a new conversation: the conversation is
/// titled with the task name and seeded with the task prompt as the
/// first user message. Marks `last_run_at` and returns the conversation.
#[allow(clippy::result_large_err)]
pub fn run_task_now(db: &Database, task_id: &str) -> Result<Conversation, String> {
    Ok(run_task_now_with_prompt(db, task_id)?.0)
}

/// Materialize `task_id` as a new conversation and return it together
/// with the prompt text seeded into it, so callers can run the created
/// conversation through the real agent headlessly (the conversation
/// already contains the prompt as its first user message).
#[allow(clippy::result_large_err)]
pub fn run_task_now_with_prompt(
    db: &Database,
    task_id: &str,
) -> Result<(Conversation, String), String> {
    let task = db
        .get_scheduled_task(task_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("scheduled task not found: {task_id}"))?;
    let conversation = db
        .create_conversation(CreateConversationInput {
            title: Some(task.name.clone()),
            project_id: None,
            model_id: None,
        })
        .map_err(|e| e.to_string())?;
    db.insert_message(&conversation.id, "user", &task.prompt)
        .map_err(|e| e.to_string())?;
    db.mark_scheduled_task_run(task_id)
        .map_err(|e| e.to_string())?;
    Ok((conversation, task.prompt))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::CreateScheduledTaskInput;
    use chrono::TimeZone;

    fn fixed_local(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> DateTime<Local> {
        Local
            .with_ymd_and_hms(year, month, day, hour, minute, 0)
            .earliest()
            .expect("resolvable local time")
    }

    #[test]
    fn wildcard_matches_any_value() {
        assert!(cron_matches_now("* * * * *", 0, 0, 1, 1, 0));
        assert!(cron_matches_now("* * * * *", 59, 23, 31, 12, 6));
    }

    #[test]
    fn single_values_ranges_and_lists() {
        // Weekdays at 08:00 — Monday 2025-03-10 08:00.
        assert!(cron_matches_now("0 8 * * 1-5", 0, 8, 10, 3, 1));
        assert!(!cron_matches_now("0 8 * * 1-5", 0, 8, 10, 3, 0));
        assert!(!cron_matches_now("0 8 * * 1-5", 0, 8, 10, 3, 6));
        assert!(!cron_matches_now("0 8 * * 1-5", 1, 8, 10, 3, 1));

        // Comma list.
        assert!(cron_matches_now("0,30 * * * *", 30, 9, 1, 1, 3));
        assert!(!cron_matches_now("0,30 * * * *", 15, 9, 1, 1, 3));

        // Explicit day-of-month and month.
        assert!(cron_matches_now("15 9 10 3 *", 15, 9, 10, 3, 1));
        assert!(!cron_matches_now("15 9 10 3 *", 15, 9, 11, 3, 1));
    }

    #[test]
    fn steps_and_step_ranges() {
        assert!(cron_matches_now("*/15 * * * *", 0, 12, 1, 1, 3));
        assert!(cron_matches_now("*/15 * * * *", 45, 12, 1, 1, 3));
        assert!(!cron_matches_now("*/15 * * * *", 5, 12, 1, 1, 3));

        // Step inside a range: 0,5,10 of every hour between 09:00 and 17:00.
        assert!(cron_matches_now("0-10/5 9-17 * * *", 10, 17, 1, 1, 3));
        assert!(!cron_matches_now("0-10/5 9-17 * * *", 3, 12, 1, 1, 3));
        // The hour range still gates the whole expression.
        assert!(!cron_matches_now("0-10/5 9-17 * * *", 10, 18, 1, 1, 3));
        assert!(!cron_matches_now("0-10/5 9-17 * * *", 10, 8, 1, 1, 3));

        // Lists may mix literals, ranges, and steps.
        assert!(cron_matches_now("0,15-20/5,45 * * * *", 15, 7, 1, 1, 3));
        assert!(cron_matches_now("0,15-20/5,45 * * * *", 45, 7, 1, 1, 3));
        assert!(!cron_matches_now("0,15-20/5,45 * * * *", 25, 7, 1, 1, 3));

        // Vixie-style bare `a/n` means "a through max, every n": 5,20,35,50.
        assert!(cron_matches_now("5/15 * * * *", 5, 7, 1, 1, 3));
        assert!(cron_matches_now("5/15 * * * *", 50, 7, 1, 1, 3));
        assert!(!cron_matches_now("5/15 * * * *", 10, 7, 1, 1, 3));
        assert!(!cron_matches_now("5/15 * * * *", 0, 7, 1, 1, 3));
    }

    #[test]
    fn sunday_accepts_zero_and_seven() {
        // 2025-03-09 is a Sunday (dow 0).
        assert!(cron_matches_now("0 9 * * 0", 0, 9, 9, 3, 0));
        assert!(cron_matches_now("0 9 * * 7", 0, 9, 9, 3, 0));
        assert!(!cron_matches_now("0 9 * * 6", 0, 9, 9, 3, 0));
    }

    #[test]
    fn day_of_month_or_day_of_week_when_both_restricted() {
        // Classic cron: "1st of the month OR Mondays".
        // 2025-03-01 is a Saturday (dom hit, dow miss).
        assert!(cron_matches_now("0 0 1 * 1", 0, 0, 1, 3, 6));
        // 2025-03-10 is a Monday (dow hit, dom miss).
        assert!(cron_matches_now("0 0 1 * 1", 0, 0, 10, 3, 1));
        // 2025-03-11 is a Tuesday and not the 1st.
        assert!(!cron_matches_now("0 0 1 * 1", 0, 0, 11, 3, 2));
    }

    #[test]
    fn malformed_expressions_never_match() {
        for expr in [
            "",
            "   ",
            "* * * *",
            "* * * * * *",
            "0 8 * * 1-5 extra",
            "60 * * * *",
            "* 24 * * *",
            "0 8 0 * *",
            "*/0 * * * *",
            "0-5/0 * * * *",
            "5-1 * * * *",
            "a b c d e",
            "0 8 * * 1-",
            "0 8 * * ,1",
        ] {
            assert!(!cron_matches_now(expr, 0, 8, 1, 1, 1), "expression should be inert: {expr:?}");
        }
        // Out-of-range wall-clock values do not match either.
        assert!(!cron_matches_now("* * * * *", 60, 8, 1, 1, 1));
    }

    #[test]
    fn run_task_now_creates_conversation_and_marks_run() {
        let db = Database::open_in_memory().expect("in-memory db");
        let task = db
            .create_scheduled_task(CreateScheduledTaskInput {
                name: "Morning AI Research Briefing".to_string(),
                prompt: "Research the top AI news.".to_string(),
                schedule_label: "Every weekday at 8:00 AM".to_string(),
                cron_expr: "0 8 * * 1-5".to_string(),
            })
            .unwrap();
        assert!(task.last_run_at.is_none());

        let conv = run_task_now(&db, &task.id).expect("run task now");
        assert_eq!(conv.title, "Morning AI Research Briefing");

        let messages = db.list_messages(&conv.id).unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].role, "user");
        assert_eq!(messages[0].content, "Research the top AI news.");

        let updated = db.get_scheduled_task(&task.id).unwrap().expect("task still exists");
        assert!(updated.last_run_at.is_some());

        assert!(run_task_now(&db, "missing-id").is_err());
    }

    #[test]
    fn due_task_runs_once_per_minute_then_again_next_hour() {
        let db = Database::open_in_memory().expect("in-memory db");
        let task = db
            .create_scheduled_task(CreateScheduledTaskInput {
                name: "Half-hourly Briefing".to_string(),
                prompt: "Summarise overnight news.".to_string(),
                schedule_label: "Every hour at :30".to_string(),
                cron_expr: "30 * * * *".to_string(),
            })
            .unwrap();

        let mut triggered = HashSet::new();
        let at_nine_thirty = fixed_local(2025, 3, 10, 9, 30);
        let payloads = run_due_tasks(&db, at_nine_thirty, &mut triggered);
        assert_eq!(payloads.len(), 1);
        assert_eq!(payloads[0]["task_id"], task.id);
        assert_eq!(payloads[0]["prompt"], "Summarise overnight news.");
        let conversation_id = payloads[0]["conversation_id"].as_str().expect("conversation id").to_string();
        assert_eq!(db.list_messages(&conversation_id).unwrap().len(), 1);
        assert!(db.get_scheduled_task(&task.id).unwrap().unwrap().last_run_at.is_some());

        // Same minute, same ticker state: the in-memory guard suppresses a second run.
        assert!(run_due_tasks(&db, at_nine_thirty, &mut triggered).is_empty());

        // Next scheduled minute fires again.
        let at_ten_thirty = fixed_local(2025, 3, 10, 10, 30);
        assert_eq!(run_due_tasks(&db, at_ten_thirty, &mut triggered).len(), 1);
    }

    #[test]
    fn detailed_and_with_prompt_apis_expose_headless_payload() {
        let db = Database::open_in_memory().expect("in-memory db");
        let task = db
            .create_scheduled_task(CreateScheduledTaskInput {
                name: "Headless Briefing".to_string(),
                prompt: "Run the morning briefing.".to_string(),
                schedule_label: "Every weekday at 9:00 AM".to_string(),
                cron_expr: "0 9 * * 1-5".to_string(),
            })
            .unwrap();
        let (conversation, prompt) = run_task_now_with_prompt(&db, &task.id).expect("run with prompt");
        assert_eq!(prompt, "Run the morning briefing.");
        assert_eq!(db.list_messages(&conversation.id).unwrap()[0].content, prompt);

        let db2 = Database::open_in_memory().expect("in-memory db");
        let task2 = db2
            .create_scheduled_task(CreateScheduledTaskInput {
                name: "Detailed Briefing".to_string(),
                prompt: "Detailed prompt.".to_string(),
                schedule_label: "Every hour at :30".to_string(),
                cron_expr: "30 * * * *".to_string(),
            })
            .unwrap();
        let mut triggered = HashSet::new();
        let runs = run_due_tasks_detailed(&db2, fixed_local(2025, 3, 10, 9, 30), &mut triggered);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].task_id, task2.id);
        assert_eq!(runs[0].prompt, "Detailed prompt.");
        assert!(!runs[0].conversation.id.is_empty());
    }

    #[test]
    fn ran_in_minute_detects_an_already_fired_task() {
        let fired_at = fixed_local(2025, 3, 10, 9, 30).to_rfc3339();
        assert!(ran_in_minute(Some(&fired_at), "2025-03-10T09:30"));
        assert!(!ran_in_minute(Some(&fired_at), "2025-03-10T09:31"));
        assert!(!ran_in_minute(None, "2025-03-10T09:30"));
        assert!(!ran_in_minute(Some("not-a-timestamp"), "2025-03-10T09:30"));
    }

    #[test]
    fn disabled_and_non_matching_tasks_do_not_run() {
        let db = Database::open_in_memory().expect("in-memory db");
        let task = db
            .create_scheduled_task(CreateScheduledTaskInput {
                name: "Weekday Standup".to_string(),
                prompt: "Draft the standup notes.".to_string(),
                schedule_label: "Every weekday at 9:00 AM".to_string(),
                cron_expr: "0 9 * * 1-5".to_string(),
            })
            .unwrap();

        let monday_nine = fixed_local(2025, 3, 10, 9, 0);
        let mut triggered = HashSet::new();

        // Sunday 09:00 does not match `1-5`.
        let fired = run_due_tasks(&db, fixed_local(2025, 3, 9, 9, 0), &mut triggered);
        assert!(fired.is_empty(), "sunday must not fire a weekday task");

        // Disabled tasks are skipped even when the cron matches.
        db.set_scheduled_task_enabled(&task.id, false).unwrap();
        assert!(run_due_tasks(&db, monday_nine, &mut triggered).is_empty());

        // Re-enabled tasks fire.
        db.set_scheduled_task_enabled(&task.id, true).unwrap();
        assert_eq!(run_due_tasks(&db, monday_nine, &mut triggered).len(), 1);
    }
}
