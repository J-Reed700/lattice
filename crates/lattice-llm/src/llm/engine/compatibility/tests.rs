use super::*;
use wiremock::{
    matchers::{header, method, path},
    Mock, MockServer, ResponseTemplate,
};

fn push_string(buf: &mut Vec<u8>, value: &str) {
    buf.extend((value.len() as u64).to_le_bytes());
    buf.extend(value.as_bytes());
}

fn gguf(architecture: &str) -> Vec<u8> {
    gguf_with_tensor(architecture, "blk.0.attn_norm.weight", &[64], 0, 0, &[])
}

fn gguf_with_tensor(
    architecture: &str,
    tensor_name: &str,
    dims: &[u64],
    tensor_type: u32,
    offset: u64,
    extra_str_kvs: &[(&str, &str)],
) -> Vec<u8> {
    gguf_custom(
        Some(architecture),
        tensor_name,
        dims,
        tensor_type,
        offset,
        extra_str_kvs,
        &[],
    )
}

fn gguf_custom(
    architecture: Option<&str>,
    tensor_name: &str,
    dims: &[u64],
    tensor_type: u32,
    offset: u64,
    extra_str_kvs: &[(&str, &str)],
    extra_u32_kvs: &[(&str, u32)],
) -> Vec<u8> {
    let kv_count =
        u64::from(architecture.is_some()) + extra_str_kvs.len() as u64 + extra_u32_kvs.len() as u64;
    let mut data = b"GGUF".to_vec();
    data.extend(3u32.to_le_bytes());
    data.extend(1u64.to_le_bytes()); // 1 tensor
    data.extend(kv_count.to_le_bytes());
    if let Some(arch) = architecture {
        push_string(&mut data, "general.architecture");
        data.extend(value_type::STRING.to_le_bytes());
        push_string(&mut data, arch);
    }
    for (k, v) in extra_str_kvs {
        push_string(&mut data, k);
        data.extend(value_type::STRING.to_le_bytes());
        push_string(&mut data, v);
    }
    for (k, v) in extra_u32_kvs {
        push_string(&mut data, k);
        data.extend(value_type::UINT32.to_le_bytes());
        data.extend(v.to_le_bytes());
    }
    push_string(&mut data, tensor_name);
    data.extend((dims.len() as u32).to_le_bytes());
    for &d in dims {
        data.extend(d.to_le_bytes());
    }
    data.extend(tensor_type.to_le_bytes());
    data.extend(offset.to_le_bytes());
    data
}

#[test]
fn manifest_matches_the_engine_pin() {
    let lock = include_str!("../../../../../lattice-desktop/scripts/llama-server.lock");
    let tag = lock
        .lines()
        .find_map(|line| line.strip_prefix("llama_cpp_tag "))
        .unwrap();
    assert_eq!(
        lattice_core::domain::models::llm_architecture::PINNED_ENGINE_ARCHITECTURES
            .lines()
            .nth(1),
        Some(tag)
    );
    assert!(check_architecture("llama").is_ok());
    assert!(check_architecture("future-unknown-family").is_err());
    assert!(check_architecture("dflash").is_err());
    assert!(check_architecture("eagle3").is_err());
}

/// A failed request says why it failed, and never repeats the URL: a
/// signed CDN link carries a credential that must not reach a log or the
/// error dialog.
#[tokio::test]
async fn a_failed_request_names_its_cause_and_never_the_signed_url() {
    let closed_port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let url = format!("http://127.0.0.1:{closed_port}/model.gguf?X-Amz-Signature=signed-secret");

    let message = check_download(&url, None).await.unwrap_err().to_string();

    assert!(message.to_lowercase().contains("connect"), "{message}");
    assert!(!message.contains("signed-secret"), "{message}");
}

#[tokio::test]
async fn inspects_the_exact_file_with_range_and_auth_before_accepting_it() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/selected.gguf"))
        .and(header(
            "range",
            format!("bytes=0-{}", INITIAL_HEADER_RANGE_BYTES - 1),
        ))
        .and(header("authorization", "Bearer test-token"))
        .respond_with(ResponseTemplate::new(206).set_body_bytes(gguf("llama")))
        .expect(1)
        .mount(&server)
        .await;
    check_download(
        &format!("{}/selected.gguf", server.uri()),
        Some("test-token"),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn verifies_large_vocab_gguf_header_exceeding_sixteen_mib_via_progressive_range_reads() {
    struct RangeResponder(std::sync::Arc<Vec<u8>>);

    impl wiremock::Respond for RangeResponder {
        fn respond(&self, request: &wiremock::Request) -> ResponseTemplate {
            let total = self.0.len();
            let range = request
                .headers
                .get("range")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.strip_prefix("bytes="))
                .and_then(|v| v.split_once('-'))
                .and_then(|(s, e)| Some((s.parse::<usize>().ok()?, e.parse::<usize>().ok()?)));
            let Some((start, end)) = range.filter(|(s, _)| *s < total) else {
                return ResponseTemplate::new(416);
            };
            let clamped_end = end.min(total - 1);
            ResponseTemplate::new(206)
                .insert_header(
                    "content-range",
                    format!("bytes {start}-{clamped_end}/{total}").as_str(),
                )
                .set_body_bytes(self.0[start..=clamped_end].to_vec())
        }
    }

    // Build a valid ~18 MiB GGUF header (exceeding the initial 16 MiB window)
    // followed by dummy weight payload bytes.
    let large_vocab_blob = "v".repeat(17 * 1024 * 1024);
    let mut artifact = gguf_with_tensor(
        "qwen35",
        "blk.0.attn_norm.weight",
        &[64],
        0,
        0,
        &[("tokenizer.chat_template", &large_vocab_blob)],
    );
    let header_bytes = artifact.len();
    assert!(header_bytes > INITIAL_HEADER_RANGE_BYTES);
    artifact.resize(header_bytes + 4096, 0);

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/large-header.gguf"))
        .respond_with(RangeResponder(std::sync::Arc::new(artifact)))
        .mount(&server)
        .await;

    check_download(&format!("{}/large-header.gguf", server.uri()), None)
        .await
        .expect("GGUF header >16 MiB should verify via progressive Range reads");

    let received = server.received_requests().await.unwrap();
    assert_eq!(received.len(), 2);
    assert_eq!(
        received[0].headers.get("range").unwrap().to_str().unwrap(),
        format!("bytes=0-{}", INITIAL_HEADER_RANGE_BYTES - 1)
    );
    assert_eq!(
        received[1].headers.get("range").unwrap().to_str().unwrap(),
        format!(
            "bytes={}-{}",
            INITIAL_HEADER_RANGE_BYTES,
            32 * 1024 * 1024 - 1
        )
    );
}

#[tokio::test]
async fn check_download_strips_auth_on_untrusted_redirect_and_forwards_on_same_origin() {
    let source = MockServer::start().await;
    let untrusted = MockServer::start().await;

    // Same-origin redirect keeps Authorization.
    Mock::given(method("GET"))
        .and(path("/redirect-same"))
        .and(header("authorization", "Bearer test-token"))
        .respond_with(ResponseTemplate::new(302).insert_header("location", "/target-same"))
        .expect(1)
        .mount(&source)
        .await;
    Mock::given(method("GET"))
        .and(path("/target-same"))
        .and(header("authorization", "Bearer test-token"))
        .respond_with(ResponseTemplate::new(206).set_body_bytes(gguf("llama")))
        .expect(1)
        .mount(&source)
        .await;
    check_download(
        &format!("{}/redirect-same", source.uri()),
        Some("test-token"),
    )
    .await
    .unwrap();

    // Cross-origin untrusted redirect strips Authorization.
    Mock::given(method("GET"))
        .and(path("/redirect-ext"))
        .and(header("authorization", "Bearer test-token"))
        .respond_with(
            ResponseTemplate::new(302)
                .insert_header("location", format!("{}/target-ext", untrusted.uri())),
        )
        .expect(1)
        .mount(&source)
        .await;
    Mock::given(method("GET"))
        .and(path("/target-ext"))
        .and(wiremock::matchers::header_exists("authorization"))
        .respond_with(ResponseTemplate::new(400))
        .expect(0)
        .mount(&untrusted)
        .await;
    Mock::given(method("GET"))
        .and(path("/target-ext"))
        .respond_with(ResponseTemplate::new(206).set_body_bytes(gguf("llama")))
        .expect(1)
        .mount(&untrusted)
        .await;
    check_download(
        &format!("{}/redirect-ext", source.uri()),
        Some("test-token"),
    )
    .await
    .unwrap();

    assert!(may_forward_authorization(
        "https://hf.co./org/repo/resolve/main/m.gguf",
        "https://huggingface.co/org/repo/resolve/main/m.gguf"
    ));
    assert!(!may_forward_authorization(
        "https://huggingface.co/org/repo/resolve/main/m.gguf",
        "https://cdn-lfs.hf.co/bucket/m.gguf"
    ));
    assert!(!may_forward_authorization(
        "https://huggingface.co/org/repo/resolve/main/m.gguf",
        "https://cas-bridge.xethub.hf.co/bucket/m.gguf?token=abc"
    ));
    assert!(!may_forward_authorization(
        "https://huggingface.co/org/repo/resolve/main/m.gguf",
        "https://huggingface.co/blobs/m.gguf?X-Amz-Signature=abc"
    ));
    assert!(!may_forward_authorization(
        "https://huggingface.co/org/repo/resolve/main/m.gguf",
        "https://s3.amazonaws.com/bucket/m.gguf"
    ));
    assert!(!may_forward_authorization(
        "https://huggingface.co/org/repo/resolve/main/m.gguf",
        "http://cdn-lfs.hf.co/bucket/m.gguf"
    ));
}

#[tokio::test]
async fn rejects_unsupported_or_missing_architecture_even_if_range_is_ignored() {
    let server = MockServer::start().await;
    for (file, body) in [
        ("unknown", gguf("future-unknown-family")),
        ("invalid", b"not GGUF".to_vec()),
    ] {
        Mock::given(path(format!("/{file}")))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body))
            .mount(&server)
            .await;
        let error = check_download(&format!("{}/{file}", server.uri()), None)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("not downloaded"));
    }
}

#[test]
fn rejects_fork_only_quantizations_hadamard_metadata_and_draft_heads() {
    // PrismML PQ2_0 custom ggml_type = 142
    let pq2 = gguf_with_tensor("qwen35", "output.weight", &[5120, 248320], 142, 0, &[]);
    assert!(matches!(
        inspect_prefix(&pq2),
        PrefixVerdict::Rejected(err) if err.to_string().contains("ggml_type 142")
    ));

    // Hadamard rotation metadata even on standard F16 tensor
    let hadamard = gguf_with_tensor(
        "qwen35",
        "blk.0.attn_norm.weight",
        &[64],
        1,
        0,
        &[(
            "prism.hadamard.transform",
            "normalized-sylvester-walsh-hadamard",
        )],
    );
    assert!(matches!(
        inspect_prefix(&hadamard),
        PrefixVerdict::Rejected(err) if err.to_string().contains("prism.hadamard")
    ));

    // Non-model GGUF (imatrix)
    let imatrix = gguf_with_tensor(
        "qwen35",
        "blk.0.attn_norm.weight",
        &[64],
        0,
        0,
        &[("general.type", "imatrix")],
    );
    assert!(matches!(
        inspect_prefix(&imatrix),
        PrefixVerdict::Rejected(err) if err.to_string().contains("imatrix")
    ));

    // Standalone MTP draft file with only blk.64.* and no blk.0.*
    let mtp_only = gguf_with_tensor("qwen35", "blk.64.attn_norm.weight", &[64], 0, 0, &[]);
    assert!(matches!(
        inspect_prefix(&mtp_only),
        PrefixVerdict::Rejected(err) if err.to_string().contains("blk.0.*")
    ));
}

#[test]
fn rejects_mismatched_tensor_offset_from_fork_redefined_block_size() {
    // Two tensors where tensor 0 is ggml_type 42 (q2_0: 64 elements = 18 bytes, padded to 32)
    // but tensor 1 is placed at offset 64 instead of 32.
    let mut data = b"GGUF".to_vec();
    data.extend(3u32.to_le_bytes());
    data.extend(2u64.to_le_bytes()); // 2 tensors
    data.extend(1u64.to_le_bytes()); // 1 kv
    push_string(&mut data, "general.architecture");
    data.extend(value_type::STRING.to_le_bytes());
    push_string(&mut data, "qwen35");

    push_string(&mut data, "blk.0.attn_q.weight");
    data.extend(1u32.to_le_bytes());
    data.extend(128u64.to_le_bytes()); // 2 blocks of 64 = 36 bytes -> padded to 64 in g64, 34 -> 64 in g128
    data.extend(42u32.to_le_bytes());
    data.extend(0u64.to_le_bytes());

    push_string(&mut data, "blk.0.attn_k.weight");
    data.extend(1u32.to_le_bytes());
    data.extend(64u64.to_le_bytes());
    data.extend(42u32.to_le_bytes());
    data.extend(32u64.to_le_bytes()); // Wrong offset (expected 64)

    assert!(matches!(
        inspect_prefix(&data),
        PrefixVerdict::Rejected(err) if err.to_string().contains("expected 64")
    ));
}

#[test]
fn truncated_headers_never_claim_compatibility() {
    let header = gguf("llama");
    for length in 0..header.len() {
        assert!(
            matches!(inspect_prefix(&header[..length]), PrefixVerdict::Incomplete),
            "prefix of length {length} should be Incomplete"
        );
    }
    assert!(matches!(inspect_prefix(&header), PrefixVerdict::Compatible));
}

#[test]
fn split_gguf_secondary_shards_pass_without_arch_or_blk0_while_still_validating_tensors() {
    // Shard 2 omits general.architecture and blk.0.*, carrying split.no = 1 and blk.20.*.
    let shard2 = gguf_custom(
        None,
        "blk.20.attn_norm.weight",
        &[64],
        0,
        0,
        &[],
        &[("split.no", 1), ("split.count", 3)],
    );
    assert!(matches!(
        inspect_prefix_for(&shard2, GgufRole::SecondaryShard),
        PrefixVerdict::Compatible
    ));
    // Also detected via `split.no > 0` even when caller does not supply a split filename.
    assert!(matches!(
        inspect_prefix_for(&shard2, GgufRole::PrimaryModel),
        PrefixVerdict::Compatible
    ));

    // Secondary shard with unsupported tensor quantization is still rejected.
    let bad_shard2 = gguf_custom(
        None,
        "blk.20.attn_q.weight",
        &[64],
        142,
        0,
        &[],
        &[("split.no", 1), ("split.count", 3)],
    );
    assert!(matches!(
        inspect_prefix_for(&bad_shard2, GgufRole::SecondaryShard),
        PrefixVerdict::Rejected(err) if err.to_string().contains("ggml_type 142")
    ));

    // Shard 1 (split.no = 0) must still declare architecture and blk.0.*.
    let shard1_no_arch = gguf_custom(
        None,
        "blk.0.attn_norm.weight",
        &[64],
        0,
        0,
        &[],
        &[("split.no", 0), ("split.count", 3)],
    );
    assert!(matches!(
        inspect_prefix_for(&shard1_no_arch, GgufRole::PrimaryModel),
        PrefixVerdict::Rejected(err) if err.to_string().contains("architecture")
    ));
    let shard1_no_blk0 = gguf_custom(
        Some("llama"),
        "blk.1.attn_norm.weight",
        &[64],
        0,
        0,
        &[],
        &[("split.no", 0), ("split.count", 3)],
    );
    assert!(matches!(
        inspect_prefix_for(&shard1_no_blk0, GgufRole::PrimaryModel),
        PrefixVerdict::Rejected(err) if err.to_string().contains("blk.0.*")
    ));
    let shard1_valid = gguf_custom(
        Some("llama"),
        "blk.0.attn_norm.weight",
        &[64],
        0,
        0,
        &[],
        &[("split.no", 0), ("split.count", 3)],
    );
    assert!(matches!(
        inspect_prefix_for(&shard1_valid, GgufRole::PrimaryModel),
        PrefixVerdict::Compatible
    ));
}

#[test]
fn mmproj_projector_ggufs_allow_clip_and_sidecar_architectures_without_blk0() {
    let clip_projector = gguf_custom(Some("clip"), "v.blk.0.attn_q.weight", &[64], 1, 0, &[], &[]);
    assert!(matches!(
        inspect_prefix_for(&clip_projector, GgufRole::Projector),
        PrefixVerdict::Compatible
    ));

    // Projector without general.architecture or with a SidecarOnly architecture passes.
    let no_arch_projector = gguf_custom(None, "mm.0.weight", &[64], 1, 0, &[], &[]);
    assert!(matches!(
        inspect_prefix_for(&no_arch_projector, GgufRole::Projector),
        PrefixVerdict::Compatible
    ));

    let sidecar_projector = gguf_custom(
        Some("eagle3"),
        "blk.12.attn_q.weight",
        &[64],
        1,
        0,
        &[],
        &[],
    );
    assert!(matches!(
        inspect_prefix_for(&sidecar_projector, GgufRole::Projector),
        PrefixVerdict::Compatible
    ));
    // Standalone eagle3 (non-projector) is still rejected.
    assert!(matches!(
        inspect_prefix_for(&sidecar_projector, GgufRole::PrimaryModel),
        PrefixVerdict::Rejected(err) if err.to_string().contains("sidecar/codec")
    ));

    // Corrupt tensor type in projector is still rejected.
    let bad_projector = gguf_custom(
        Some("clip"),
        "v.blk.0.attn_q.weight",
        &[64],
        142,
        0,
        &[],
        &[],
    );
    assert!(matches!(
        inspect_prefix_for(&bad_projector, GgufRole::Projector),
        PrefixVerdict::Rejected(err) if err.to_string().contains("ggml_type 142")
    ));
}

#[test]
fn a_header_typed_mmproj_is_a_projector_and_never_a_primary_model() {
    let typed = |architecture, tensor| {
        gguf_custom(
            Some(architecture),
            tensor,
            &[64],
            1,
            0,
            &[("general.type", "mmproj")],
            &[],
        )
    };

    let projector = typed("clip", "v.blk.0.attn_q.weight");
    assert!(matches!(
        inspect_prefix_for(&projector, role_for_filename("mmproj-F16.gguf")),
        PrefixVerdict::Compatible
    ));

    // An architecture and layout a primary model may have: the type refuses it.
    let primary = typed("llama", "blk.0.attn_norm.weight");
    assert!(matches!(
        inspect_prefix(&primary),
        PrefixVerdict::Rejected(err) if err.to_string().contains("'mmproj' artifact")
    ));
}

#[tokio::test]
async fn check_download_for_file_accepts_split_shards_and_projectors_over_http() {
    let server = MockServer::start().await;
    let shard1 = gguf_custom(
        Some("llama"),
        "blk.0.attn_norm.weight",
        &[64],
        0,
        0,
        &[],
        &[("split.no", 0), ("split.count", 2)],
    );
    let shard2 = gguf_custom(
        None,
        "blk.40.attn_norm.weight",
        &[64],
        0,
        0,
        &[],
        &[("split.no", 1), ("split.count", 2)],
    );
    let mmproj = gguf_custom(Some("clip"), "v.blk.0.attn_q.weight", &[64], 1, 0, &[], &[]);

    for (route, body) in [
        ("/blob-1", shard1),
        ("/blob-2", shard2),
        ("/blob-mmproj", mmproj),
    ] {
        Mock::given(method("GET"))
            .and(path(route))
            .respond_with(ResponseTemplate::new(206).set_body_bytes(body))
            .expect(1)
            .mount(&server)
            .await;
    }

    check_download_for_file(
        &format!("{}/blob-1", server.uri()),
        "Llama-405B-Q4_K_M-00001-of-00002.gguf",
        None,
    )
    .await
    .unwrap();
    check_download_for_file(
        &format!("{}/blob-2", server.uri()),
        "Llama-405B-Q4_K_M-00002-of-00002.gguf",
        None,
    )
    .await
    .unwrap();
    check_download_for_file(
        &format!("{}/blob-mmproj", server.uri()),
        "mmproj-F16.gguf",
        None,
    )
    .await
    .unwrap();
}
