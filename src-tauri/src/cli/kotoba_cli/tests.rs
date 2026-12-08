use super::runner::{
    data_classification, factual_ledger_required, genre_from_task, locale_from_task,
    model_completions_url, model_timeout_secs, parse_chat_completion, project_slides,
    task_evidence_summary, workspace_path, ClaimPlan, DEFAULT_MODEL_TIMEOUT_SECS,
};
use super::ProfileArg;
use kotoba_lib::evidence::{ClaimBinding, EvidenceStore, SourceAnchor};
use kotoba_lib::kernel::prompts::{Genre, Locale, PromptComposer, PromptContext};
use kotoba_lib::kernel::quality_tools::SlideArchetype;
use serde_json::json;
use std::path::Path;

    #[test]
    fn profile_arg_wire_names_match_the_spec() {
        assert_eq!(ProfileArg::Standard.as_str(), "standard");
        assert_eq!(ProfileArg::Enterprise.as_str(), "enterprise");
        assert_eq!(ProfileArg::HealthcareHipaa.as_str(), "healthcare_hipaa");
        assert_eq!(ProfileArg::DefenseAirgap.as_str(), "defense_airgap");
    }

    #[test]
    fn workspace_paths_reject_traversal() {
        let root = Path::new("workspace");
        assert!(workspace_path(root, "source.txt").is_ok());
        assert!(workspace_path(root, "../secret.txt").is_err());
        assert!(workspace_path(root, "/etc/passwd").is_err());
    }

    #[test]
    fn classification_parser_accepts_regulated_aliases() {
        assert!(data_classification("phi").is_ok());
        assert!(data_classification("CUI").is_ok());
        assert!(data_classification("confidential").is_ok());
        assert!(data_classification("unknown").is_err());
    }

    #[test]
    fn composer_uses_shared_prompt_with_real_genre_locale_and_classification() {
        let task = json!({
            "genre": "Executive Memo",
            "locale": "en-GB",
            "deliverables": ["out/decision.md"]
        });
        let objective = "Draft a decision memo about the supplier contract";
        let invariants = vec!["cite every number".to_string()];
        let context = PromptContext::new(objective, locale_from_task(&task))
            .with_genre(genre_from_task(&task).expect("explicit genre"))
            .with_matter_classification("internal")
            .with_evidence_summary(task_evidence_summary(&task, objective, &invariants));
        let composed = PromptComposer::new().compose(context);
        assert_eq!(composed.genre, Genre::ExecutiveMemo);
        assert_eq!(composed.locale, Locale::EnGb);
        assert!(composed.text.contains("KOTOBA KERNEL"));
        assert!(composed.text.contains("en-GB"));
        assert!(composed
            .text
            .contains("matter classification (from policy engine): internal"));
        assert!(composed.text.contains("TASK BRIEF:"));
        assert!(composed.text.contains("out/decision.md"));
    }

    #[test]
    fn model_completions_url_is_appended_exactly_once() {
        assert_eq!(
            model_completions_url("http://127.0.0.1:1234/v1").unwrap(),
            "http://127.0.0.1:1234/v1/chat/completions"
        );
        assert_eq!(
            model_completions_url("http://127.0.0.1:1234/v1/chat/completions/").unwrap(),
            "http://127.0.0.1:1234/v1/chat/completions"
        );
        assert!(model_completions_url("   ").is_err());
        assert_eq!(
            model_timeout_secs(&json!({ "model_timeout_secs": "500" })),
            30
        );
        assert_eq!(model_timeout_secs(&json!({})), DEFAULT_MODEL_TIMEOUT_SECS);
    }

    #[test]
    fn completion_parser_accepts_openai_and_simplified_loopback_stub_shapes() {
        let openai = json!({
            "model": "airgap-local-stub",
            "choices": [{ "message": { "content": "Real model draft." } }],
            "usage": { "prompt_tokens": 3, "completion_tokens": 4, "total_tokens": 7 }
        });
        let reply = parse_chat_completion(&openai).unwrap();
        assert_eq!(reply.content, "Real model draft.");
        assert_eq!(reply.model, "airgap-local-stub");
        assert_eq!(reply.total_tokens, Some(7));

        let simplified = json!({ "content": [{"type": "text", "text": "Simplified stub draft."}] });
        assert_eq!(
            parse_chat_completion(&simplified).unwrap().content,
            "Simplified stub draft."
        );
        assert!(parse_chat_completion(&json!({ "choices": [] })).is_err());
    }

    #[test]
    fn slide_projection_uses_json_and_explicit_archetype_tags() {
        let json_deck = json!({
            "slides": [{
                "title": "Margins rose after the repricing",
                "body": "31% to 37% in two quarters",
                "archetype": "data_metric"
            }]
        })
        .to_string();
        let slides = project_slides(&json_deck);
        assert_eq!(slides.len(), 1);
        assert_eq!(slides[0].archetype, SlideArchetype::DataMetric);

        let markdown = "# Overview\nContext for the reader.\n## Churn fell after onboarding changes\n2.1% quarterly churn.\n[archetype: data_metric]\n";
        let slides = project_slides(markdown);
        assert_eq!(slides.len(), 2);
        assert_eq!(slides[1].title, "Churn fell after onboarding changes");
        assert_eq!(slides[1].archetype, SlideArchetype::DataMetric);
        assert!(!slides[1].body.contains("archetype:"));
    }

    #[test]
    fn factual_ledger_gate_fails_closed_for_zero_and_unsupported_claims() {
        let task = json!({});
        assert!(!factual_ledger_required(&task, &[]));
        assert!(factual_ledger_required(&json!({ "factual": true }), &[]));
        let claim = ClaimPlan {
            claim: ClaimBinding::new(
                "c1",
                "unsupported assertion",
                "missing-hash",
                SourceAnchor::Url {
                    url: "local://source".to_string(),
                    offset: 0,
                },
            ),
        };
        assert!(factual_ledger_required(&task, &[claim.clone()]));

        let store = EvidenceStore::new();
        let empty = store.verify_factual_ledger(&[], "matter", "internal", true);
        assert!(!empty.all_verified);
        assert!(empty.failed_closed());
        let unsupported = store.verify_factual_ledger(&[claim.claim], "matter", "internal", true);
        assert!(!unsupported.all_verified);
        assert_eq!(unsupported.blocking, 1);
    }
