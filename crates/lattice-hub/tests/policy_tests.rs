#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::unwrap_in_result,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::str::FromStr;

use chrono::{Duration, Utc};
use lattice_hub::domain::{
    AcceptanceDecision, AcceptanceRules, Capability, CapabilitySet, ClientId, ContentDigest,
    Cursor, Denied, ErrorCode, EvidenceRef, FactKind, FactScope, Grant, GrantError,
    GrantableSensitivity, ImportFilename, ManifestQuery, MemoryId, MemorySyncQuery,
    MemorySyncStatus, OperationId, PassageQuery, Principal, ProposalId, ProposalValidationError,
    ProposeRequest, QueryValidationError, QueueReason, RecallQuery, ReviseRequest, RevisionAction,
    Sensitivity, TokenDigest, Trust, Validity, VaultId, VaultSelector, VaultSummary,
    MAX_CURSOR_BYTES, MAX_EVIDENCE_REFS, MAX_FILENAME_BYTES, MAX_MANIFEST_LIMIT,
    MAX_MEMORY_STATEMENT_BYTES, MAX_MEMORY_SYNC_LIMIT, MAX_OPERATION_ID_BYTES, MAX_QUERY_CHARS,
    MAX_RECALL_LIMIT, MAX_REVISION_REASON_BYTES, MAX_SEARCH_LIMIT,
};
use lattice_hub::policy::{
    Import, ImportTarget, Policy, Propose, Read, Recall, Revise, Search, Stage, Sync, Withdraw,
};

fn vid(name: &str) -> VaultId {
    VaultId::new(name).unwrap()
}

fn cid(name: &str) -> ClientId {
    ClientId::new(name).unwrap()
}

fn principal(name: &str, grant: Grant) -> Principal {
    Principal::from_authenticated(cid(name), grant)
}

#[test]
fn grantable_sensitivity_rejects_restricted_and_preserves_order() {
    assert!(Sensitivity::Public < Sensitivity::Personal);
    assert!(Sensitivity::Personal < Sensitivity::Sensitive);
    assert!(Sensitivity::Sensitive < Sensitivity::Restricted);

    assert_eq!(
        GrantableSensitivity::try_from(Sensitivity::Public).unwrap(),
        GrantableSensitivity::PUBLIC
    );
    assert_eq!(
        GrantableSensitivity::try_from(Sensitivity::Personal).unwrap(),
        GrantableSensitivity::PERSONAL
    );
    assert_eq!(
        GrantableSensitivity::try_from(Sensitivity::Sensitive).unwrap(),
        GrantableSensitivity::SENSITIVE
    );
    assert!(GrantableSensitivity::try_from(Sensitivity::Restricted).is_err());

    assert!(GrantableSensitivity::PUBLIC < GrantableSensitivity::PERSONAL);
    assert!(GrantableSensitivity::PERSONAL < GrantableSensitivity::SENSITIVE);
    assert_eq!(*GrantableSensitivity::PERSONAL, Sensitivity::Personal);

    assert_eq!(
        GrantableSensitivity::from_str("sensitive").unwrap(),
        GrantableSensitivity::SENSITIVE
    );
    assert!(GrantableSensitivity::from_str("restricted").is_err());
    assert!(GrantableSensitivity::from_str("top_secret").is_err());

    // Serde round-trip works for grantable levels and rejects "restricted".
    for level in [
        GrantableSensitivity::PUBLIC,
        GrantableSensitivity::PERSONAL,
        GrantableSensitivity::SENSITIVE,
    ] {
        let json = serde_json::to_string(&level).unwrap();
        let decoded: GrantableSensitivity = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, level);
    }
    assert!(serde_json::from_str::<GrantableSensitivity>("\"restricted\"").is_err());
}

#[test]
fn capability_set_bitmask_operations_and_serde() {
    let mut set = CapabilitySet::empty();
    assert!(set.is_empty());
    assert_eq!(set.len(), 0);

    set.insert(Capability::Search);
    set |= Capability::Recall;
    assert_eq!(set.len(), 2);
    assert!(set.contains(Capability::Search));
    assert!(set.contains(Capability::Recall));
    assert!(!set.contains(Capability::Read));

    let combined = set | CapabilitySet::single(Capability::Read);
    assert_eq!(combined, CapabilitySet::read_only());

    let shared = combined & CapabilitySet::single(Capability::Read).with(Capability::Import);
    assert_eq!(shared, CapabilitySet::single(Capability::Read));

    let remaining = combined - CapabilitySet::single(Capability::Read);
    assert_eq!(remaining, set);

    set.remove(Capability::Search);
    assert_eq!(set, CapabilitySet::single(Capability::Recall));

    assert_eq!(CapabilitySet::all().len(), Capability::ALL.len());
    assert!(CapabilitySet::from_bits(0b1000_0000).is_none());
    assert_eq!(
        CapabilitySet::from_bits_truncate(0b1000_0001),
        CapabilitySet::single(Capability::Search)
    );

    let ordered: Vec<Capability> = CapabilitySet::all().iter().collect();
    assert_eq!(ordered, Capability::ALL.to_vec());

    let json = serde_json::to_string(&CapabilitySet::read_only()).unwrap();
    assert_eq!(json, r#"["search","read","recall"]"#);
    let decoded: CapabilitySet = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded, CapabilitySet::read_only());
}

#[test]
fn token_digest_redacts_debug_and_validates_hex() {
    let raw = [0xABu8; TokenDigest::LEN];
    let digest = TokenDigest::from_bytes(raw);
    let debug = format!("{digest:?}");
    assert!(!debug.contains("ab"));
    assert!(!debug.contains("AB"));
    assert!(debug.contains("REDACTED"));

    let hex = digest.to_hex();
    assert_eq!(hex.len(), 64);
    assert_eq!(TokenDigest::from_hex(&hex).unwrap(), digest);
    assert!(TokenDigest::from_hex("abcd").is_err());
    assert!(TokenDigest::from_hex(&"z".repeat(64)).is_err());
}

#[test]
fn ids_and_cursor_reject_blank_or_oversized_values() {
    assert!(ClientId::new("").is_err());
    assert!(ClientId::new("   ").is_err());
    assert!(ClientId::new(" alice").is_err());
    assert!(ClientId::new("alice ").is_err());
    assert!(VaultId::from_str("\t").is_err());
    assert!(VaultId::from_str(" space-1 ").is_err());
    assert!(serde_json::from_str::<VaultId>("\"  \"").is_err());
    assert!(serde_json::from_str::<VaultId>("\"a \"").is_err());

    let generated = lattice_hub::generate_client_id();
    assert!(!generated.as_str().is_empty());
    assert!(!lattice_hub::generate_instance_id().as_str().is_empty());
    assert!(!lattice_hub::generate_proposal_id().as_str().is_empty());

    assert!(Cursor::new("").is_err());
    assert!(Cursor::new("  ").is_err());
    let exact = "a".repeat(MAX_CURSOR_BYTES);
    assert!(Cursor::new(exact).is_ok());
    let too_long = "a".repeat(MAX_CURSOR_BYTES + 1);
    assert!(Cursor::new(too_long).is_err());
    assert!(serde_json::from_str::<Cursor>("\"\"").is_err());
}

#[test]
fn grant_validation_and_presets_match_design() {
    // include_personal_memory requires read_ceiling >= Personal.
    let err = Grant::new(
        VaultSelector::all(),
        Some(GrantableSensitivity::PUBLIC),
        true,
        VaultSelector::none(),
        CapabilitySet::read_only(),
        false,
    )
    .unwrap_err();
    assert_eq!(err, GrantError::PersonalMemoryRequiresPersonalCeiling);

    let err_none = Grant::builder()
        .read_vaults(VaultSelector::all())
        .read_ceiling(None)
        .include_personal_memory(true)
        .build()
        .unwrap_err();
    assert_eq!(err_none, GrantError::PersonalMemoryRequiresPersonalCeiling);

    let invalid_json = r#"{
        "read_vaults": {"kind": "all"},
        "read_ceiling": "public",
        "include_personal_memory": true,
        "write_vaults": {"kind": "only", "vaults": []},
        "capabilities": ["recall"],
        "auto_accept_pool_memory": false
    }"#;
    assert!(serde_json::from_str::<Grant>(invalid_json).is_err());

    let restricted_json = r#"{
        "read_vaults": {"kind": "all"},
        "read_ceiling": "restricted",
        "include_personal_memory": true,
        "write_vaults": {"kind": "all"},
        "capabilities": ["search"],
        "auto_accept_pool_memory": false
    }"#;
    assert!(serde_json::from_str::<Grant>(restricted_json).is_err());

    let owner = Grant::owner_default();
    assert_eq!(owner.read_vaults(), &VaultSelector::all());
    assert_eq!(owner.read_ceiling(), Some(GrantableSensitivity::SENSITIVE));
    assert!(owner.include_personal_memory());
    assert!(owner.capabilities().contains(Capability::Revise));
    assert!(!owner.capabilities().contains(Capability::Import));

    let builder = Grant::builder_default();
    assert_eq!(builder.read_ceiling(), Some(GrantableSensitivity::PERSONAL));
    assert!(builder.capabilities().contains(Capability::Propose));
    assert!(!builder.capabilities().contains(Capability::Revise));

    let spoke = Grant::spoke_write_only(VaultSelector::all());
    assert_eq!(spoke.read_ceiling(), None);
    assert!(!spoke.include_personal_memory());
    assert_eq!(
        spoke.capabilities(),
        CapabilitySet::single(Capability::Import).with(Capability::Propose)
    );
}

#[test]
fn policy_table_checks_every_capability_and_no_silent_narrowing() {
    let policy = Policy::new();
    let v_a = vid("a");
    let v_b = vid("b");
    let v_c = vid("c");

    // 1. Missing capability denials for all 7 actions.
    let empty_grant = Grant::builder().build().unwrap();
    let empty_caller = principal("empty", empty_grant);
    assert_eq!(
        policy
            .permit::<Search>(&empty_caller, &VaultSelector::all())
            .err(),
        Some(Denied::MissingCapability(Capability::Search))
    );
    assert_eq!(
        policy
            .permit::<Read>(&empty_caller, &VaultSelector::all())
            .err(),
        Some(Denied::MissingCapability(Capability::Read))
    );
    assert_eq!(
        policy
            .permit::<Recall>(&empty_caller, &VaultSelector::all())
            .err(),
        Some(Denied::MissingCapability(Capability::Recall))
    );
    assert_eq!(
        policy
            .permit::<Propose>(&empty_caller, &FactScope::Personal)
            .err(),
        Some(Denied::MissingCapability(Capability::Propose))
    );
    assert_eq!(
        policy.permit::<Revise>(&empty_caller, &()).err(),
        Some(Denied::MissingCapability(Capability::Recall))
    );
    assert_eq!(
        policy
            .permit::<Import>(&empty_caller, &ImportTarget::Unfiled)
            .err(),
        Some(Denied::MissingCapability(Capability::Import))
    );
    assert_eq!(
        policy.permit::<Stage>(&empty_caller, &()).err(),
        Some(Denied::MissingCapability(Capability::Import))
    );
    assert_eq!(
        policy.permit::<Withdraw>(&empty_caller, &()).err(),
        Some(Denied::MissingCapability(Capability::Propose))
    );
    assert_eq!(
        policy
            .permit::<Sync>(&empty_caller, &VaultSelector::all())
            .err(),
        Some(Denied::MissingCapability(Capability::Sync))
    );

    // 2. Write-only client with read_ceiling = None is denied reads even if capability present.
    let misconfigured_read = Grant::builder()
        .read_vaults(VaultSelector::all())
        .read_ceiling(None)
        .capabilities(CapabilitySet::read_only())
        .build()
        .unwrap();
    let caller = principal("no-ceiling", misconfigured_read);
    assert_eq!(
        policy
            .permit::<Search>(&caller, &VaultSelector::all())
            .err(),
        Some(Denied::NoReadAccess)
    );
    assert_eq!(Denied::NoReadAccess.code(), ErrorCode::ForbiddenCapability);

    // 3. Write-only spoke succeeds on write actions with WriteScope (no read_scope).
    let spoke = principal(
        "spoke",
        Grant::spoke_write_only(VaultSelector::only([v_a.clone()])),
    );
    let import_permit = policy
        .permit::<Import>(&spoke, &ImportTarget::Vault(v_a.clone()))
        .unwrap();
    assert_eq!(import_permit.read_scope(), None);
    assert_eq!(
        import_permit.scope().vaults(),
        &VaultSelector::only([v_a.clone()])
    );
    assert_eq!(
        policy
            .permit::<Import>(&spoke, &ImportTarget::Vault(v_b.clone()))
            .err(),
        Some(Denied::ForbiddenVault(v_b.clone()))
    );

    // 4. All-vault grant: All keeps include_personal_memory; Only disables it.
    let owner = principal("owner", Grant::owner_default());
    let all_permit = policy
        .permit::<Recall>(&owner, &VaultSelector::all())
        .unwrap();
    assert_eq!(all_permit.scope().vaults(), &VaultSelector::all());
    assert!(all_permit.scope().include_personal_memory());

    let narrowed_permit = policy
        .permit::<Recall>(&owner, &VaultSelector::only([v_a.clone()]))
        .unwrap();
    assert_eq!(
        narrowed_permit.scope().vaults(),
        &VaultSelector::only([v_a.clone()])
    );
    assert!(!narrowed_permit.scope().include_personal_memory());

    // 5. Public ceiling never enables personal memory even on All.
    let public_reader = principal(
        "public",
        Grant::read_only(VaultSelector::all(), GrantableSensitivity::PUBLIC),
    );
    let public_permit = policy
        .permit::<Recall>(&public_reader, &VaultSelector::all())
        .unwrap();
    assert!(!public_permit.scope().include_personal_memory());

    // 6. Only-vault grant: All narrows cleanly; explicit out-of-grant vault fails loudly.
    let limited = principal(
        "limited",
        Grant::read_only(
            VaultSelector::only([v_a.clone(), v_b.clone()]),
            GrantableSensitivity::PERSONAL,
        ),
    );
    let broad_req = policy
        .permit::<Search>(&limited, &VaultSelector::all())
        .unwrap();
    assert_eq!(
        broad_req.scope().vaults(),
        &VaultSelector::only([v_a.clone(), v_b.clone()])
    );
    assert!(!broad_req.scope().include_personal_memory());

    let exact_req = policy
        .permit::<Search>(&limited, &VaultSelector::only([v_a.clone()]))
        .unwrap();
    assert_eq!(
        exact_req.scope().vaults(),
        &VaultSelector::only([v_a.clone()])
    );

    let forbidden = policy
        .permit::<Search>(&limited, &VaultSelector::only([v_a.clone(), v_c.clone()]))
        .err()
        .unwrap();
    assert_eq!(forbidden, Denied::ForbiddenVault(v_c.clone()));
    assert_eq!(forbidden.code(), ErrorCode::ForbiddenVault);

    // 7. Empty wanted vault selector with no personal memory fails closed with NoReadAccess.
    assert_eq!(
        policy
            .permit::<Recall>(&owner, &VaultSelector::none())
            .err(),
        Some(Denied::NoReadAccess)
    );
    assert_eq!(
        policy
            .permit::<Recall>(&limited, &VaultSelector::none())
            .err(),
        Some(Denied::NoReadAccess)
    );
    assert_eq!(
        policy
            .permit::<Search>(&owner, &VaultSelector::none())
            .err(),
        Some(Denied::NoReadAccess)
    );
    assert_eq!(
        policy.permit::<Read>(&owner, &VaultSelector::none()).err(),
        Some(Denied::NoReadAccess)
    );

    // 8. Only([v_a]) grant with explicit include_personal_memory = true:
    //    All preserves personal memory; Only([v_a]) disables it.
    let explicit_personal = principal(
        "explicit-personal",
        Grant::builder()
            .read_vaults(VaultSelector::only([v_a.clone()]))
            .read_ceiling(Some(GrantableSensitivity::PERSONAL))
            .include_personal_memory(true)
            .capabilities(CapabilitySet::single(Capability::Recall))
            .build()
            .unwrap(),
    );
    let ep_all = policy
        .permit::<Recall>(&explicit_personal, &VaultSelector::all())
        .unwrap();
    assert!(ep_all.scope().include_personal_memory());
    let ep_only = policy
        .permit::<Recall>(&explicit_personal, &VaultSelector::only([v_a.clone()]))
        .unwrap();
    assert!(!ep_only.scope().include_personal_memory());

    // 9. Write actions (Propose / Revise): ungranted vault denied, write_vaults=none() fails with NoWriteAccess.
    let writer = principal(
        "writer",
        Grant::builder()
            .read_vaults(VaultSelector::only([v_a.clone()]))
            .read_ceiling(Some(GrantableSensitivity::PERSONAL))
            .write_vaults(VaultSelector::only([v_a.clone()]))
            .capabilities(
                CapabilitySet::single(Capability::Propose)
                    .with(Capability::Recall)
                    .with(Capability::Revise),
            )
            .build()
            .unwrap(),
    );
    assert_eq!(
        policy
            .permit::<Propose>(&writer, &FactScope::Space(v_c.clone()))
            .err(),
        Some(Denied::ForbiddenVault(v_c.clone()))
    );
    assert_eq!(
        policy
            .permit::<Revise>(&writer, &())
            .unwrap()
            .authorize_target(&FactScope::Space(v_c.clone()))
            .err(),
        Some(Denied::ForbiddenVault(v_c))
    );
    let no_write_vaults = principal(
        "no-write-vaults",
        Grant::builder()
            .write_vaults(VaultSelector::none())
            .capabilities(CapabilitySet::single(Capability::Propose).with(Capability::Import))
            .build()
            .unwrap(),
    );
    assert_eq!(
        policy
            .permit::<Propose>(&no_write_vaults, &FactScope::Personal)
            .err(),
        Some(Denied::NoWriteAccess)
    );
    assert_eq!(
        policy.permit::<Stage>(&no_write_vaults, &()).err(),
        Some(Denied::NoWriteAccess)
    );
    assert_eq!(Denied::NoWriteAccess.code(), ErrorCode::ForbiddenCapability);

    // 10. Import on write-only spoke with read_ceiling = None.
    let spoke_import = principal(
        "spoke-import",
        Grant::spoke_write_only(VaultSelector::only([vid("w1")])),
    );
    let stage = policy.permit::<Stage>(&spoke_import, &()).unwrap();
    assert_eq!(stage.scope().vaults(), &VaultSelector::only([vid("w1")]));
    assert_eq!(stage.read_scope(), None);
    assert_eq!(
        policy
            .permit::<Import>(&spoke_import, &ImportTarget::Vault(vid("w2")))
            .err(),
        Some(Denied::ForbiddenVault(vid("w2")))
    );
    // Space-restricted spoke cannot import unfiled documents or propose personal memory.
    assert_eq!(
        policy
            .permit::<Import>(&spoke_import, &ImportTarget::Unfiled)
            .err(),
        Some(Denied::NoWriteAccess)
    );
    assert_eq!(
        policy
            .permit::<Propose>(&spoke_import, &FactScope::Personal)
            .err(),
        Some(Denied::NoWriteAccess)
    );
}

#[test]
fn effective_scope_enforces_max_sensitivity_dominance_and_chat_exclusion() {
    let policy = Policy::new();
    let v_pub = vid("pub");
    let v_pers = vid("pers");
    let v_sens = vid("sens");
    let v_restr = vid("restr");

    let sensitive_all = policy
        .permit::<Search>(
            &principal("owner", Grant::owner_default()),
            &VaultSelector::all(),
        )
        .unwrap();
    let personal_only_pers = policy
        .permit::<Search>(
            &principal(
                "client",
                Grant::read_only(
                    VaultSelector::only([v_pers.clone()]),
                    GrantableSensitivity::PERSONAL,
                ),
            ),
            &VaultSelector::all(),
        )
        .unwrap();

    // Unfiled documents use default sensitivity.
    assert!(sensitive_all
        .scope()
        .allows_document(Sensitivity::Personal, &[], false));
    assert!(!sensitive_all
        .scope()
        .allows_document(Sensitivity::Restricted, &[], false));
    assert!(!personal_only_pers
        .scope()
        .allows_document(Sensitivity::Personal, &[], false));

    // Empty Only({}) read grant fails closed at Policy::permit for Search.
    assert_eq!(
        policy
            .permit::<Search>(
                &principal(
                    "empty-scope",
                    Grant::read_only(VaultSelector::none(), GrantableSensitivity::SENSITIVE),
                ),
                &VaultSelector::all(),
            )
            .err(),
        Some(Denied::NoReadAccess)
    );

    // Chat attachments never leak even for Public documents and All + Sensitive grant.
    assert!(!sensitive_all.scope().allows_document(
        Sensitivity::Public,
        &[(v_pub.clone(), Sensitivity::Public)],
        true
    ));

    // Multi-space max-sensitivity dominance: Restricted poisons every other space.
    let poisoned = vec![
        (v_pub.clone(), Sensitivity::Public),
        (v_pers.clone(), Sensitivity::Personal),
        (v_restr.clone(), Sensitivity::Restricted),
    ];
    assert!(!sensitive_all
        .scope()
        .allows_document(Sensitivity::Public, &poisoned, false));
    assert!(!personal_only_pers
        .scope()
        .allows_document(Sensitivity::Public, &poisoned, false));

    // Multi-space Sensitive blocks Personal client even if Personal space is granted.
    let mixed_sens = vec![
        (v_pers.clone(), Sensitivity::Personal),
        (v_sens.clone(), Sensitivity::Sensitive),
    ];
    assert!(!personal_only_pers
        .scope()
        .allows_document(Sensitivity::Public, &mixed_sens, false));
    assert!(sensitive_all
        .scope()
        .allows_document(Sensitivity::Public, &mixed_sens, false));

    // Visible vaults strips ungranted vault IDs.
    assert_eq!(
        personal_only_pers.scope().visible_vaults(&mixed_sens),
        vec![v_pers.clone()]
    );

    // Personal and space memory helpers.
    assert!(sensitive_all.scope().allows_personal_memory(None));
    assert!(sensitive_all
        .scope()
        .allows_personal_memory(Some(Sensitivity::Sensitive)));
    assert!(!sensitive_all
        .scope()
        .allows_personal_memory(Some(Sensitivity::Restricted)));
    assert!(!personal_only_pers.scope().allows_personal_memory(None));

    assert!(personal_only_pers
        .scope()
        .allows_space_memory(&v_pers, Sensitivity::Personal));
    assert!(!personal_only_pers
        .scope()
        .allows_space_memory(&v_pers, Sensitivity::Sensitive));
    assert!(!personal_only_pers
        .scope()
        .allows_space_memory(&v_pub, Sensitivity::Public));
}

#[test]
fn query_validation_enforces_documented_protocol_bounds() {
    assert_eq!(
        PassageQuery::new("   ", VaultSelector::all()).validate(),
        Err(QueryValidationError::EmptyQuery)
    );
    assert_eq!(
        PassageQuery::new("a".repeat(MAX_QUERY_CHARS + 1), VaultSelector::all()).validate(),
        Err(QueryValidationError::QueryTooLong)
    );
    assert_eq!(
        PassageQuery::new("ok", VaultSelector::all())
            .with_limit(0)
            .validate(),
        Err(QueryValidationError::ZeroLimit)
    );
    assert_eq!(
        PassageQuery::new("ok", VaultSelector::all())
            .with_limit(MAX_SEARCH_LIMIT + 1)
            .validate(),
        Err(QueryValidationError::LimitTooLarge {
            requested: MAX_SEARCH_LIMIT + 1,
            max: MAX_SEARCH_LIMIT,
        })
    );
    assert!(
        PassageQuery::new("a".repeat(MAX_QUERY_CHARS), VaultSelector::all())
            .with_limit(MAX_SEARCH_LIMIT)
            .validate()
            .is_ok()
    );

    assert_eq!(
        RecallQuery::new(VaultSelector::all())
            .with_text("x".repeat(MAX_QUERY_CHARS + 1))
            .validate(),
        Err(QueryValidationError::QueryTooLong)
    );
    assert_eq!(
        RecallQuery::new(VaultSelector::all())
            .with_limit(0)
            .validate(),
        Err(QueryValidationError::ZeroLimit)
    );
    assert_eq!(
        RecallQuery::new(VaultSelector::all())
            .with_limit(MAX_RECALL_LIMIT + 1)
            .validate(),
        Err(QueryValidationError::LimitTooLarge {
            requested: MAX_RECALL_LIMIT + 1,
            max: MAX_RECALL_LIMIT,
        })
    );
    assert!(RecallQuery::new(VaultSelector::all())
        .with_limit(MAX_RECALL_LIMIT)
        .validate()
        .is_ok());
}

#[test]
fn error_codes_are_stable() {
    assert_eq!(ErrorCode::ForbiddenVault.as_str(), "forbidden_vault");
    assert_eq!(
        ErrorCode::ForbiddenCapability.as_str(),
        "forbidden_capability"
    );
    assert_eq!(ErrorCode::NotFound.as_str(), "not_found");
    assert_eq!(ErrorCode::InvalidCursor.as_str(), "invalid_cursor");
    assert_eq!(ErrorCode::BlobNotFound.as_str(), "blob_not_found");
    assert_eq!(ErrorCode::DigestMismatch.as_str(), "digest_mismatch");
    assert_eq!(ErrorCode::PayloadTooLarge.as_str(), "payload_too_large");
    assert_eq!(ErrorCode::QuotaExceeded.as_str(), "quota_exceeded");
    assert_eq!(ErrorCode::FeatureDisabled.as_str(), "feature_disabled");
}

#[test]
fn content_digest_enforces_canonical_lowercase_hex_and_debug_shows_hex() {
    let raw = [0x0au8; ContentDigest::LEN];
    let digest = ContentDigest::from_bytes(raw);
    let hex = "0a".repeat(ContentDigest::LEN);
    assert_eq!(digest.to_hex(), hex);
    assert_eq!(ContentDigest::from_hex(&hex).unwrap(), digest);
    assert_eq!(ContentDigest::from_str(&hex).unwrap(), digest);
    assert_eq!(digest.to_string(), hex);
    assert!(format!("{digest:?}").contains(&hex));

    let json = serde_json::to_string(&digest).unwrap();
    assert_eq!(json, format!("\"{hex}\""));
    assert_eq!(
        serde_json::from_str::<ContentDigest>(&json).unwrap(),
        digest
    );

    // Reject uppercase, whitespace, wrong length, and non-hex characters.
    assert!(ContentDigest::from_hex(&hex.to_uppercase()).is_err());
    assert!(ContentDigest::from_hex(&format!(" {hex}")).is_err());
    assert!(ContentDigest::from_hex(&format!("{hex} ")).is_err());
    assert!(ContentDigest::from_hex("0a").is_err());
    assert!(ContentDigest::from_hex(&"g".repeat(64)).is_err());
    assert!(serde_json::from_str::<ContentDigest>(&format!("\"{}\"", hex.to_uppercase())).is_err());
}

#[test]
fn import_filename_rejects_traversal_separators_control_blank_and_oversize() {
    assert_eq!(
        ImportFilename::new("report-2026.pdf").unwrap().as_str(),
        "report-2026.pdf"
    );
    assert_eq!(
        ImportFilename::new("a".repeat(MAX_FILENAME_BYTES))
            .unwrap()
            .as_str()
            .len(),
        MAX_FILENAME_BYTES
    );

    for bad in [
        "",
        "   ",
        " lead.pdf",
        "trail.pdf ",
        ".",
        "..",
        "...",
        "trail.",
        "../secret.pdf",
        "dir/file.pdf",
        "dir\\file.pdf",
        "a\0b.pdf",
        "line\nbreak.pdf",
        "tab\there.pdf",
        "C:evil.dll",
        "D:foo",
        "file:ads",
        "file:stream:$DATA",
        "bad<name.txt",
        "bad>name.txt",
        "bad\"name.txt",
        "bad|name.txt",
        "bad?name.txt",
        "bad*name.txt",
        "CON",
        "con",
        "CON.txt",
        "CON .txt",
        "PRN.pdf",
        "AUX.log",
        "NUL",
        "nul.md",
        "COM1",
        "com9.txt",
        "LPT1.bin",
        "lpt9",
    ] {
        assert!(
            ImportFilename::new(bad).is_err(),
            "expected ImportFilename to reject {bad:?}"
        );
    }

    for good in [".gitignore", "COM10.txt", "console.txt", "my.notes.v2.pdf"] {
        assert_eq!(ImportFilename::new(good).unwrap().as_str(), good);
    }

    assert!(ImportFilename::new("a".repeat(MAX_FILENAME_BYTES + 1)).is_err());
    assert!(serde_json::from_str::<ImportFilename>("\"../escape\"").is_err());
    assert!(serde_json::from_str::<ImportFilename>("\"C:evil.dll\"").is_err());
}

fn sample_evidence() -> EvidenceRef {
    EvidenceRef {
        document_id: "doc-1".to_owned(),
        passage_id: None,
        quote: Some("verbatim quote".to_owned()),
    }
}

#[test]
fn acceptance_rules_truth_table_matches_design_7_1() {
    let rules = AcceptanceRules::new();
    let v_space = vid("engineering");
    let op = || OperationId::new("op-1").unwrap();

    let grant_auto = Grant::builder()
        .read_vaults(VaultSelector::all())
        .read_ceiling(Some(GrantableSensitivity::PERSONAL))
        .write_vaults(VaultSelector::only([v_space.clone()]))
        .capabilities(CapabilitySet::single(Capability::Propose))
        .auto_accept_pool_memory(true)
        .build()
        .unwrap();
    let grant_manual = Grant::builder()
        .read_vaults(VaultSelector::all())
        .read_ceiling(Some(GrantableSensitivity::PERSONAL))
        .write_vaults(VaultSelector::only([v_space.clone()]))
        .capabilities(CapabilitySet::single(Capability::Propose))
        .auto_accept_pool_memory(false)
        .build()
        .unwrap();

    let make_req = |kind, scope, evidence| {
        ProposeRequest::new(
            op(),
            "Fact statement",
            kind,
            scope,
            Validity::default(),
            evidence,
        )
        .unwrap()
    };

    // 1. Personal scope always queues even with auto-accept + trusted evidence.
    assert_eq!(
        rules.decide(
            &grant_auto,
            &make_req(
                FactKind::EstablishedFact,
                FactScope::Personal,
                vec![sample_evidence()]
            ),
            Trust::Owner,
            true,
        ),
        AcceptanceDecision::Queue(QueueReason::PersonalScope)
    );

    // 2. UserFact and Preference always queue even in a space with trusted evidence.
    for kind in [FactKind::UserFact, FactKind::Preference] {
        assert_eq!(
            rules.decide(
                &grant_auto,
                &make_req(
                    kind,
                    FactScope::Space(v_space.clone()),
                    vec![sample_evidence()]
                ),
                Trust::Owner,
                true,
            ),
            AcceptanceDecision::Queue(QueueReason::SensitiveFactKind)
        );
    }

    // 3. Empty evidence always queues (prevents empty-evidence bypass).
    assert_eq!(
        rules.decide(
            &grant_auto,
            &make_req(
                FactKind::EstablishedFact,
                FactScope::Space(v_space.clone()),
                Vec::new()
            ),
            Trust::Owner,
            true,
        ),
        AcceptanceDecision::Queue(QueueReason::EmptyEvidence)
    );

    // 4. Untrusted evidence always queues (memory-poisoning guard).
    assert_eq!(
        rules.decide(
            &grant_auto,
            &make_req(
                FactKind::EstablishedFact,
                FactScope::Space(v_space.clone()),
                vec![sample_evidence()]
            ),
            Trust::Untrusted,
            true,
        ),
        AcceptanceDecision::Queue(QueueReason::UntrustedEvidence)
    );

    // 4b. Client-supplied trust also queues (only Trust::Owner may auto-accept).
    assert_eq!(
        rules.decide(
            &grant_auto,
            &make_req(
                FactKind::EstablishedFact,
                FactScope::Space(v_space.clone()),
                vec![sample_evidence()]
            ),
            Trust::Client,
            true,
        ),
        AcceptanceDecision::Queue(QueueReason::UntrustedEvidence)
    );

    // 5. Disabled auto_accept_pool_memory always queues.
    assert_eq!(
        rules.decide(
            &grant_manual,
            &make_req(
                FactKind::EstablishedFact,
                FactScope::Space(v_space.clone()),
                vec![sample_evidence()]
            ),
            Trust::Owner,
            true,
        ),
        AcceptanceDecision::Queue(QueueReason::AutoAcceptDisabled)
    );

    // 6. Missing writer queues with WriterUnavailable.
    assert_eq!(
        rules.decide(
            &grant_auto,
            &make_req(
                FactKind::EstablishedFact,
                FactScope::Space(v_space.clone()),
                vec![sample_evidence()]
            ),
            Trust::Owner,
            false,
        ),
        AcceptanceDecision::Queue(QueueReason::WriterUnavailable)
    );

    // 7. Space scope + non-sensitive kind + non-empty Owner-trusted evidence + auto-accept + writer => AutoApply.
    assert_eq!(
        rules.decide(
            &grant_auto,
            &make_req(
                FactKind::Decision,
                FactScope::Space(v_space.clone()),
                vec![sample_evidence()]
            ),
            Trust::Owner,
            true,
        ),
        AcceptanceDecision::AutoApply
    );
}

#[test]
fn proposal_ids_and_request_validation_enforce_documented_bounds() {
    assert!(ProposalId::new("").is_err());
    assert!(ProposalId::new(" p-1 ").is_err());
    assert!(OperationId::new("").is_err());
    assert!(OperationId::new(" op ").is_err());
    assert!(OperationId::new("k".repeat(MAX_OPERATION_ID_BYTES)).is_ok());
    assert!(OperationId::new("k".repeat(MAX_OPERATION_ID_BYTES + 1)).is_err());

    let op = OperationId::new("op-val").unwrap();
    assert_eq!(
        ProposeRequest::new(
            op.clone(),
            "   ",
            FactKind::Decision,
            FactScope::Personal,
            Validity::default(),
            Vec::new(),
        )
        .unwrap_err(),
        ProposalValidationError::EmptyStatement
    );
    assert_eq!(
        ProposeRequest::new(
            op.clone(),
            "s".repeat(MAX_MEMORY_STATEMENT_BYTES + 1),
            FactKind::Decision,
            FactScope::Personal,
            Validity::default(),
            Vec::new(),
        )
        .unwrap_err(),
        ProposalValidationError::StatementTooLong
    );

    let now = Utc::now();
    for bad_until in [now - Duration::seconds(1), now] {
        let bad_validity = Validity {
            valid_from: Some(now),
            valid_until: Some(bad_until),
            verified_at: None,
        };
        assert_eq!(
            ProposeRequest::new(
                op.clone(),
                "valid text",
                FactKind::Decision,
                FactScope::Personal,
                bad_validity,
                Vec::new(),
            )
            .unwrap_err(),
            ProposalValidationError::InvalidValidityRange
        );
    }

    let too_many = (0..=MAX_EVIDENCE_REFS).map(|_| sample_evidence()).collect();
    assert_eq!(
        ProposeRequest::new(
            op.clone(),
            "valid text",
            FactKind::Decision,
            FactScope::Personal,
            Validity::default(),
            too_many,
        )
        .unwrap_err(),
        ProposalValidationError::TooManyEvidenceRefs
    );

    assert_eq!(
        RevisionAction::correct("  ").unwrap_err(),
        ProposalValidationError::EmptyStatement
    );
    assert_eq!(
        ReviseRequest::new(
            op,
            MemoryId::new("m-1").unwrap(),
            RevisionAction::Forget,
            Some("r".repeat(MAX_REVISION_REASON_BYTES + 1)),
            Vec::new(),
        )
        .unwrap_err(),
        ProposalValidationError::ReasonTooLong
    );
}

#[test]
fn revise_policy_requires_recall_cap_read_ceiling_and_non_empty_write_vaults() {
    let policy = Policy::new();
    let revise_without_recall = principal(
        "revise-no-recall",
        Grant::builder()
            .read_vaults(VaultSelector::all())
            .read_ceiling(Some(GrantableSensitivity::PERSONAL))
            .write_vaults(VaultSelector::all())
            .capabilities(CapabilitySet::single(Capability::Revise))
            .build()
            .unwrap(),
    );
    assert_eq!(
        policy.permit::<Revise>(&revise_without_recall, &()).err(),
        Some(Denied::MissingCapability(Capability::Recall))
    );

    let write_only_revise = principal(
        "write-only-revise",
        Grant::builder()
            .read_ceiling(None)
            .write_vaults(VaultSelector::all())
            .capabilities(CapabilitySet::single(Capability::Revise).with(Capability::Recall))
            .build()
            .unwrap(),
    );
    assert_eq!(
        policy.permit::<Revise>(&write_only_revise, &()).err(),
        Some(Denied::NoReadAccess)
    );

    let read_only_revise = principal(
        "read-only-revise",
        Grant::builder()
            .read_vaults(VaultSelector::all())
            .read_ceiling(Some(GrantableSensitivity::PERSONAL))
            .write_vaults(VaultSelector::none())
            .capabilities(CapabilitySet::single(Capability::Revise).with(Capability::Recall))
            .build()
            .unwrap(),
    );
    assert_eq!(
        policy.permit::<Revise>(&read_only_revise, &()).err(),
        Some(Denied::NoWriteAccess)
    );

    let valid = principal("owner", Grant::owner_default());
    let permit = policy.permit::<Revise>(&valid, &()).unwrap();
    // Write scope is distinct `WriteScope`; read scope lives in `read_scope()`.
    assert_eq!(permit.scope().vaults(), &VaultSelector::all());
    let read_scope = permit.read_scope().unwrap();
    assert_eq!(
        read_scope.read_ceiling(),
        Some(GrantableSensitivity::SENSITIVE)
    );
    assert!(read_scope.include_personal_memory());
}

#[test]
fn a_revision_may_write_only_where_a_proposal_may() {
    let policy = Policy::new();
    let v_a = vid("a");
    let restricted = principal(
        "restricted",
        Grant::builder()
            .read_vaults(VaultSelector::all())
            .read_ceiling(Some(GrantableSensitivity::PERSONAL))
            .include_personal_memory(true)
            .write_vaults(VaultSelector::only([v_a.clone()]))
            .capabilities(
                CapabilitySet::single(Capability::Propose)
                    .with(Capability::Recall)
                    .with(Capability::Revise),
            )
            .build()
            .unwrap(),
    );
    let owner = principal("owner", Grant::owner_default());

    for who in [&restricted, &owner] {
        let revise = policy.permit::<Revise>(who, &()).unwrap();
        for scope in [
            FactScope::Personal,
            FactScope::Space(v_a.clone()),
            FactScope::Space(vid("b")),
        ] {
            assert_eq!(
                revise.authorize_target(&scope).err(),
                policy.permit::<Propose>(who, &scope).err(),
                "{scope:?}"
            );
        }
    }
    assert_eq!(
        policy
            .permit::<Revise>(&restricted, &())
            .unwrap()
            .authorize_target(&FactScope::Personal),
        Err(Denied::NoWriteAccess)
    );
}

#[test]
fn an_action_is_on_offer_only_if_some_target_of_it_would_be_permitted() {
    let policy = Policy::new();
    let v_a = vid("a");

    let owner = principal("owner", Grant::owner_default());
    assert!(policy.could_permit::<Search>(&owner));
    assert!(policy.could_permit::<Propose>(&owner));
    assert!(policy.could_permit::<Revise>(&owner));
    assert!(!policy.could_permit::<Sync>(&owner), "not in the grant");

    // One vault is enough, though neither unfiled nor personal writes are covered.
    let spoke = principal(
        "spoke",
        Grant::spoke_write_only(VaultSelector::only([v_a.clone()])),
    );
    assert!(policy.could_permit::<Import>(&spoke));
    assert!(policy.could_permit::<Propose>(&spoke));
    assert!(!policy.could_permit::<Search>(&spoke));
    assert!(!policy.could_permit::<Revise>(&spoke));

    let nowhere_to_write = principal(
        "nowhere",
        Grant::builder()
            .read_vaults(VaultSelector::only([v_a]))
            .read_ceiling(Some(GrantableSensitivity::PERSONAL))
            .write_vaults(VaultSelector::none())
            .capabilities(
                CapabilitySet::single(Capability::Import)
                    .with(Capability::Propose)
                    .with(Capability::Recall)
                    .with(Capability::Revise),
            )
            .build()
            .unwrap(),
    );
    assert!(policy.could_permit::<Recall>(&nowhere_to_write));
    assert!(!policy.could_permit::<Import>(&nowhere_to_write));
    assert!(!policy.could_permit::<Propose>(&nowhere_to_write));
    assert!(!policy.could_permit::<Revise>(&nowhere_to_write));

    let personal_only = principal(
        "personal-only",
        Grant::builder()
            .read_vaults(VaultSelector::none())
            .read_ceiling(Some(GrantableSensitivity::PERSONAL))
            .include_personal_memory(true)
            .capabilities(CapabilitySet::read_only())
            .build()
            .unwrap(),
    );
    assert!(policy.could_permit::<Recall>(&personal_only));
    assert!(!policy.could_permit::<Search>(&personal_only));
    assert!(!policy.could_permit::<Read>(&personal_only));
}

#[test]
fn manifest_query_bounds_and_vault_summary_reject_restricted() {
    assert_eq!(
        ManifestQuery::new(VaultSelector::all())
            .with_limit(0)
            .validate(),
        Err(QueryValidationError::ZeroLimit)
    );
    assert_eq!(
        ManifestQuery::new(VaultSelector::all())
            .with_limit(MAX_MANIFEST_LIMIT + 1)
            .validate(),
        Err(QueryValidationError::LimitTooLarge {
            requested: MAX_MANIFEST_LIMIT + 1,
            max: MAX_MANIFEST_LIMIT,
        })
    );
    assert!(ManifestQuery::new(VaultSelector::all())
        .with_limit(MAX_MANIFEST_LIMIT)
        .validate()
        .is_ok());

    let valid_json = r#"{"id":"v-1","name":"Notes","sensitivity":"personal"}"#;
    let parsed: VaultSummary = serde_json::from_str(valid_json).unwrap();
    assert_eq!(parsed.sensitivity, GrantableSensitivity::PERSONAL);

    let restricted_json = r#"{"id":"v-2","name":"Secrets","sensitivity":"restricted"}"#;
    assert!(serde_json::from_str::<VaultSummary>(restricted_json).is_err());
}

#[test]
fn permit_read_scope_is_minted_by_policy_for_every_action_kind() {
    let policy = Policy::new();
    let v_read = vid("read-space");
    let v_write = vid("write-space");

    // Read action: read_scope mirrors scope (including narrowed personal memory flag).
    let owner = principal("owner", Grant::owner_default());
    let search_all = policy
        .permit::<Search>(&owner, &VaultSelector::all())
        .unwrap();
    assert_eq!(search_all.read_scope(), Some(search_all.scope()));
    let search_narrow = policy
        .permit::<Search>(&owner, &VaultSelector::only([v_read.clone()]))
        .unwrap();
    assert_eq!(search_narrow.read_scope(), Some(search_narrow.scope()));
    assert!(!search_narrow
        .read_scope()
        .unwrap()
        .include_personal_memory());

    // Write-only spoke (read_ceiling = None): read_scope is None on Propose and Import.
    let spoke = principal(
        "spoke",
        Grant::spoke_write_only(VaultSelector::only([v_write.clone()])),
    );
    let import_permit = policy
        .permit::<Import>(&spoke, &ImportTarget::Vault(v_write.clone()))
        .unwrap();
    assert_eq!(import_permit.read_scope(), None);
    let propose_spoke = policy
        .permit::<Propose>(&spoke, &FactScope::Space(v_write.clone()))
        .unwrap();
    assert_eq!(propose_spoke.read_scope(), None);

    // Propose with read_ceiling: scope is WriteScope, read_scope carries read grant.
    let dual = principal(
        "dual",
        Grant::builder()
            .read_vaults(VaultSelector::only([v_read.clone()]))
            .read_ceiling(Some(GrantableSensitivity::PERSONAL))
            .write_vaults(VaultSelector::only([v_write.clone()]))
            .capabilities(
                CapabilitySet::single(Capability::Propose)
                    .with(Capability::Recall)
                    .with(Capability::Revise),
            )
            .build()
            .unwrap(),
    );
    let propose_dual = policy
        .permit::<Propose>(&dual, &FactScope::Space(v_write.clone()))
        .unwrap();
    assert_eq!(
        propose_dual.scope().vaults(),
        &VaultSelector::only([v_write.clone()])
    );
    let propose_rs = propose_dual.read_scope().unwrap();
    assert_eq!(propose_rs.vaults(), &VaultSelector::only([v_read.clone()]));
    assert_eq!(
        propose_rs.read_ceiling(),
        Some(GrantableSensitivity::PERSONAL)
    );

    // Revise: scope carries write_vaults, read_scope carries distinct read_vaults.
    let revise_dual = policy.permit::<Revise>(&dual, &()).unwrap();
    assert_eq!(
        revise_dual.scope().vaults(),
        &VaultSelector::only([v_write])
    );
    let revise_rs = revise_dual.read_scope().unwrap();
    assert_eq!(revise_rs.vaults(), &VaultSelector::only([v_read]));
    assert_eq!(
        revise_rs.read_ceiling(),
        Some(GrantableSensitivity::PERSONAL)
    );
}

#[test]
fn sync_capability_is_separate_from_read_and_write_presets() {
    assert!(
        !Grant::read_only(VaultSelector::all(), GrantableSensitivity::PERSONAL)
            .capabilities()
            .contains(Capability::Sync)
    );
    assert!(!Grant::owner_default()
        .capabilities()
        .contains(Capability::Sync));
    assert!(!Grant::builder_default()
        .capabilities()
        .contains(Capability::Sync));
    assert!(!Grant::spoke_write_only(VaultSelector::all())
        .capabilities()
        .contains(Capability::Sync));

    let spoke_sync_grant = Grant::spoke_sync(
        VaultSelector::all(),
        GrantableSensitivity::SENSITIVE,
        VaultSelector::all(),
    );
    assert!(spoke_sync_grant.capabilities().contains(Capability::Sync));
    assert!(spoke_sync_grant.capabilities().contains(Capability::Import));
    assert!(spoke_sync_grant
        .capabilities()
        .contains(Capability::Propose));
    assert!(!spoke_sync_grant.capabilities().contains(Capability::Search));
    assert!(!spoke_sync_grant.capabilities().contains(Capability::Read));
    assert!(!spoke_sync_grant.capabilities().contains(Capability::Recall));
    assert!(!spoke_sync_grant.capabilities().contains(Capability::Revise));
    assert!(spoke_sync_grant.include_personal_memory());

    let policy = Policy::new();
    let owner = principal("owner", Grant::owner_default());
    assert_eq!(
        policy.permit::<Sync>(&owner, &VaultSelector::all()).err(),
        Some(Denied::MissingCapability(Capability::Sync))
    );
    let sync_caller = principal("sync-spoke", spoke_sync_grant);
    let permit = policy
        .permit::<Sync>(&sync_caller, &VaultSelector::all())
        .unwrap();
    assert_eq!(
        permit.scope().read_ceiling(),
        Some(GrantableSensitivity::SENSITIVE)
    );
    assert!(permit.scope().include_personal_memory());
    assert_eq!(
        policy
            .permit::<Search>(&sync_caller, &VaultSelector::all())
            .err(),
        Some(Denied::MissingCapability(Capability::Search))
    );

    assert_eq!(Capability::from_str("sync").unwrap(), Capability::Sync);
    assert_eq!(Capability::Sync.as_str(), "sync");
    assert_eq!(
        MemorySyncStatus::from_str("forgotten").unwrap(),
        MemorySyncStatus::Forgotten
    );
    assert_eq!(
        MemorySyncStatus::from_str("resolved").unwrap(),
        MemorySyncStatus::Resolved
    );
    assert_eq!(
        serde_json::to_string(&MemorySyncStatus::Resolved).unwrap(),
        "\"resolved\""
    );
    assert_eq!(
        serde_json::to_string(&MemorySyncStatus::Superseded).unwrap(),
        "\"superseded\""
    );
    assert_eq!(
        MemorySyncQuery::new(VaultSelector::all())
            .with_limit(0)
            .validate(),
        Err(QueryValidationError::ZeroLimit)
    );
    assert_eq!(
        MemorySyncQuery::new(VaultSelector::all())
            .with_limit(MAX_MEMORY_SYNC_LIMIT + 1)
            .validate(),
        Err(QueryValidationError::LimitTooLarge {
            requested: MAX_MEMORY_SYNC_LIMIT + 1,
            max: MAX_MEMORY_SYNC_LIMIT,
        })
    );
    assert!(MemorySyncQuery::new(VaultSelector::all())
        .with_limit(MAX_MEMORY_SYNC_LIMIT)
        .validate()
        .is_ok());
}

#[test]
fn withdraw_action_accepts_propose_or_revise_and_rejects_read_only() {
    let policy = Policy::new();
    let v_a = vid("a");

    let propose_only = principal(
        "propose-only",
        Grant::builder()
            .write_vaults(VaultSelector::only([v_a.clone()]))
            .capabilities(CapabilitySet::single(Capability::Propose))
            .build()
            .unwrap(),
    );
    let p1 = policy.permit::<Withdraw>(&propose_only, &()).unwrap();
    assert_eq!(p1.scope().vaults(), &VaultSelector::only([v_a.clone()]));

    // A Recall | Revise client without Propose can withdraw its own revision proposals.
    let revise_only = principal(
        "revise-only",
        Grant::builder()
            .read_vaults(VaultSelector::only([v_a.clone()]))
            .read_ceiling(Some(GrantableSensitivity::PERSONAL))
            .write_vaults(VaultSelector::only([v_a.clone()]))
            .capabilities(CapabilitySet::single(Capability::Recall).with(Capability::Revise))
            .build()
            .unwrap(),
    );
    let p2 = policy.permit::<Withdraw>(&revise_only, &()).unwrap();
    assert_eq!(p2.scope().vaults(), &VaultSelector::only([v_a]));

    let read_only = principal(
        "read-only",
        Grant::read_only(VaultSelector::all(), GrantableSensitivity::PERSONAL),
    );
    assert_eq!(
        policy.permit::<Withdraw>(&read_only, &()).err(),
        Some(Denied::MissingCapability(Capability::Propose))
    );

    let no_write_vaults = principal(
        "revise-no-vaults",
        Grant::builder()
            .write_vaults(VaultSelector::none())
            .capabilities(CapabilitySet::single(Capability::Revise))
            .build()
            .unwrap(),
    );
    assert_eq!(
        policy.permit::<Withdraw>(&no_write_vaults, &()).err(),
        Some(Denied::NoWriteAccess)
    );
}

#[test]
fn policy_rejects_empty_read_vault_sets_except_personal_only_recall() {
    let policy = Policy::new();
    let personal_only = principal(
        "personal-only",
        Grant::builder()
            .read_vaults(VaultSelector::none())
            .read_ceiling(Some(GrantableSensitivity::PERSONAL))
            .include_personal_memory(true)
            .capabilities(CapabilitySet::read_only())
            .build()
            .unwrap(),
    );

    // Search and Read operate on vaults only, so empty read_vaults is rejected even with personal memory.
    assert_eq!(
        policy
            .permit::<Search>(&personal_only, &VaultSelector::all())
            .err(),
        Some(Denied::NoReadAccess)
    );
    assert_eq!(
        policy
            .permit::<Read>(&personal_only, &VaultSelector::all())
            .err(),
        Some(Denied::NoReadAccess)
    );

    // Recall with All succeeds because include_personal_memory is true.
    let recall_permit = policy
        .permit::<Recall>(&personal_only, &VaultSelector::all())
        .unwrap();
    assert!(recall_permit.scope().vaults().is_empty());
    assert!(recall_permit.scope().include_personal_memory());

    // Recall with VaultSelector::none() disables personal memory -> rejected.
    assert_eq!(
        policy
            .permit::<Recall>(&personal_only, &VaultSelector::none())
            .err(),
        Some(Denied::NoReadAccess)
    );
}
