use super::*;
use crate::providers::DiscoveredModel;

#[test]
fn local_model_upgrade_preserves_conversation_selection_and_enabled_setting() {
    let db = Database::open_in_memory().unwrap();
    let provider = db.upsert_provider(UpsertProviderInput {
        id: None,
        name: "Local AI".into(),
        kind: crate::local_ai::LOCAL_AI_PROVIDER_KIND.into(),
        base_url: None,
        enabled: None,
    }).unwrap();
    let previous = db.add_manual_model(&provider.id, "inkling-2-mini-sq-10", "Inkling").unwrap();
    db.set_model_enabled(&previous.id, false).unwrap();
    let conversation = db.create_conversation(CreateConversationInput {
        title: None,
        project_id: None,
        model_id: Some(previous.id.clone()),
    }).unwrap();
    let model = DiscoveredModel {
        model_id: crate::local_ai::LOCAL_AI_MODEL_ID.into(),
        display_name: "Qwen Compact".into(),
        context_window: Some(32_768),
        capabilities: vec!["tools".into()],
        is_recommended: true,
    };

    for _ in 0..2 {
        assert_eq!(db.upsert_builtin_local_model(&provider.id, &model).unwrap(), previous.id);
    }
    let rows = db.list_models_for_provider(Some(&provider.id)).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].model_id, model.model_id);
    assert_eq!(rows[0].context_window, model.context_window);
    assert!(!rows[0].enabled);
    assert_eq!(db.list_conversations().unwrap()[0].model_id, conversation.model_id);
}

#[test]
fn migration_v2_provider_model_crud_and_bulk() {
    let db = Database::open_in_memory().expect("in-memory db");
    // Provider CRUD.
    let provider = db.upsert_provider(UpsertProviderInput {
        id: None,
        name: "Test Provider".to_string(),
        kind: "custom_openai".to_string(),
        base_url: None,
        enabled: Some(true),
    }).expect("upsert provider");
    assert_eq!(db.list_providers().unwrap().len(), 1);
    // Model sync with recommended heuristic (first sync, >10 models → only recommended enabled).
    let mut discovered = Vec::new();
    for i in 0..12 {
        let mid = if i == 0 { "openai/gpt-5".to_string() } else { format!("acme/model-{i}") };
        discovered.push(DiscoveredModel {
            model_id: mid.clone(),
            display_name: mid,
            context_window: None,
            capabilities: vec![],
            is_recommended: i == 0,
        });
    }
    let synced = db.replace_provider_models(&provider.id, &discovered).unwrap();
    assert_eq!(synced.len(), 12);
    assert_eq!(synced.iter().filter(|m| m.enabled).count(), 1);
    // Bulk: none → all → recommended.
    let none = db.bulk_set_models_enabled(&provider.id, "none").unwrap();
    assert!(none.iter().all(|m| !m.enabled));
    let all = db.bulk_set_models_enabled(&provider.id, "all").unwrap();
    assert!(all.iter().all(|m| m.enabled));
    let rec = db.bulk_set_models_enabled(&provider.id, "recommended").unwrap();
    assert_eq!(rec.iter().filter(|m| m.enabled).count(), 1);
    // Toggle + manual model.
    let one = db.set_model_enabled(&rec[0].id, false).unwrap();
    assert!(!one.enabled);
    let manual = db.add_manual_model(&provider.id, "acme/manual", "Manual Model").unwrap();
    assert!(manual.enabled);
    // Delete provider cascades models.
    db.delete_provider(&provider.id).unwrap();
    assert!(db.list_providers().unwrap().is_empty());
    assert!(db.list_models().unwrap().is_empty());
}

#[test]
fn conversation_project_id_distinguishes_missing_null_and_project() {
    let db = Database::open_in_memory().expect("in-memory db");

    // Missing conversation: distinct from a row with a NULL project_id.
    assert_eq!(
        db.conversation_project_id("no-such-conversation").unwrap(),
        ConversationProjectId::ConversationMissing
    );

    // Unprojected conversation.
    let loose = db
        .create_conversation(CreateConversationInput {
            title: Some("Loose chat".to_string()),
            project_id: None,
            model_id: None,
        })
        .unwrap();
    assert_eq!(
        db.conversation_project_id(&loose.id).unwrap(),
        ConversationProjectId::NoProject
    );

    // Projected conversation resolves to exactly that project.
    let project = db
        .create_project(CreateProjectInput {
            name: "Sleep Research".to_string(),
            path: None,
            color: None,
        })
        .unwrap();
    let attached = db
        .create_conversation(CreateConversationInput {
            title: Some("Attached chat".to_string()),
            project_id: Some(project.id.clone()),
            model_id: None,
        })
        .unwrap();
    assert_eq!(
        db.conversation_project_id(&attached.id).unwrap(),
        ConversationProjectId::Project(project.id.clone())
    );

    // Detaching (project delete -> ON DELETE SET NULL) reads back as NULL,
    // not as a missing conversation.
    db.delete_project(&project.id).unwrap();
    assert_eq!(
        db.conversation_project_id(&attached.id).unwrap(),
        ConversationProjectId::NoProject
    );

    // Deleting the conversation flips it to missing again.
    db.delete_conversation(&loose.id).unwrap();
    assert_eq!(
        db.conversation_project_id(&loose.id).unwrap(),
        ConversationProjectId::ConversationMissing
    );
}

#[test]
fn fts5_search_returns_expected_hits() {
    let db = Database::open_in_memory().expect("in-memory db");
    let conv = db.create_conversation(CreateConversationInput { title: Some("Sleep chat".to_string()), project_id: None, model_id: None }).unwrap();
    db.test_insert_message(&conv.id, "sleep research findings about memory").unwrap();
    db.test_insert_message(&conv.id, "unrelated content about lunch").unwrap();
    let hits = db.search_messages("sleep").unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].conversation_id, conv.id);
    assert!(!hits[0].snippet.is_empty());
    assert!(db.search_messages("   ").unwrap().is_empty());
}

#[test]
fn search_messages_treats_punctuation_and_operators_literally() {
    let db = Database::open_in_memory().expect("in-memory db");
    let conv = db.create_conversation(CreateConversationInput { title: Some("Literal chat".to_string()), project_id: None, model_id: None }).unwrap();
    db.test_insert_message(&conv.id, "sleep research findings about memory").unwrap();
    db.test_insert_message(&conv.id, "well-known OR gate, don't panic about C++").unwrap();
    db.test_insert_message(&conv.id, "sleep only here").unwrap();
    // Multi-term queries keep AND semantics: every token must appear.
    let and_hits = db.search_messages("sleep memory").unwrap();
    assert_eq!(and_hits.len(), 1, "only the message with both tokens may match");
    assert!(and_hits[0].snippet.contains("memory") || and_hits[0].snippet.contains("sleep"));
    // Operator words are literal tokens, not FTS5 syntax.
    let or_hits = db.search_messages("OR").unwrap();
    assert_eq!(or_hits.len(), 1, "only the message containing the word OR may match");
    assert!(db.search_messages("sleep OR memory").unwrap().is_empty(), "literal AND of sleep + OR + memory matches no message");
    // Ordinary punctuation stays inside quoted phrases and cannot error.
    assert_eq!(db.search_messages("well-known").unwrap().len(), 1);
    assert_eq!(db.search_messages("don't").unwrap().len(), 1);
    assert_eq!(db.search_messages("C++").unwrap().len(), 1);
    assert_eq!(db.search_messages("sleep!").unwrap().len(), 2);
    assert_eq!(db.search_messages("(sleep)").unwrap().len(), 2);
    // Adversarial / punctuation-only queries must return Ok, never Err.
    for query in ["\"unbalanced", "a*(b)", "!!!", "*", "?", "---", "sleep *", "(sleep", "NEAR(sleep study)"] {
        assert!(db.search_messages(query).is_ok(), "query should not error: {query:?}");
    }
    assert!(db.search_messages("!!!").unwrap().is_empty());
    assert!(db.search_messages("\"").unwrap().is_empty());
}

#[test]
fn artifact_crud_versions_and_comments() {
    let db = Database::open_in_memory().expect("in-memory db");
    let conv = db.create_conversation(CreateConversationInput { title: Some("Doc chat".to_string()), project_id: None, model_id: None }).unwrap();
    // Create + get.
    let artifact = db.create_artifact(Some(conv.id.clone()), None, "doc", "My Report", r#"{"html":"<p>v1</p>"}"#).unwrap();
    assert_eq!(db.get_artifact(&artifact.id).unwrap().unwrap().title, "My Report");
    assert_eq!(db.list_artifact_versions(&artifact.id).unwrap().len(), 1);
    // Update without version bump, then with version bump.
    let updated = db.update_artifact(&artifact.id, Some("Renamed".to_string()), Some(r#"{"html":"<p>v2</p>"}"#.to_string()), false).unwrap();
    assert_eq!(updated.title, "Renamed");
    assert_eq!(db.list_artifact_versions(&artifact.id).unwrap().len(), 1);
    db.update_artifact(&artifact.id, None, Some(r#"{"html":"<p>v3</p>"}"#.to_string()), true).unwrap();
    let versions = db.list_artifact_versions(&artifact.id).unwrap();
    assert_eq!(versions.len(), 2);
    assert_eq!(versions[0].version, 2);
    // Restore first version (newest-first list: versions[1] is v1).
    let v1_id = versions[1].id.clone();
    let restored = db.restore_artifact_version(&artifact.id, &v1_id).unwrap();
    assert!(restored.content_json.contains("v1"));
    assert_eq!(db.list_artifact_versions(&artifact.id).unwrap().len(), 3);
    // Duplicate.
    let dup = db.duplicate_artifact(&artifact.id).unwrap();
    assert!(dup.title.contains("(Copy)"));
    assert_ne!(dup.id, artifact.id);
    // Comments CRUD.
    assert!(db.list_artifact_comments(&artifact.id).unwrap().is_empty());
    let comment = db.add_artifact_comment(&artifact.id, "anchor text", "please clarify", "You").unwrap();
    assert!(!comment.resolved);
    assert_eq!(db.list_artifact_comments(&artifact.id).unwrap().len(), 1);
    let resolved = db.resolve_artifact_comment(&comment.id, true).unwrap();
    assert!(resolved.resolved);
    db.delete_artifact_comment(&comment.id).unwrap();
    assert!(db.list_artifact_comments(&artifact.id).unwrap().is_empty());
    // Delete cascades versions + comments.
    let c2 = db.add_artifact_comment(&artifact.id, "a", "b", "You").unwrap();
    assert!(!c2.id.is_empty());
    db.delete_artifact(&artifact.id).unwrap();
    assert!(db.get_artifact(&artifact.id).unwrap().is_none());
    assert!(db.list_artifact_versions(&artifact.id).unwrap().is_empty());
    assert!(db.list_artifact_comments(&artifact.id).unwrap().is_empty());
}

#[test]
fn legal_hold_blocks_artifact_and_matter_deletion() {
    let db = Database::open_in_memory().expect("in-memory db");
    let project = db
        .create_project(CreateProjectInput {
            name: "Held matter".to_string(),
            path: None,
            color: None,
        })
        .unwrap();
    let artifact = db
        .create_artifact(
            None,
            Some(project.id.clone()),
            "doc",
            "Discovery memo",
            r#"{"html":"<p>hold me</p>"}"#,
        )
        .unwrap();

    let hold = db.hold_artifact(
        &project.id,
        &artifact.id,
        "Litigation hold: Doe v. Kotoba",
    );
    let err = db.delete_artifact(&artifact.id).unwrap_err();
    assert!(err.to_string().contains("legal hold"));
    assert!(db.get_artifact(&artifact.id).unwrap().is_some());
    // Deleting the parent matter is also blocked: it would cascade-delete
    // the held artifact.
    assert!(db.delete_project(&project.id).is_err());

    assert!(db.release_legal_hold(&hold.id));
    db.delete_artifact(&artifact.id).unwrap();
    assert!(db.get_artifact(&artifact.id).unwrap().is_none());

    let matter_hold = db.hold_matter(&project.id, "Regulatory preservation");
    assert!(db.delete_project(&project.id).is_err());
    assert!(db
        .reset_all()
        .unwrap_err()
        .to_string()
        .contains("legal hold"));
    assert!(db.release_legal_hold(&matter_hold.id));
    db.delete_project(&project.id).unwrap();
    assert!(db.list_projects().unwrap().is_empty());
}

#[test]
fn memories_crud() {
    let db = Database::open_in_memory().expect("in-memory db");
    assert!(db.list_memories().unwrap().is_empty());
    let m1 = db.add_memory("Prefers concise APA-style summaries with bulleted takeaways", "preferences").unwrap();
    assert_eq!(m1.content, "Prefers concise APA-style summaries with bulleted takeaways");
    assert_eq!(m1.category, "preferences");
    let m2 = db.add_memory("  Works on Windows desktop with Rust and TypeScript  ", "").unwrap();
    assert_eq!(m2.category, "general");
    assert_eq!(db.list_memories().unwrap().len(), 2);
    let updated = db.update_memory(&m1.id, "Prefers detailed summaries", "preferences").unwrap();
    assert_eq!(updated.content, "Prefers detailed summaries");
    assert!(db.update_memory("missing-id", "x", "general").is_err());
    assert!(db.add_memory("   ", "general").is_err());
    db.delete_memory(&m2.id).unwrap();
    assert_eq!(db.list_memories().unwrap().len(), 1);
}

#[test]
fn mcp_servers_crud() {
    let db = Database::open_in_memory().expect("in-memory db");
    assert!(db.list_mcp_servers().unwrap().is_empty());
    let fs = db.upsert_mcp_server(UpsertMcpServerInput { id: None, name: "Filesystem".to_string(), description: Some("Access local files".to_string()), command: "npx".to_string(), args_json: Some("[\"-y\"]".to_string()), env_json: None, enabled: Some(true) }).unwrap();
    assert_eq!(fs.name, "Filesystem");
    assert!(fs.enabled);
    let ws = db.upsert_mcp_server(UpsertMcpServerInput { id: None, name: "Web Search".to_string(), description: None, command: "node".to_string(), args_json: None, env_json: None, enabled: None }).unwrap();
    assert_eq!(db.list_mcp_servers().unwrap().len(), 2);
    // Toggle off.
    let toggled = db.set_mcp_server_enabled(&fs.id, false).unwrap();
    assert!(!toggled.enabled);
    assert!(db.set_mcp_server_enabled("missing-id", true).is_err());
    // Update via upsert with id.
    let updated = db.upsert_mcp_server(UpsertMcpServerInput { id: Some(fs.id.clone()), name: "Filesystem Updated".to_string(), description: Some("New desc".to_string()), command: "uvx".to_string(), args_json: Some("[]".to_string()), env_json: Some("{}".to_string()), enabled: Some(true) }).unwrap();
    assert_eq!(updated.id, fs.id);
    assert_eq!(updated.name, "Filesystem Updated");
    assert_eq!(updated.command, "uvx");
    assert_eq!(db.list_mcp_servers().unwrap().len(), 2);
    db.delete_mcp_server(&ws.id).unwrap();
    assert_eq!(db.list_mcp_servers().unwrap().len(), 1);
    assert!(db.upsert_mcp_server(UpsertMcpServerInput { id: None, name: "  ".to_string(), description: None, command: "npx".to_string(), args_json: None, env_json: None, enabled: None }).is_err());
}

#[test]
fn scheduled_tasks_crud() {
    let db = Database::open_in_memory().expect("in-memory db");
    assert!(db.list_scheduled_tasks().unwrap().is_empty());
    let task = db.create_scheduled_task(CreateScheduledTaskInput { name: "Morning AI Research Briefing".to_string(), prompt: "Research top AI news.".to_string(), schedule_label: "Every weekday at 8:00 AM".to_string(), cron_expr: "0 8 * * 1-5".to_string() }).unwrap();
    assert_eq!(task.name, "Morning AI Research Briefing");
    assert!(task.enabled);
    assert!(task.last_run_at.is_none());
    assert_eq!(db.list_scheduled_tasks().unwrap().len(), 1);
    assert!(db.get_scheduled_task(&task.id).unwrap().is_some());
    let disabled = db.set_scheduled_task_enabled(&task.id, false).unwrap();
    assert!(!disabled.enabled);
    let marked = db.mark_scheduled_task_run(&task.id).unwrap();
    assert!(marked.last_run_at.is_some());
    assert!(db.mark_scheduled_task_run("missing-id").is_err());
    db.delete_scheduled_task(&task.id).unwrap();
    assert!(db.list_scheduled_tasks().unwrap().is_empty());
    assert!(db.create_scheduled_task(CreateScheduledTaskInput { name: "  ".to_string(), prompt: "x".to_string(), schedule_label: "y".to_string(), cron_expr: "z".to_string() }).is_err());
}

#[test]
fn truncate_messages_from_deletes_target_and_later() {
    let db = Database::open_in_memory().expect("in-memory db");
    let conv = db.create_conversation(CreateConversationInput { title: Some("Truncate chat".to_string()), project_id: None, model_id: None }).unwrap();
    let m1 = db.insert_message(&conv.id, "user", "alpha keepme").unwrap();
    let m2 = db.insert_message(&conv.id, "assistant", "beta keepme").unwrap();
    let m3 = db.insert_message(&conv.id, "user", "gamma deletetoken").unwrap();
    let m4 = db.insert_message(&conv.id, "assistant", "delta deletetoken").unwrap();
    let other = db.create_conversation(CreateConversationInput { title: Some("Other chat".to_string()), project_id: None, model_id: None }).unwrap();
    let other_msg = db.insert_message(&other.id, "user", "other keepme").unwrap();
    // Truncate from the third message: deletes m3 + m4 only.
    let deleted = db.truncate_messages_from(&conv.id, &m3.id).unwrap();
    assert_eq!(deleted, 2);
    let remaining = db.list_messages(&conv.id).unwrap();
    assert_eq!(remaining.len(), 2);
    assert_eq!(remaining[0].id, m1.id);
    assert_eq!(remaining[1].id, m2.id);
    // FTS stays in sync with deletions (trigger-driven).
    assert!(db.search_messages("deletetoken").unwrap().is_empty());
    assert_eq!(db.search_messages("keepme").unwrap().len(), 3);
    // Other conversations are untouched.
    assert_eq!(db.list_messages(&other.id).unwrap().len(), 1);
    // Truncating at the first message clears the conversation.
    let deleted_all = db.truncate_messages_from(&conv.id, &m1.id).unwrap();
    assert_eq!(deleted_all, 2);
    assert!(db.list_messages(&conv.id).unwrap().is_empty());
    // Unknown message / message from another conversation errors.
    assert!(db.truncate_messages_from(&conv.id, "missing-id").is_err());
    assert!(db.truncate_messages_from(&conv.id, &other_msg.id).is_err());
    let _ = m4;
}

#[test]
fn fork_conversation_from_copies_up_to_message() {
    let db = Database::open_in_memory().expect("in-memory db");
    let project = db.create_project(CreateProjectInput { name: "Fork Project".to_string(), path: None, color: None }).unwrap();
    let conv = db.create_conversation(CreateConversationInput { title: Some("Original chat".to_string()), project_id: Some(project.id.clone()), model_id: Some("model-x".to_string()) }).unwrap();
    let m1 = db.insert_message(&conv.id, "user", "first message").unwrap();
    let m2 = db.insert_message(&conv.id, "assistant", "second message").unwrap();
    db.update_message_content(&m2.id, "second message", Some("thinking draft"), Some(r#"[{"name":"search"}]"#)).unwrap();
    let m3 = db.insert_message(&conv.id, "user", "third message").unwrap();
    // Fork up to m2: only the first two messages are copied.
    let fork = db.fork_conversation_from(&conv.id, &m2.id).unwrap();
    assert_ne!(fork.id, conv.id);
    assert_eq!(fork.title, "Fork: Original chat");
    assert_eq!(fork.project_id, Some(project.id.clone()));
    assert_eq!(fork.model_id, Some("model-x".to_string()));
    assert!(!fork.pinned);
    let copied = db.list_messages(&fork.id).unwrap();
    assert_eq!(copied.len(), 2);
    assert_eq!(copied[0].content, "first message");
    assert_eq!(copied[1].content, "second message");
    assert_eq!(copied[0].created_at, m1.created_at);
    assert_eq!(copied[1].created_at, m2.created_at);
    assert_eq!(copied[1].thinking.as_deref(), Some("thinking draft"));
    assert_eq!(copied[1].tool_calls_json.as_deref(), Some(r#"[{"name":"search"}]"#));
    assert!(copied.iter().all(|m| m.id != m1.id && m.id != m2.id && m.id != m3.id));
    assert!(copied.iter().all(|m| m.conversation_id == fork.id));
    // Source conversation is unchanged.
    assert_eq!(db.list_messages(&conv.id).unwrap().len(), 3);
    // Forking a fork must not double the prefix.
    let fork_of_fork = db.fork_conversation_from(&fork.id, &copied[1].id).unwrap();
    assert_eq!(fork_of_fork.title, "Fork: Original chat");
    // Forking up to the last message copies everything.
    let full = db.fork_conversation_from(&conv.id, &m3.id).unwrap();
    assert_eq!(db.list_messages(&full.id).unwrap().len(), 3);
    // Unknown conversation / message errors.
    assert!(db.fork_conversation_from("missing-conv", &m1.id).is_err());
    assert!(db.fork_conversation_from(&conv.id, "missing-id").is_err());
    assert!(db.fork_conversation_from(&fork.id, &m3.id).is_err());
}

#[test]
fn seed_qa_includes_mock_studio_with_3_enabled_models() {
    let db = Database::open_in_memory().expect("in-memory db");
    db.seed_qa().unwrap();
    let providers = db.list_providers().unwrap();
    assert_eq!(providers.len(), 1);
    assert_eq!(providers[0].kind, "mock_studio");
    let models = db.list_models().unwrap();
    assert_eq!(models.len(), 3);
    assert!(models.iter().all(|m| m.enabled));
    let memories = db.list_memories().unwrap();
    assert_eq!(memories.len(), 2);
    assert!(memories.iter().any(|m| m.content == "Prefers concise APA-style summaries with bulleted takeaways"));
    assert!(memories.iter().any(|m| m.content == "Works on Windows desktop with Rust and TypeScript"));
    let mcp = db.list_mcp_servers().unwrap();
    assert_eq!(mcp.len(), 2);
    assert!(mcp.iter().any(|s| s.name == "Filesystem" && s.enabled));
    assert!(mcp.iter().any(|s| s.name == "Web Search" && s.enabled));
    let tasks = db.list_scheduled_tasks().unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].name, "Morning AI Research Briefing");
    assert_eq!(tasks[0].schedule_label, "Every weekday at 8:00 AM");
    assert_eq!(tasks[0].cron_expr, "0 8 * * 1-5");
    db.seed_empty().unwrap();
    assert!(db.list_providers().unwrap().is_empty());
    assert!(db.list_memories().unwrap().is_empty());
    assert!(db.list_mcp_servers().unwrap().is_empty());
    assert!(db.list_scheduled_tasks().unwrap().is_empty());
}

#[test]
fn migration_v6_adds_mount_mode_embedding_and_skills() {
    let db = Database::open_in_memory().expect("in-memory db");
    // Column checks via PRAGMA table_info.
    let project_cols: Vec<String> = {
        let conn = db.lock_conn();
        let mut stmt = conn.prepare("PRAGMA table_info(projects)").expect("projects pragma");
        let rows = stmt.query_map([], |row| row.get::<_, String>(1)).expect("projects pragma query");
        let mut cols = Vec::new();
        for r in rows {
            cols.push(r.expect("projects pragma row"));
        }
        cols
    };
    assert!(project_cols.iter().any(|c| c == "mount_mode"), "projects.mount_mode missing");
    let kc_cols: Vec<String> = {
        let conn = db.lock_conn();
        let mut stmt = conn.prepare("PRAGMA table_info(knowledge_chunks)").expect("knowledge_chunks pragma");
        let rows = stmt.query_map([], |row| row.get::<_, String>(1)).expect("knowledge_chunks pragma query");
        let mut cols = Vec::new();
        for r in rows {
            cols.push(r.expect("knowledge_chunks pragma row"));
        }
        cols
    };
    assert!(kc_cols.iter().any(|c| c == "embedding"), "knowledge_chunks.embedding missing");
    let skill_cols: Vec<String> = {
        let conn = db.lock_conn();
        let mut stmt = conn.prepare("PRAGMA table_info(skills)").expect("skills pragma");
        let rows = stmt.query_map([], |row| row.get::<_, String>(1)).expect("skills pragma query");
        let mut cols = Vec::new();
        for r in rows {
            cols.push(r.expect("skills pragma row"));
        }
        cols
    };
    for expected in ["id", "name", "slug", "description", "instructions", "enabled", "created_at", "updated_at"] {
        assert!(skill_cols.iter().any(|c| c == expected), "skills.{expected} missing");
    }
    // New projects default to read_only and the mode round-trips.
    let project = db.create_project(CreateProjectInput { name: "V6 Project".to_string(), path: None, color: None }).unwrap();
    assert_eq!(project.mount_mode, "read_only");
    let listed = db.list_projects().unwrap();
    assert_eq!(listed.iter().find(|p| p.id == project.id).unwrap().mount_mode, "read_only");
    let updated = db.set_project_mount_mode(&project.id, "read_write").unwrap();
    assert_eq!(updated.mount_mode, "read_write");
    assert!(db.set_project_mount_mode(&project.id, "bogus").is_err());
    assert!(db.set_project_mount_mode("missing-id", "read_only").is_err());
    // Idempotent: re-running migrations is a no-op for schema state.
    db.migrate().expect("migrate idempotent");
    assert_eq!(db.list_projects().unwrap().len(), 1);
    // Skills table is usable after migration.
    assert!(db.list_skills().unwrap().is_empty());
}

#[test]
fn skills_crud_create_list_update_delete() {
    let db = Database::open_in_memory().expect("in-memory db");
    assert!(db.list_skills().unwrap().is_empty());
    let skill = db.create_skill("Researcher", "researcher", "Does research", "Follow the protocol").unwrap();
    assert_eq!(skill.name, "Researcher");
    assert_eq!(skill.slug, "researcher");
    assert_eq!(skill.description, "Does research");
    assert_eq!(skill.instructions, "Follow the protocol");
    assert!(skill.enabled);
    let coder = db.create_skill("Coder", "coder", "Codes", "Write code").unwrap();
    assert_eq!(db.list_skills().unwrap().len(), 2);
    // Partial update: rename + describe + disable, keep slug/instructions.
    let updated = db.update_skill(&skill.id, Some("Researcher Pro".to_string()), None, Some("Updated desc".to_string()), None, Some(false)).unwrap();
    assert_eq!(updated.id, skill.id);
    assert_eq!(updated.name, "Researcher Pro");
    assert_eq!(updated.slug, "researcher");
    assert_eq!(updated.description, "Updated desc");
    assert_eq!(updated.instructions, "Follow the protocol");
    assert!(!updated.enabled);
    // Validation and uniqueness.
    assert!(db.create_skill("", "empty", "", "x").is_err());
    assert!(db.create_skill("Dup", "coder", "", "x").is_err(), "duplicate slug must fail");
    assert!(db.update_skill("missing-id", Some("x".to_string()), None, None, None, None).is_err());
    assert!(db.update_skill(&coder.id, Some("   ".to_string()), None, None, None, None).is_err());
    // Delete.
    db.delete_skill(&skill.id).unwrap();
    assert_eq!(db.list_skills().unwrap().len(), 1);
    db.delete_skill(&coder.id).unwrap();
    assert!(db.list_skills().unwrap().is_empty());
}

#[test]
fn knowledge_remount_dedup_by_source_path() {
    let db = Database::open_in_memory().expect("in-memory db");
    let proj = db.create_project(CreateProjectInput { name: "Remount".to_string(), path: None, color: None }).unwrap();
    let chunks_v1 = vec!["hello world oldcontent".to_string()];
    let f1 = db.add_knowledge_file_with_chunks(&proj.id, "a.txt", Some("/tmp/a.txt".to_string()), "hello world oldcontent", &chunks_v1).unwrap();
    assert_eq!(db.list_knowledge_files(&proj.id).unwrap().len(), 1);
    // Re-ingest the same (project_id, source_path) -> replaces, no duplicate.
    let chunks_v2 = vec!["hello updated newcontent".to_string()];
    let f2 = db.add_knowledge_file_with_chunks(&proj.id, "a.txt", Some("/tmp/a.txt".to_string()), "hello updated newcontent", &chunks_v2).unwrap();
    assert_ne!(f1.id, f2.id);
    let files = db.list_knowledge_files(&proj.id).unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].id, f2.id);
    assert!(db.search_project_knowledge(&proj.id, "newcontent", 10).unwrap().iter().any(|h| h.content.contains("newcontent")));
    assert!(db.search_project_knowledge(&proj.id, "oldcontent", 10).unwrap().is_empty(), "old chunk and FTS row must be removed");
    // A different source_path does not dedup.
    let chunks_b = vec!["other file content".to_string()];
    db.add_knowledge_file_with_chunks(&proj.id, "b.txt", Some("/tmp/b.txt".to_string()), "other file content", &chunks_b).unwrap();
    assert_eq!(db.list_knowledge_files(&proj.id).unwrap().len(), 2);
    // Missing/empty source_path never dedups.
    let c = vec!["ccontent".to_string()];
    db.add_knowledge_file_with_chunks(&proj.id, "c.txt", None, "ccontent", &c).unwrap();
    db.add_knowledge_file_with_chunks(&proj.id, "c.txt", None, "ccontent2", &vec!["ccontent2".to_string()]).unwrap();
    assert_eq!(db.list_knowledge_files(&proj.id).unwrap().len(), 4);
}

#[test]
fn search_project_knowledge_hybrid_combines_fts_and_vectors() {
    let db = Database::open_in_memory().expect("in-memory db");
    let proj = db.create_project(CreateProjectInput { name: "Hybrid".to_string(), path: None, color: None }).unwrap();
    db.add_knowledge_file_with_chunks(&proj.id, "sleep.txt", None, "sleep consolidation improves recall", &vec!["sleep consolidation improves recall".to_string()]).unwrap();
    db.add_knowledge_file_with_chunks(&proj.id, "cook.txt", None, "zxqv unrelated tokenzz cooking", &vec!["zxqv unrelated tokenzz cooking".to_string()]).unwrap();
    let h_sleep = db.search_project_knowledge(&proj.id, "sleep", 10).unwrap();
    assert!(!h_sleep.is_empty());
    let chunk_sleep = h_sleep[0].chunk_id.clone();
    let h_cook = db.search_project_knowledge(&proj.id, "zxqv", 10).unwrap();
    assert!(!h_cook.is_empty());
    let chunk_cook = h_cook[0].chunk_id.clone();
    let encode = |v: &[f32]| -> Vec<u8> { v.iter().flat_map(|x| x.to_le_bytes()).collect() };
    db.save_chunk_embedding(&chunk_sleep, &encode(&[1.0, 0.0])).unwrap();
    db.save_chunk_embedding(&chunk_cook, &encode(&[0.0, 1.0])).unwrap();
    // Text + vector fusion finds the FTS hit.
    let hits = db.search_project_knowledge_hybrid(&proj.id, "sleep", &[1.0, 0.0], 10).unwrap();
    assert!(hits.iter().any(|h| h.chunk_id == chunk_sleep));
    // Vector-only discovery: text matches nothing, cosine finds cook chunk.
    let vec_only = db.search_project_knowledge_hybrid(&proj.id, "nomatchxyzqqq", &[0.0, 1.0], 10).unwrap();
    assert!(vec_only.iter().any(|h| h.chunk_id == chunk_cook));
    assert_eq!(vec_only[0].chunk_id, chunk_cook);
    // Limit respected.
    let limited = db.search_project_knowledge_hybrid(&proj.id, "sleep", &[1.0, 0.0], 1).unwrap();
    assert_eq!(limited.len(), 1);
    // Empty query_vec falls back to text-only.
    let text_only = db.search_project_knowledge_hybrid(&proj.id, "sleep", &[], 10).unwrap();
    assert!(text_only.iter().any(|h| h.chunk_id == chunk_sleep));
    // Empty everything returns empty.
    assert!(db.search_project_knowledge_hybrid(&proj.id, "", &[], 10).unwrap().is_empty());
    assert!(db.search_project_knowledge_hybrid(&proj.id, "sleep", &[1.0, 0.0], 0).unwrap().is_empty());
}

#[test]
fn usage_summary_conversation_and_global() {
    let db = Database::open_in_memory().expect("in-memory db");
    let conv = db.create_conversation(CreateConversationInput { title: Some("Usage".to_string()), project_id: None, model_id: None }).unwrap();
    let conv2 = db.create_conversation(CreateConversationInput { title: Some("Usage2".to_string()), project_id: None, model_id: None }).unwrap();
    db.record_usage(&conv.id, "m1", 100, 50).unwrap();
    db.record_usage(&conv.id, "m1", 200, 100).unwrap();
    db.record_usage(&conv2.id, "m1", 10, 5).unwrap();
    let sum = db.get_conversation_usage_summary(&conv.id).unwrap();
    assert_eq!(sum.total_input_tokens, 300);
    assert_eq!(sum.total_output_tokens, 150);
    assert_eq!(sum.total_calls, 2);
    assert_eq!(sum.estimated_cost_usd, 0.0);
    // Legacy getters mirror the new names.
    let old = db.get_conversation_usage(&conv.id).unwrap();
    assert_eq!(old.total_tokens_in, 300);
    assert_eq!(old.total_tokens_out, 150);
    assert_eq!(old.event_count, 2);
    let global = db.get_global_usage_summary().unwrap();
    assert_eq!(global.total_input_tokens, 310);
    assert_eq!(global.total_output_tokens, 155);
    assert_eq!(global.total_calls, 3);
    assert_eq!(global.estimated_cost_usd, 0.0);
    // Empty conversation sums to zero.
    let conv3 = db.create_conversation(CreateConversationInput { title: Some("Empty".to_string()), project_id: None, model_id: None }).unwrap();
    let empty = db.get_conversation_usage_summary(&conv3.id).unwrap();
    assert_eq!(empty.total_input_tokens, 0);
    assert_eq!(empty.total_calls, 0);
}

#[test]
fn delete_conversation_cleans_up_attachments_and_usage() {
    let db = Database::open_in_memory().expect("in-memory db");
    let conv = db.create_conversation(CreateConversationInput { title: Some("Cleanup".to_string()), project_id: None, model_id: None }).unwrap();
    db.add_attachment(Some(conv.id.clone()), None, "a.txt", "text/plain", None, "hello", None, 5).unwrap();
    db.add_attachment(Some(conv.id.clone()), None, "b.txt", "text/plain", None, "world", None, 5).unwrap();
    db.record_usage(&conv.id, "m1", 100, 50).unwrap();
    assert_eq!(db.list_attachments_for_conversation(&conv.id).unwrap().len(), 2);
    assert_eq!(db.get_conversation_usage(&conv.id).unwrap().event_count, 1);
    db.delete_conversation(&conv.id).unwrap();
    assert!(db.list_attachments_for_conversation(&conv.id).unwrap().is_empty(), "attachments must be deleted with the conversation");
    let orphan_usage = db.get_conversation_usage(&conv.id).unwrap();
    assert_eq!(orphan_usage.event_count, 0);
    assert_eq!(orphan_usage.total_tokens_in, 0);
    assert_eq!(db.get_global_usage_summary().unwrap().total_calls, 0, "usage_events must not orphan");
    // Other conversations are untouched by the cleanup.
    let keep = db.create_conversation(CreateConversationInput { title: Some("Keep".to_string()), project_id: None, model_id: None }).unwrap();
    db.record_usage(&keep.id, "m1", 10, 5).unwrap();
    db.delete_conversation(&conv.id).unwrap();
    assert_eq!(db.get_conversation_usage_summary(&keep.id).unwrap().total_calls, 1);
}

/// P1: an attachment is consumed by exactly one user turn. The image
/// uploaded for turn 1 must not be handed back for the text-only turn 2.
#[test]
fn attachments_are_claimed_by_one_turn_only() {
    let db = Database::open_in_memory().expect("in-memory db");
    let conv = db.create_conversation(CreateConversationInput { title: Some("Vision".to_string()), project_id: None, model_id: None }).unwrap();
    let uploaded = db
        .add_attachment(Some(conv.id.clone()), None, "shot.png", "image/png", None, "", Some("cG5n".to_string()), 3)
        .unwrap();
    assert_eq!(uploaded.message_id, None, "a fresh upload starts unclaimed");

    // Upload happens before the user message is sent, as in the UI flow.
    let turn_one = db.insert_message(&conv.id, "user", "what is in this image?").unwrap();
    let first = db.claim_unclaimed_attachments(&conv.id, &turn_one.id).unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].id, uploaded.id);
    assert_eq!(first[0].message_id.as_deref(), Some(turn_one.id.as_str()));

    // Turn 2 is text-only: nothing left to attach, and the stored row keeps
    // pointing at turn 1 instead of leaking into later prompts.
    let turn_two = db.insert_message(&conv.id, "user", "and the text only?").unwrap();
    assert!(db.claim_unclaimed_attachments(&conv.id, &turn_two.id).unwrap().is_empty());
    let stored = db.list_attachments_for_conversation(&conv.id).unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].message_id.as_deref(), Some(turn_one.id.as_str()));

    // A later upload is claimed by the next turn.
    db.add_attachment(Some(conv.id.clone()), None, "chart.png", "image/png", None, "", Some("cG5n".to_string()), 3).unwrap();
    let third = db.insert_message(&conv.id, "user", "and this chart?").unwrap();
    let claimed = db.claim_unclaimed_attachments(&conv.id, &third.id).unwrap();
    assert_eq!(claimed.len(), 1);
    assert_eq!(claimed[0].filename, "chart.png");
}
