use lattice_core::application::ports::git_repository::{LineEnding, ReadLimits};
use lattice_core::domain::git_review::{CommitId, ObjectFormat};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;

const LIMITS: ReadLimits = ReadLimits { max_bytes: 64 };

fn id() -> BlobId {
    BlobId::parse(&"7".repeat(40)).unwrap()
}

#[test]
fn git_hashes_a_blob_as_git_does() {
    assert_eq!(
        git_blob_id(b"hello\n", ObjectFormat::Sha1)
            .unwrap()
            .as_str(),
        "ce013625030ba8dba906f756967f9e9ca394464a"
    );
    assert_eq!(
        git_blob_id(b"", ObjectFormat::Sha1).unwrap().as_str(),
        "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391"
    );
    assert_eq!(
        git_blob_id(b"", ObjectFormat::Sha256).unwrap().as_str(),
        "473a0f4c3be8a93681a267e3b1e9a7dcda1185436fe141f7749120a303721813"
    );
    let wide = git_blob_id(b"hello\n", ObjectFormat::Sha256).unwrap();
    assert_eq!(wide.as_str().len(), 64);
    assert_eq!(wide.format(), ObjectFormat::Sha256);
}

#[test]
fn text_is_kept_verbatim_with_its_line_endings() {
    let text = FileText::decode(b"one\ntwo\n", None, &LIMITS, id());
    assert_eq!(text.text.as_deref(), Some("one\ntwo\n"));
    assert_eq!((text.line_count, text.size), (2, 8));
    assert_eq!(text.line_ending, LineEnding::Lf);
    assert!(!text.binary && !text.too_large && !text.lossy);
}

#[test]
fn line_endings_are_lf_crlf_or_mixed() {
    assert_eq!(
        FileText::decode(b"no break", None, &LIMITS, id()).line_ending,
        LineEnding::Lf
    );
    assert_eq!(
        FileText::decode(b"a\r\nb\r\n", None, &LIMITS, id()).line_ending,
        LineEnding::CrLf
    );
    assert_eq!(
        FileText::decode(b"a\r\nb\n", None, &LIMITS, id()).line_ending,
        LineEnding::Mixed
    );
    // The text keeps its carriage returns; lines are counted without them.
    let crlf = FileText::decode(b"a\r\nb\r\n", None, &LIMITS, id());
    assert_eq!(crlf.text.as_deref(), Some("a\r\nb\r\n"));
    assert_eq!(crlf.line_count, 2);
}

#[test]
fn a_byte_order_mark_is_stripped_but_counted_in_the_size() {
    let text = FileText::decode(b"\xEF\xBB\xBFhi\n", None, &LIMITS, id());
    assert_eq!(text.text.as_deref(), Some("hi\n"));
    assert_eq!(text.size, 6);
    assert!(!text.lossy);
}

#[test]
fn text_that_is_not_utf8_is_decoded_lossily_and_flagged() {
    let text = FileText::decode(b"caf\xE9\n", None, &LIMITS, id());
    assert!(text.lossy);
    assert_eq!(text.text.as_deref(), Some("caf\u{FFFD}\n"));
}

#[test]
fn a_nul_in_the_first_8_kib_is_binary_and_has_no_text() {
    let text = FileText::decode(b"PNG\0data", None, &LIMITS, id());
    assert!(text.binary);
    assert_eq!(text.text, None);
    assert_eq!(text.size, 8);
    // A NUL past the sniffed range is not looked for.
    let mut late = vec![b'a'; FileText::BINARY_SNIFF_BYTES];
    late.push(0);
    let roomy = ReadLimits { max_bytes: 1 << 20 };
    assert!(!FileText::decode(&late, None, &roomy, id()).binary);
}

#[test]
fn past_the_limit_there_is_no_text_and_the_true_size_is_kept_when_known() {
    let big = vec![b'a'; 65];
    let cut = FileText::decode(&big, None, &LIMITS, id());
    assert!(cut.too_large && cut.text.is_none());
    assert_eq!(cut.size, 65, "at least what was read");
    let known = FileText::decode(&big, Some(9_000), &LIMITS, id());
    assert!(known.too_large);
    assert_eq!(known.size, 9_000);
    // A file exactly at the limit still reads.
    let exact = FileText::decode(&[b'a'; 64], None, &LIMITS, id());
    assert!(!exact.too_large && exact.text.is_some());
}

#[test]
fn a_large_binary_file_is_both() {
    let mut big = vec![b'a'; 65];
    big[3] = 0;
    let text = FileText::decode(&big, None, &LIMITS, id());
    assert!(text.binary && text.too_large);
}

#[test]
fn an_empty_file_is_empty_text() {
    let text = FileText::decode(b"", None, &LIMITS, id());
    assert_eq!(text.text.as_deref(), Some(""));
    assert_eq!((text.line_count, text.size), (0, 0));
}

#[test]
fn what_was_read_carries_its_id_whatever_became_of_its_text() {
    let named = BlobId::parse(&"9".repeat(40)).unwrap();
    for bytes in [&b"text\n"[..], &b"PNG\0"[..], &[b'x'; 100][..]] {
        assert_eq!(
            FileText::decode(bytes, None, &LIMITS, named.clone()).id,
            named
        );
    }
}

fn key_for(host: &str, path: &str) -> ContentKey {
    ContentKey {
        host: host.into(),
        project: "acme/widgets".into(),
        commit: CommitId::parse(&"c".repeat(40)).unwrap(),
        path: path.into(),
    }
}

#[test]
fn a_file_only_partly_read_gets_an_id_that_is_its_own_and_no_objects() {
    let key = key_for("github.test", "src/a.rs");
    let id = unread_id(&key, 5_000).unwrap();
    assert_eq!(id, unread_id(&key, 5_000).unwrap(), "stable");
    assert_ne!(id, unread_id(&key, 5_001).unwrap());
    assert_ne!(
        id,
        unread_id(&key_for("github.test", "src/b.rs"), 5_000).unwrap()
    );
    assert_ne!(
        id,
        unread_id(&key_for("gitlab.test", "src/a.rs"), 5_000).unwrap()
    );
    let mut other_commit = key.clone();
    other_commit.commit = CommitId::parse(&"d".repeat(40)).unwrap();
    assert_ne!(id, unread_id(&other_commit, 5_000).unwrap());
    // It is not the id git would give any text that spells out its preimage.
    let spelled = format!(
        "{}\0{}\0{}\0{}\0{}",
        key.host, key.project, key.commit, key.path, 5_000
    );
    assert_ne!(
        id,
        git_blob_id(spelled.as_bytes(), ObjectFormat::Sha1).unwrap()
    );
    // In the repository's own object format.
    let mut wide = key;
    wide.commit = CommitId::parse(&"c".repeat(64)).unwrap();
    assert_eq!(unread_id(&wide, 1).unwrap().format(), ObjectFormat::Sha256);
}

struct Fixed;

#[async_trait::async_trait]
impl crate::TokenSource for Fixed {
    async fn token(
        &self,
        _host: &lattice_core::domain::git_review::ForgeHost,
    ) -> lattice_core::shared::error::Result<Option<String>> {
        Ok(Some("token".to_owned()))
    }
}

fn client_for(server: &MockServer) -> ApiClient {
    ApiClient::new(
        lattice_core::domain::git_review::ForgeHost::parse("github.test").unwrap(),
        lattice_core::domain::git_review::ForgeKind::GitHub,
        &server.uri(),
        false,
        Arc::new(Fixed),
        crate::Pacing {
            write_gap: std::time::Duration::ZERO,
            max_wait: std::time::Duration::from_secs(1),
        },
    )
    .unwrap()
}

async fn serve(server: &MockServer, bytes: Vec<u8>) {
    Mock::given(method("GET"))
        .and(path("/file"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes))
        .mount(server)
        .await;
}

#[tokio::test]
async fn a_whole_file_is_identified_by_gits_hash_of_it_and_kept() {
    let server = MockServer::start().await;
    serve(&server, b"hello\n".to_vec()).await;
    let client = client_for(&server);
    let dir = tempfile::tempdir().unwrap();
    let cache = Arc::new(ContentCache::new(dir.path().to_path_buf(), 1 << 20));
    let url = client.url(&["file"]).unwrap();
    let limits = ReadLimits { max_bytes: 1_000 };
    let key = key_for("github.test", "a.txt");
    let first = read_text(
        &client,
        &cache,
        key.clone(),
        url.clone(),
        "application/octet-stream",
        &limits,
    )
    .await
    .unwrap();
    assert_eq!(
        first.id.as_str(),
        "ce013625030ba8dba906f756967f9e9ca394464a"
    );
    // The second read comes from the cache, with the same id.
    let second = read_text(
        &client,
        &cache,
        key,
        url,
        "application/octet-stream",
        &limits,
    )
    .await
    .unwrap();
    assert_eq!(second, first);
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

#[tokio::test]
async fn a_file_over_the_limit_is_not_kept_and_has_the_unread_id() {
    let server = MockServer::start().await;
    serve(&server, vec![b'x'; 500]).await;
    let client = client_for(&server);
    let dir = tempfile::tempdir().unwrap();
    let cache = Arc::new(ContentCache::new(dir.path().to_path_buf(), 1 << 20));
    let url = client.url(&["file"]).unwrap();
    let key = key_for("github.test", "big.txt");
    let limits = ReadLimits { max_bytes: 100 };
    let read = read_text(
        &client,
        &cache,
        key.clone(),
        url.clone(),
        "application/octet-stream",
        &limits,
    )
    .await
    .unwrap();
    assert!(read.too_large && read.text.is_none());
    assert_eq!(read.size, 500);
    assert_eq!(read.id, unread_id(&key, 500).unwrap());
    // Nothing was kept, so reading it again asks again, and a larger limit
    // reads all of it under git's own id.
    let again = read_text(
        &client,
        &cache,
        key.clone(),
        url,
        "application/octet-stream",
        &ReadLimits { max_bytes: 1_000 },
    )
    .await
    .unwrap();
    assert!(!again.too_large);
    assert_eq!(
        again.id,
        git_blob_id(&[b'x'; 500], ObjectFormat::Sha1).unwrap()
    );
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
}

#[tokio::test]
async fn a_project_of_another_host_is_refused_and_nothing_is_sent() {
    let server = MockServer::start().await;
    serve(&server, b"secret\n".to_vec()).await;
    let client = client_for(&server);
    let dir = tempfile::tempdir().unwrap();
    let cache = Arc::new(ContentCache::new(dir.path().to_path_buf(), 1 << 20));
    let url = client.url(&["file"]).unwrap();
    let error = read_text(
        &client,
        &cache,
        key_for("gitlab.test", "a.txt"),
        url,
        "application/octet-stream",
        &LIMITS,
    )
    .await
    .unwrap_err();
    assert!(error.to_string().contains("gitlab.test"), "{error}");
    assert!(server.received_requests().await.unwrap().is_empty());
    assert!(
        !dir.path().join("blobs").exists(),
        "nothing was cached under the other host"
    );
}
