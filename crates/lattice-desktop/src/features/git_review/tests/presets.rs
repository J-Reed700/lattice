//! Saved filters and a repository's review settings.

use super::support::Harness;
use lattice_core::application::contracts::git_review::{
    FilterDto, PresetDto, RepositorySettingsDto,
};
use lattice_core::domain::git_review::filter::{Filter, GlobPattern};
use lattice_core::domain::git_review::PresetId;
use lattice_core::shared::AppError;

fn generated_hidden() -> Filter {
    Filter {
        hide_generated: true,
        ..Filter::default()
    }
}

async fn save(h: &Harness, root: Option<&str>, name: &str) -> PresetDto {
    h.service
        .save_preset(None, root.map(str::to_owned), name, &generated_hidden())
        .await
        .unwrap()
}

fn id(preset: &PresetDto) -> PresetId {
    PresetId::parse(&preset.id).unwrap()
}

fn names(presets: &[PresetDto]) -> Vec<&str> {
    presets.iter().map(|preset| preset.name.as_str()).collect()
}

fn settings(h: &Harness) -> RepositorySettingsDto {
    RepositorySettingsDto {
        root: h.root.clone(),
        default_base: None,
        generated_globs: Vec::new(),
        last_preset_id: None,
    }
}

#[tokio::test]
async fn a_repository_lists_its_own_presets_and_the_shared_ones_in_the_order_they_were_saved() {
    let h = Harness::new().await;
    save(&h, Some(h.root.as_str()), "Mine").await;
    save(&h, None, "Shared").await;
    save(&h, Some("/another/repo"), "Theirs").await;

    let mine = h.service.presets(Some(h.root.as_str())).await.unwrap();
    assert_eq!(names(&mine), vec!["Mine", "Shared"]);
    assert_eq!(mine[0].filter, FilterDto::from(&generated_hidden()));
    assert_eq!(
        names(&h.service.presets(None).await.unwrap()),
        vec!["Shared"]
    );
    let theirs = h.service.presets(Some("/another/repo")).await.unwrap();
    assert_eq!(names(&theirs), vec!["Shared", "Theirs"]);
}

#[tokio::test]
async fn a_folder_inside_the_repository_asks_for_the_repositorys_presets() {
    let h = Harness::new().await;
    let inside = std::path::Path::new(&h.root).join("src");
    std::fs::create_dir(&inside).unwrap();
    let inside = inside.to_string_lossy().into_owned();

    let saved = save(&h, Some(inside.as_str()), "Mine").await;

    assert_eq!(saved.root.as_deref(), Some(h.root.as_str()));
    let listed = h.service.presets(Some(h.root.as_str())).await.unwrap();
    assert_eq!(names(&listed), vec!["Mine"]);
    assert_eq!(
        names(&h.service.presets(Some(inside.as_str())).await.unwrap()),
        vec!["Mine"]
    );
}

#[tokio::test]
async fn saving_under_an_existing_id_changes_the_preset_and_keeps_its_place() {
    let h = Harness::new().await;
    let first = save(&h, Some(h.root.as_str()), "First").await;
    save(&h, Some(h.root.as_str()), "Second").await;

    let renamed = h
        .service
        .save_preset(
            Some(id(&first)),
            Some(h.root.clone()),
            "  Renamed  ",
            &Filter {
                hide_viewed: true,
                ..Filter::default()
            },
        )
        .await
        .unwrap();

    assert_eq!(renamed.id, first.id);
    assert_eq!(renamed.position, first.position);
    let all = h.service.presets(Some(h.root.as_str())).await.unwrap();
    assert_eq!(names(&all), vec!["Renamed", "Second"]);
    assert!(all[0].filter.hide_viewed && !all[0].filter.hide_generated);
}

#[tokio::test]
async fn a_name_is_trimmed_and_requires_non_empty_text() {
    let h = Harness::new().await;
    for bad in ["", "   "] {
        let refused = h
            .service
            .save_preset(None, None, bad, &Filter::default())
            .await;
        assert!(matches!(refused, Err(AppError::InvalidInput(_))), "{bad:?}");
    }
    assert!(h.service.presets(None).await.unwrap().is_empty());

    let long_name = "n".repeat(120);
    let saved = h
        .service
        .save_preset(None, None, &long_name, &Filter::default())
        .await
        .unwrap();
    assert_eq!(saved.name, long_name);
}

#[tokio::test]
async fn reordering_moves_only_the_slots_the_repository_lists() {
    let h = Harness::new().await;
    let a = save(&h, Some(h.root.as_str()), "A").await;
    let b = save(&h, None, "B").await;
    save(&h, Some("/another/repo"), "Theirs").await;

    h.service
        .reorder_presets(Some(h.root.as_str()), &[id(&b), id(&a)])
        .await
        .unwrap();

    let mine = h.service.presets(Some(h.root.as_str())).await.unwrap();
    assert_eq!(names(&mine), vec!["B", "A"]);
    let theirs = h.service.presets(Some("/another/repo")).await.unwrap();
    assert_eq!(
        names(&theirs),
        vec!["B", "Theirs"],
        "their own preset kept its slot"
    );
}

#[tokio::test]
async fn an_order_must_name_every_preset_once() {
    let h = Harness::new().await;
    let a = save(&h, Some(h.root.as_str()), "A").await;
    let b = save(&h, Some(h.root.as_str()), "B").await;
    let missing = h
        .service
        .reorder_presets(Some(h.root.as_str()), &[id(&a)])
        .await;
    assert!(matches!(missing, Err(AppError::InvalidInput(_))));
    let twice = h
        .service
        .reorder_presets(Some(h.root.as_str()), &[id(&a), id(&a)])
        .await;
    assert!(matches!(twice, Err(AppError::InvalidInput(_))));
    let stranger = PresetId::parse("not-a-preset").unwrap();
    let unknown = h
        .service
        .reorder_presets(Some(h.root.as_str()), &[id(&a), id(&b), stranger])
        .await;
    assert!(matches!(unknown, Err(AppError::InvalidInput(_))));

    let all = h.service.presets(Some(h.root.as_str())).await.unwrap();
    assert_eq!(
        names(&all),
        vec!["A", "B"],
        "a refused order changes nothing"
    );
}

#[tokio::test]
async fn deleting_a_preset_removes_it_and_a_second_delete_says_it_is_gone() {
    let h = Harness::new().await;
    let a = save(&h, Some(h.root.as_str()), "A").await;

    h.service.delete_preset(&id(&a)).await.unwrap();

    assert!(h
        .service
        .presets(Some(h.root.as_str()))
        .await
        .unwrap()
        .is_empty());
    let again = h.service.delete_preset(&id(&a)).await;
    assert!(matches!(again, Err(AppError::NotFound(_))));
}

#[tokio::test]
async fn a_repositorys_settings_are_kept_and_the_last_preset_is_forgotten_with_its_preset() {
    let h = Harness::new().await;
    let tip = h.repo.add_commit(None, &[("a.rs", "1\n")]);
    h.repo.set_branch("develop", &tip);
    let preset = save(&h, Some(h.root.as_str()), "Mine").await;
    assert_eq!(
        h.service.repository_settings(&h.root).await.unwrap(),
        settings(&h)
    );

    let saved = h
        .service
        .set_repository_settings(RepositorySettingsDto {
            default_base: Some("develop".to_owned()),
            generated_globs: vec![
                "src/lib/bindings.ts".to_owned(),
                "crates/*/.sqlx/**".to_owned(),
            ],
            last_preset_id: Some(preset.id.clone()),
            ..settings(&h)
        })
        .await
        .unwrap();

    assert_eq!(saved.default_base.as_deref(), Some("develop"));
    assert_eq!(h.service.repository_settings(&h.root).await.unwrap(), saved);
    assert_eq!(saved.last_preset_id.as_deref(), Some(preset.id.as_str()));

    h.service.delete_preset(&id(&preset)).await.unwrap();
    let after = h.service.repository_settings(&h.root).await.unwrap();
    assert_eq!(after.last_preset_id, None);
    assert_eq!(after.default_base.as_deref(), Some("develop"));
}

#[tokio::test]
async fn a_preset_moved_to_another_repository_is_forgotten_as_the_last_preset_here() {
    let h = Harness::new().await;
    let shared = save(&h, None, "Shared").await;
    h.service
        .set_repository_settings(RepositorySettingsDto {
            last_preset_id: Some(shared.id.clone()),
            ..settings(&h)
        })
        .await
        .unwrap();

    h.service
        .save_preset(
            Some(id(&shared)),
            Some("/another/repo".to_owned()),
            "Shared",
            &generated_hidden(),
        )
        .await
        .unwrap();

    let after = h.service.repository_settings(&h.root).await.unwrap();
    assert_eq!(after.last_preset_id, None);
}

#[tokio::test]
async fn settings_that_cannot_work_are_refused_and_nothing_is_saved() {
    let h = Harness::new().await;
    let theirs = save(&h, Some("/another/repo"), "Theirs").await;

    let bad_glob = h
        .service
        .set_repository_settings(RepositorySettingsDto {
            generated_globs: vec!["[z-a]".to_owned()],
            ..settings(&h)
        })
        .await;
    assert!(matches!(bad_glob, Err(AppError::InvalidInput(_))));

    let unknown_base = h
        .service
        .set_repository_settings(RepositorySettingsDto {
            default_base: Some("no-such-branch".to_owned()),
            ..settings(&h)
        })
        .await;
    match unknown_base {
        Err(AppError::InvalidInput(message)) => assert!(message.contains("no-such-branch")),
        other => panic!("expected a refusal, got {other:?}"),
    }

    let foreign_preset = h
        .service
        .set_repository_settings(RepositorySettingsDto {
            last_preset_id: Some(theirs.id.clone()),
            ..settings(&h)
        })
        .await;
    assert!(matches!(foreign_preset, Err(AppError::NotFound(_))));

    assert_eq!(
        h.service.repository_settings(&h.root).await.unwrap(),
        settings(&h)
    );
}

#[tokio::test]
async fn a_blank_root_shares_the_preset_with_every_repository() {
    let h = Harness::new().await;

    let shared = save(&h, Some("   "), "Everywhere").await;

    assert_eq!(shared.root, None);
    assert_eq!(
        names(&h.service.presets(None).await.unwrap()),
        vec!["Everywhere"]
    );
}

#[tokio::test]
async fn a_preset_whose_patterns_could_not_be_applied_is_refused_and_not_kept() {
    let h = Harness::new().await;
    let glob = |text: &str| GlobPattern::parse(text).unwrap();

    // Not a glob at all (an inverted range), in either list.
    for filter in [
        Filter {
            include: vec![glob("[z-a]")],
            ..Filter::default()
        },
        Filter {
            exclude: vec![glob("[z-a]")],
            ..Filter::default()
        },
        // A list of only negations would hide every file, or none, and say nothing.
        Filter {
            include: vec![glob("!src/**")],
            ..Filter::default()
        },
    ] {
        let refused = h.service.save_preset(None, None, "Broken", &filter).await;
        assert!(
            matches!(refused, Err(AppError::InvalidInput(_))),
            "{filter:?}"
        );
    }

    assert!(h.service.presets(None).await.unwrap().is_empty());
    // A negation beside a pattern that matches is a refinement, and is kept.
    let fine = Filter {
        include: vec![glob("src/**"), glob("!src/gen/**")],
        ..Filter::default()
    };
    assert!(h
        .service
        .save_preset(None, None, "Fine", &fine)
        .await
        .is_ok());
}

#[tokio::test]
async fn generated_globs_that_match_nothing_or_start_a_comment_are_refused() {
    let h = Harness::new().await;
    for bad in ["#vendor", "!keep.lock"] {
        let refused = h
            .service
            .set_repository_settings(RepositorySettingsDto {
                generated_globs: vec![bad.to_owned()],
                ..settings(&h)
            })
            .await;
        assert!(matches!(refused, Err(AppError::InvalidInput(_))), "{bad}");
    }
    // Escaped, a hash is part of a name.
    let saved = h
        .service
        .set_repository_settings(RepositorySettingsDto {
            generated_globs: vec!["\\#vendor".to_owned()],
            ..settings(&h)
        })
        .await
        .unwrap();
    assert_eq!(saved.generated_globs, vec!["\\#vendor".to_owned()]);
}
