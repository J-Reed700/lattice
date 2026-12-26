//! The `SourceFinding` port over the registered finders: plan with the core
//! router, run, fuse, and report every finder's outcome (design §3.3, §3.6).

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use async_trait::async_trait;
use lattice_core::application::contracts::settings::SourcingSettingsDto;
use lattice_core::application::ports::{Budget, SourceFinding};
use lattice_core::application::services::sourcing::{plan, FinderGate};
use lattice_core::domain::provenance::{
    citation_candidates, markdown_links, LinkStanding, OutboundLink,
};
use lattice_core::domain::sourcing::{
    fusion, records_on_owner, FinderDescriptor, FinderHealth, FinderId, FinderOutcome,
    FinderResult, Findings, KeyService, Lead, LeadKind, LinkPlace, Near, Origin, OwnerResolution,
    Reach, SiteHome, SourceNeed, SourcingPolicy, SubjectHint,
};
use lattice_core::shared::error::{AppError, Result};
use url::Url;

use super::cache::ProviderPageCache;
use super::health::HealthBook;
use super::home::SiteHomes;
use super::owner::OwnerResolver;
use super::runner::{Clock, Runner, SystemClock};
use crate::services::finders::{Fetched, FinderEntry, FinderHttp};
use crate::services::identity;
use crate::services::reference_text;
use crate::services::web::MAX_PAGE_BODY_BYTES;

/// What one search found, plus the rewordings it actually ran (the chat
/// tool's output lists them) and the owner resolution if one ran.
pub(crate) struct Search {
    pub findings: Findings,
    pub alternatives_run: Vec<String>,
    pub owner_resolution: Option<OwnerResolution>,
}

/// Routed, fused, budgeted source finding over the registered finders.
/// One per process (held by the web service), so every caller shares the
/// finders' health and the provider-page cache.
pub(crate) struct SourcingService {
    /// The finders in force. Settings → Search & Indexing → Web Sources swaps it whole (`replace`);
    /// a search holds the lineup it started with to the end.
    lineup: parking_lot::RwLock<Arc<Lineup>>,
    health: HealthBook,
    cache: ProviderPageCache,
    clock: Arc<dyn Clock>,
    owner: Option<Arc<OwnerResolver>>,
    http: Option<FinderHttp>,
    /// Where scoped sites live now; without it (tests that script the
    /// finders alone) a scope is searched as asked.
    homes: Option<Arc<SiteHomes>>,
}

/// The registered finders and what gates them: the user's sourcing settings
/// and the services with a key in the keyring.
pub(crate) struct Lineup {
    pub registry: Vec<FinderEntry>,
    pub settings: SourcingSettingsDto,
    pub keys: BTreeSet<KeyService>,
    pub policy: SourcingPolicy,
}

impl Lineup {
    fn new(
        registry: Vec<FinderEntry>,
        settings: SourcingSettingsDto,
        keys: BTreeSet<KeyService>,
    ) -> Self {
        let policy =
            SourcingPolicy::default().with_finder_concurrency(settings.finder_concurrency());
        Self {
            registry,
            settings,
            keys,
            policy,
        }
    }

    pub(crate) fn descriptors(&self) -> Vec<&FinderDescriptor> {
        self.registry.iter().map(FinderEntry::descriptor).collect()
    }
}

impl SourcingService {
    /// The service over `registry`, gated by the user's settings and the
    /// services that have a key in the keyring.
    pub(crate) fn new(
        registry: Vec<FinderEntry>,
        settings: SourcingSettingsDto,
        keys: BTreeSet<KeyService>,
    ) -> Self {
        Self::with_clock(registry, settings, keys, Arc::new(SystemClock))
    }

    pub(crate) fn with_clock(
        registry: Vec<FinderEntry>,
        settings: SourcingSettingsDto,
        keys: BTreeSet<KeyService>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        let lineup = Lineup::new(registry, settings, keys);
        // The breakers' thresholds and the cache's TTLs are the policy's
        // fixed numbers; only the wave concurrency follows the settings, and
        // that is read from the lineup.
        let policy = lineup.policy;
        Self {
            lineup: parking_lot::RwLock::new(Arc::new(lineup)),
            health: HealthBook::new(policy),
            cache: ProviderPageCache::new(policy),
            clock,
            owner: None,
            http: None,
            homes: None,
        }
    }

    /// Re-registers the finders: `registry` built from `settings` and the
    /// keys in the keyring (`keys` names their services). Searches already
    /// running finish on the lineup they started with; every finder's health
    /// and the cached provider pages carry over, keyed by finder id.
    pub(crate) fn replace(
        &self,
        registry: Vec<FinderEntry>,
        settings: SourcingSettingsDto,
        keys: BTreeSet<KeyService>,
    ) {
        *self.lineup.write() = Arc::new(Lineup::new(registry, settings, keys));
    }

    /// The finders in force now.
    pub(crate) fn lineup(&self) -> Arc<Lineup> {
        Arc::clone(&self.lineup.read())
    }

    /// Every registered finder's breaker health, gate aside.
    pub(crate) fn breaker_health(&self, lineup: &Lineup) -> Vec<FinderHealth> {
        self.health.breaker_health(&lineup.descriptors())
    }

    pub(crate) fn with_owner_and_http(
        mut self,
        owner: Arc<OwnerResolver>,
        http: FinderHttp,
    ) -> Self {
        self.owner = Some(owner);
        self.http = Some(http);
        self
    }

    /// Searches keep to scoped sites where `homes` says they live now.
    pub(crate) fn with_site_homes(mut self, homes: Arc<SiteHomes>) -> Self {
        self.homes = Some(homes);
        self
    }

    /// Finds sources for `need`, among the finders in `only` when the caller
    /// names some (the chat tool's `providers`). Errs only when nothing was
    /// found and every finder that applied failed or was skipped, naming
    /// each one's cause.
    ///
    /// A scoped need is searched where its site lives now: every finder runs
    /// on the site's home, and this is the one place a scope is enforced. A
    /// lead is kept when it is on the home or under the name the scope was
    /// asked by, which engines still index and which redirects home.
    pub(crate) async fn find_with(
        &self,
        mut need: SourceNeed,
        budget: Budget,
        only: Option<&[FinderId]>,
    ) -> Result<Search> {
        let site = match (need.scope.take(), &self.homes) {
            (Some(asked), Some(homes)) => Some(homes.of(asked, &budget).await),
            (Some(asked), None) => Some(SiteHome::unmoved(asked)),
            (None, _) => None,
        };
        need.scope = site.as_ref().map(|site| site.home().clone());
        let lineup = self.lineup();
        let entries: Vec<FinderEntry> = lineup
            .registry
            .iter()
            .filter(|entry| only.is_none_or(|ids| ids.contains(&entry.descriptor().id)))
            .cloned()
            .collect();
        let descriptors: Vec<FinderDescriptor> = entries
            .iter()
            .map(|entry| entry.descriptor().clone())
            .collect();
        let refused = self.health.refused(self.clock.now(), budget.remaining());
        let gate = FinderGate {
            settings: &lineup.settings,
            keys: &lineup.keys,
            refused: &refused,
        };
        let plan = plan(&need, &descriptors, &gate);
        let mut owner_resolution: Option<OwnerResolution> = None;
        let mut initial_owner: Option<Origin> = need.scope.clone();
        if initial_owner.is_none() && plan.resolve_owner {
            if let (Some(resolver), Some(subject)) = (&self.owner, &need.subject) {
                let res = resolver.resolve(subject, &budget).await;
                initial_owner = res.origins.first().cloned();
                owner_resolution = Some(res);
            }
        }
        let runner = Runner::new(
            &entries,
            &self.health,
            &self.cache,
            self.clock.as_ref(),
            lineup.policy,
            &need,
            &budget,
            initial_owner,
        );
        let mut report = runner.run(&plan).await;
        // A package named without its registry may be a different package in
        // each one: only the records on the resolved owner's origins are the
        // subject's.
        let unnamed_registry = need
            .package()
            .is_some_and(|package| package.ecosystem.is_none());
        if let Some(res) = owner_resolution.as_ref().filter(|_| unnamed_registry) {
            if !res.origins.is_empty() {
                for step in report
                    .steps
                    .iter_mut()
                    .filter(|step| matches!(step.entry.descriptor().reaches, Reach::Registry(_)))
                {
                    step.leads = records_on_owner(std::mem::take(&mut step.leads), &res.origins);
                }
            }
        }
        if let Some(ref res) = owner_resolution {
            let mut combined = res.outcomes.clone();
            combined.extend(report.outcomes);
            report.outcomes = combined;
        }

        let lists: Vec<fusion::RankedList<'_>> = report
            .steps
            .iter()
            .map(|step| fusion::RankedList {
                finder: &step.entry.descriptor().id,
                wave: step.wave,
                leads: &step.leads,
            })
            .collect();
        let owner_ref = report.owner.as_ref();
        let mut leads = fusion::diversify(
            fusion::rrf(&lists, lineup.policy.rrf_k, owner_ref),
            owner_ref,
        );
        if let Some(site) = &site {
            leads.retain(|lead| site.covers(&lead.url));
        }
        let outcomes = per_finder(report.outcomes);
        if leads.is_empty() && outcomes.iter().all(|outcome| !answered_or_empty(outcome)) {
            return Err(AppError::Network(nothing_answered(&outcomes)));
        }
        Ok(Search {
            findings: Findings {
                leads,
                outcomes,
                exhausted: report.exhausted,
            },
            alternatives_run: report.alternatives_run,
            owner_resolution,
        })
    }
}

fn answered_or_empty(outcome: &FinderOutcome) -> bool {
    matches!(outcome.result, FinderResult::Answered | FinderResult::Empty)
}

/// Every finder's cause, one per line, for the all-failed error.
fn nothing_answered(outcomes: &[FinderOutcome]) -> String {
    if outcomes.is_empty() {
        return "No source finder applies to this search".to_string();
    }
    let lines: Vec<String> = outcomes
        .iter()
        .map(|outcome| match outcome.result.detail() {
            Some(detail) => format!("{}: {} ({detail})", outcome.finder, outcome.result.as_str()),
            None => format!("{}: {}", outcome.finder, outcome.result.as_str()),
        })
        .collect();
    format!(
        "Every search provider failed or was skipped:\n{}",
        lines.join("\n")
    )
}

/// One outcome per finder, in the order finders first settled: its leads
/// across pages and queries, its time, and its result. A failure or skip is
/// never hidden by a page that answered (the latest problem is the one
/// named); otherwise a finder that answered anywhere answered.
fn per_finder(outcomes: Vec<FinderOutcome>) -> Vec<FinderOutcome> {
    let mut order: Vec<FinderId> = Vec::new();
    let mut merged: HashMap<FinderId, FinderOutcome> = HashMap::new();
    for outcome in outcomes {
        match merged.get_mut(&outcome.finder) {
            None => {
                order.push(outcome.finder.clone());
                merged.insert(outcome.finder.clone(), outcome);
            }
            Some(so_far) => {
                so_far.leads.extend(outcome.leads);
                so_far.elapsed = so_far.elapsed.saturating_add(outcome.elapsed);
                so_far.result = merge(&so_far.result, outcome.result);
            }
        }
    }
    order
        .into_iter()
        .filter_map(|finder| merged.remove(&finder))
        .collect()
}

fn merge(so_far: &FinderResult, next: FinderResult) -> FinderResult {
    let is_problem = |result: &FinderResult| {
        matches!(result, FinderResult::Failed(_) | FinderResult::Skipped(_))
    };
    if is_problem(&next) {
        return next;
    }
    if is_problem(so_far) {
        return so_far.clone();
    }
    if matches!(so_far, FinderResult::Answered) {
        return FinderResult::Answered;
    }
    next
}

/// Extracts the leads (`LeadKind::ReferenceOf`) from already-extracted
/// reference markdown of `page_url`, optionally ordered around `near`.
pub(crate) fn leads_from_markdown(
    page_url: &Url,
    markdown: &str,
    near: Option<&Near>,
) -> Vec<Lead> {
    let all_links = markdown_links(markdown);
    // Links back into the page or onto its publisher's other pages are not
    // its references.
    let citing: Vec<_> = lattice_core::domain::provenance::Origin::of_url(page_url.as_str())
        .map(|origin| vec![origin.key])
        .unwrap_or_default();
    let ordered: Vec<OutboundLink> = match near {
        Some(Near::Bytes { start, end }) => {
            citation_candidates(markdown, (*start, *end), &all_links, &citing, |_| {
                LinkStanding::Unknown
            })
            .into_iter()
            .map(|c| OutboundLink {
                url: c.url,
                anchor: c.anchor,
                start_byte: c.start_byte,
                end_byte: c.end_byte,
            })
            .collect()
        }
        Some(Near::Quote(quote)) => {
            let trimmed = quote.trim();
            let span = if trimmed.is_empty() {
                None
            } else {
                markdown
                    .find(trimmed)
                    .map(|idx| (idx, idx + trimmed.len()))
                    .or_else(|| find_case_insensitive_span(markdown, trimmed))
            };
            match span {
                Some(span) => citation_candidates(markdown, span, &all_links, &citing, |_| {
                    LinkStanding::Unknown
                })
                .into_iter()
                .map(|c| OutboundLink {
                    url: c.url,
                    anchor: c.anchor,
                    start_byte: c.start_byte,
                    end_byte: c.end_byte,
                })
                .collect(),
                None => all_links,
            }
        }
        None => all_links,
    };

    let finder_id = FinderId::from_static("page_links");
    let mut leads = Vec::with_capacity(ordered.len());
    for (idx, link) in ordered.into_iter().enumerate() {
        let Ok(target) = Url::parse(&link.url) else {
            continue;
        };
        let context = sentence_around(markdown, link.start_byte, link.end_byte);
        let rank = idx + 1;
        leads.push(Lead {
            url: target,
            title: (!link.anchor.is_empty()).then(|| link.anchor.clone()),
            snippet: Some(context.clone()),
            published: None,
            kind: LeadKind::ReferenceOf {
                page: page_url.clone(),
                place: Some(LinkPlace {
                    anchor: link.anchor,
                    context,
                    offset: link.start_byte,
                }),
            },
            owner: None,
            rel_canonical: None,
            terms: None,
            found_by: vec![(finder_id.clone(), rank)],
        });
    }
    leads
}

/// Finds the first case-insensitive occurrence of `needle` in `haystack` and
/// returns its exact byte span `(start, end)` in `haystack`.
///
/// Builds a parallel byte-index map from `haystack.to_lowercase()` back to
/// original UTF-8 character boundaries so case-folding expansions/contractions
/// (such as `İ` U+0130 2→3 bytes or `K` U+212A 3→1 bytes) never skew offsets
/// or land inside a multi-byte UTF-8 sequence.
pub(super) fn find_case_insensitive_span(haystack: &str, needle: &str) -> Option<(usize, usize)> {
    let lower_needle = needle.to_lowercase();
    if lower_needle.is_empty() {
        return None;
    }
    let mut lower_haystack = String::with_capacity(haystack.len());
    let mut byte_to_orig: Vec<(usize, usize)> = Vec::with_capacity(haystack.len());
    for (orig_start, ch) in haystack.char_indices() {
        let orig_end = orig_start + ch.len_utf8();
        for lower_ch in ch.to_lowercase() {
            let mut buf = [0u8; 4];
            let encoded = lower_ch.encode_utf8(&mut buf);
            lower_haystack.push_str(encoded);
            for _ in 0..encoded.len() {
                byte_to_orig.push((orig_start, orig_end));
            }
        }
    }
    let lower_start = lower_haystack.find(&lower_needle)?;
    let lower_end = lower_start + lower_needle.len();
    let &(orig_start, _) = byte_to_orig.get(lower_start)?;
    let &(_, orig_end) = byte_to_orig.get(lower_end.checked_sub(1)?)?;
    Some((orig_start, orig_end))
}

fn sentence_around(text: &str, start: usize, end: usize) -> String {
    let start = start.min(text.len());
    let end = end.min(text.len());
    let line_start = text
        .get(..start)
        .and_then(|before| before.rfind('\n'))
        .map_or(0, |pos| pos + 1);
    let line_end = text
        .get(end..)
        .and_then(|after| after.find('\n'))
        .map_or(text.len(), |pos| end + pos);
    text.get(line_start..line_end)
        .unwrap_or_default()
        .trim()
        .to_string()
}

#[async_trait]
impl SourceFinding for SourcingService {
    async fn find(&self, need: SourceNeed, budget: Budget) -> Result<Findings> {
        self.find_with(need, budget, None)
            .await
            .map(|search| search.findings)
    }

    async fn resolve_owner(
        &self,
        subject: &SubjectHint,
        budget: Budget,
    ) -> Result<OwnerResolution> {
        let Some(resolver) = &self.owner else {
            return Err(AppError::NotFound(format!(
                "No owner finder is registered yet, so the owner of \"{}\" cannot be resolved",
                subject.name
            )));
        };
        Ok(resolver.resolve(subject, &budget).await)
    }

    async fn leads_from_page(
        &self,
        url: &Url,
        near: Option<Near>,
        _budget: Budget,
    ) -> Result<Vec<Lead>> {
        let Some(http) = &self.http else {
            return Err(AppError::NotFound(format!(
                "Following the links of {url} is not available yet"
            )));
        };
        let headers = identity::browser_headers(identity::random_profile(), None);
        let html = match http.get(url.as_str(), headers, MAX_PAGE_BODY_BYTES).await {
            Fetched::Body(body) => body,
            Fetched::Status { code, .. } => {
                return Err(AppError::HttpStatus {
                    status: code,
                    message: format!("HTTP {code} fetching {url}"),
                });
            }
            Fetched::Transport(err) => {
                return Err(AppError::Network(format!("Failed to fetch {url}: {err}")));
            }
        };
        let url_clone = url.clone();
        let (_title, markdown) = http
            .parse(move || reference_text::extract_with_url(&html, Some(url_clone.as_str())))
            .await??;
        Ok(leads_from_markdown(url, &markdown, near.as_ref()))
    }

    fn health(&self) -> Vec<FinderHealth> {
        let lineup = self.lineup();
        self.health
            .snapshot(&lineup.descriptors(), &lineup.settings, &lineup.keys)
    }
}
