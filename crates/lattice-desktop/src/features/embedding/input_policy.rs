//! One tokenization policy for indexing and inference. Never silently truncates input.
use async_trait::async_trait;
use lattice_core::application::ports::embedding_port::EmbeddingTextChunk;
use lattice_core::shared::error::{AppError, Result};

/// Passage tokens one retrieval chunk aims for, before its context prefix.
///
/// Chunk size is a retrieval decision, not a property of whichever model
/// happens to be active. A 2048-token vector is a blurry average of several
/// topics, and the whole chunk is what later fills the answer prompt, so the
/// window is the wrong budget to spend. Models with a smaller window stay
/// window-bound: the effective limit is the smaller of the two.
pub const RETRIEVAL_CHUNK_TARGET_TOKENS: usize = 480;

/// The longest text one embedding input may be, in tokens, whatever window a
/// model was trained for: the retrieval decision above, as a ceiling. It is
/// the longest passage the splitter ever produces, so it is also the window
/// an embedding server gives each slot.
pub const MAX_PASSAGE_TOKENS: usize = 2048;

/// A final piece smaller than this percentage of the passage budget is merged
/// back into the chunk before it, when the model window still has room.
const TRAILING_FRAGMENT_PERCENT: usize = 15;

/// Counts tokens as the model that embeds the text does.
#[async_trait]
pub trait TokenCounter: Send + Sync {
    /// The tokens `text` is as one whole embedding input, special tokens included.
    async fn count(&self, text: &str) -> Result<usize>;
}

pub struct InputPolicy {
    pub max_tokens: usize,
}

impl InputPolicy {
    pub fn new(max_tokens: usize) -> Result<Self> {
        if max_tokens == 0 {
            return Err(AppError::InvalidConfig(
                "Embedding token limit must be positive".into(),
            ));
        }
        Ok(Self { max_tokens })
    }

    /// Splits only at character boundaries; every source byte belongs to a returned slice.
    /// Each candidate is re-tokenized with its prefix and special tokens before acceptance.
    ///
    /// The budget is [`RETRIEVAL_CHUNK_TARGET_TOKENS`] of passage on top of the
    /// prefix, or the model window when that is smaller.
    pub async fn split(
        &self,
        counter: &dyn TokenCounter,
        text: &str,
        prefix: &str,
    ) -> Result<Vec<EmbeddingTextChunk>> {
        let prefix_tokens = counter.count(prefix).await?;
        let limit = self
            .max_tokens
            .min(RETRIEVAL_CHUNK_TARGET_TOKENS.saturating_add(prefix_tokens));
        let mut chunks = Vec::new();
        let mut start = 0;
        let mut density_hint: Option<DensityHint> = None;
        while start < text.len() {
            let tail = slice(text, start, text.len())?;
            // Bound tokenization work per chunk, including for multi-megabyte documents.
            let window_end = tail
                .char_indices()
                .take(limit.saturating_mul(8).max(1))
                .last()
                .map(|(i, c)| i + c.len_utf8())
                .unwrap_or(tail.len());
            let remaining = slice(tail, 0, window_end)?;
            let is_final_window = start + remaining.len() == text.len();
            let (fit_len, mut token_count) = find_fitting_prefix(
                counter,
                prefix,
                prefix_tokens,
                limit,
                remaining,
                is_final_window,
                density_hint,
            )
            .await?;
            let mut end = start + fit_len;
            // Prefer a boundary a reader would recognize over an arbitrary token
            // edge, checking each class against the real tokenizer before it is
            // accepted so the budget still holds.
            if end < text.len() {
                let fitted = slice(text, start, end)?;
                for proposed in cut_candidates(fitted) {
                    if proposed == 0 || proposed >= fitted.len() {
                        continue;
                    }
                    let probe = format!("{prefix}{}", slice(fitted, 0, proposed)?);
                    let probe_tokens = counter.count(&probe).await?;
                    if probe_tokens <= limit {
                        end = start + proposed;
                        token_count = probe_tokens;
                        break;
                    }
                }
            }
            let slice = slice(text, start, end)?;
            let chunk_passage_tokens = token_count.saturating_sub(prefix_tokens);
            if chunk_passage_tokens > 0 {
                let chunk_chars = slice.chars().count();
                if chunk_chars > 0 {
                    density_hint = Some(DensityHint {
                        chars: chunk_chars,
                        passage_tokens: chunk_passage_tokens,
                    });
                }
            }
            chunks.push(EmbeddingTextChunk {
                text: slice.to_owned(),
                start,
                end,
                token_count,
            });
            // Zero overlap, deliberately. Chunk spans stay disjoint and ordered
            // so citation offsets resolve, the context prefix already carries
            // document identity, and the chat path expands a hit with its
            // neighbouring chunks. Overlap would only duplicate tokens in the
            // index and in the answer prompt.
            start = end;
        }
        self.merge_trailing_fragment(counter, &mut chunks, prefix, prefix_tokens, limit)
            .await?;
        Ok(chunks)
    }

    /// A stray tail — one closing line, a signature — is not a retrievable
    /// passage on its own, so give it back to the chunk it belongs with when
    /// the model window has room for both.
    async fn merge_trailing_fragment(
        &self,
        counter: &dyn TokenCounter,
        chunks: &mut Vec<EmbeddingTextChunk>,
        prefix: &str,
        prefix_tokens: usize,
        limit: usize,
    ) -> Result<()> {
        if chunks.len() < 2 {
            return Ok(());
        }
        let Some(tail) = chunks.last().cloned() else {
            return Ok(());
        };
        let passage_budget = limit.saturating_sub(prefix_tokens);
        if tail.token_count.saturating_sub(prefix_tokens) * 100
            >= passage_budget * TRAILING_FRAGMENT_PERCENT
        {
            return Ok(());
        }
        let Some(previous) = chunks.iter().rev().nth(1) else {
            return Ok(());
        };
        let merged = format!("{}{}", previous.text, tail.text);
        let token_count = counter.count(&format!("{prefix}{merged}")).await?;
        if token_count > self.max_tokens {
            return Ok(());
        }
        chunks.pop();
        if let Some(last) = chunks.last_mut() {
            last.text = merged;
            last.end = tail.end;
            last.token_count = token_count;
        }
        Ok(())
    }
}

/// Observed passage density from the previous chunk, used to seed the first
/// probe of the next chunk without re-tokenizing an oversized window.
#[derive(Clone, Copy)]
struct DensityHint {
    chars: usize,
    passage_tokens: usize,
}

impl DensityHint {
    fn estimate_chars(self, passage_budget: usize) -> usize {
        if self.passage_tokens == 0 || passage_budget == 0 {
            return 1;
        }
        let est = (self.chars as u128).saturating_mul(passage_budget as u128)
            / (self.passage_tokens as u128);
        usize::try_from(est).unwrap_or(usize::MAX).max(1)
    }
}

struct SearchBracket {
    low: usize,
    low_tokens: usize,
    fit: usize,
    fit_tokens: usize,
    high: usize,
    high_tokens: usize,
    tolerance: usize,
}

async fn count_prefix(
    counter: &dyn TokenCounter,
    prefix: &str,
    remaining: &str,
    offset: usize,
) -> Result<usize> {
    let probe = format!("{prefix}{}", slice(remaining, 0, offset)?);
    counter.count(&probe).await
}

/// Finds a character-boundary prefix of `remaining` whose total token count
/// (with `prefix`) is at most `limit`, returning `(byte_len, token_count)`.
///
/// Uses proportional interpolation (seeded by the prior chunk's density when
/// available) with a bisection safeguard to converge in a few `/tokenize`
/// round-trips instead of blind binary search over thousands of characters.
/// Every accepted candidate is directly validated against `counter`.
async fn find_fitting_prefix(
    counter: &dyn TokenCounter,
    prefix: &str,
    prefix_tokens: usize,
    limit: usize,
    remaining: &str,
    is_final_window: bool,
    density_hint: Option<DensityHint>,
) -> Result<(usize, usize)> {
    let passage_budget = limit.saturating_sub(prefix_tokens);
    // Accept a verified fit within ~1% (at most 4 tokens) of the passage budget
    // once past small windows, avoiding extra round-trips for the last couple
    // of characters before `cut_candidates` trims to a reader boundary.
    let tolerance = (passage_budget / 100).min(4);

    if density_hint.is_none() || is_final_window {
        let full_tokens = count_prefix(counter, prefix, remaining, remaining.len()).await?;
        if full_tokens <= limit {
            return Ok((remaining.len(), full_tokens));
        }
        let boundaries: Vec<usize> = remaining
            .char_indices()
            .map(|(i, c)| i + c.len_utf8())
            .collect();
        return interpolate_bracket(
            counter,
            prefix,
            limit,
            remaining,
            &boundaries,
            SearchBracket {
                low: 0,
                low_tokens: prefix_tokens,
                fit: 0,
                fit_tokens: 0,
                high: boundaries.len(),
                high_tokens: full_tokens,
                tolerance,
            },
        )
        .await;
    }

    let boundaries: Vec<usize> = remaining
        .char_indices()
        .map(|(i, c)| i + c.len_utf8())
        .collect();
    let total_chars = boundaries.len();
    let mut est = density_hint
        .map(|hint| hint.estimate_chars(passage_budget))
        .unwrap_or(total_chars)
        .clamp(1, total_chars.max(1));

    let (mut low, mut low_tokens, mut fit, mut fit_tokens) =
        (0usize, prefix_tokens, 0usize, 0usize);
    let (high, high_tokens) = loop {
        let offset = boundaries
            .get(est.saturating_sub(1))
            .copied()
            .unwrap_or(remaining.len());
        let tokens = count_prefix(counter, prefix, remaining, offset).await?;
        if tokens > limit {
            break (est, tokens);
        }
        low = est;
        low_tokens = tokens;
        fit = offset;
        fit_tokens = tokens;
        if est == total_chars || limit.saturating_sub(tokens) <= tolerance {
            return Ok((fit, fit_tokens));
        }
        let observed_passage = tokens.saturating_sub(prefix_tokens);
        let next = if observed_passage > 0 {
            let projected =
                (est as u128).saturating_mul(passage_budget as u128) / (observed_passage as u128);
            // Slight 10% overshoot so the next probe either fills the window
            // or establishes a tight upper bracket in one call.
            let nudged = projected.saturating_mul(11) / 10;
            usize::try_from(nudged).unwrap_or(total_chars)
        } else {
            est.saturating_mul(2)
        };
        est = next.clamp(est + 1, total_chars);
    };

    interpolate_bracket(
        counter,
        prefix,
        limit,
        remaining,
        &boundaries,
        SearchBracket {
            low,
            low_tokens,
            fit,
            fit_tokens,
            high,
            high_tokens,
            tolerance,
        },
    )
    .await
}

async fn interpolate_bracket(
    counter: &dyn TokenCounter,
    prefix: &str,
    limit: usize,
    remaining: &str,
    boundaries: &[usize],
    mut bracket: SearchBracket,
) -> Result<(usize, usize)> {
    let mut same_side_steps = 0u8;
    let mut last_was_low: Option<bool> = None;

    // A fitting candidate is always validated, even when BPE counts are non-monotonic.
    while bracket.low + 1 < bracket.high {
        let use_bisect = same_side_steps >= 2
            || bracket.high_tokens <= bracket.low_tokens
            || limit <= bracket.low_tokens;
        let probe = if use_bisect {
            same_side_steps = 0;
            bracket.low + (bracket.high - bracket.low) / 2
        } else {
            let span = (bracket.high - bracket.low) as u128;
            let num = span.saturating_mul(limit.saturating_sub(bracket.low_tokens) as u128);
            let den = (bracket.high_tokens - bracket.low_tokens) as u128;
            let step = usize::try_from(num / den).unwrap_or(1);
            bracket
                .low
                .saturating_add(step)
                .clamp(bracket.low + 1, bracket.high - 1)
        };
        let offset = boundaries
            .get(probe.saturating_sub(1))
            .copied()
            .unwrap_or(remaining.len());
        let probe_tokens = count_prefix(counter, prefix, remaining, offset).await?;
        if probe_tokens <= limit {
            bracket.low = probe;
            bracket.low_tokens = probe_tokens;
            bracket.fit = offset;
            bracket.fit_tokens = probe_tokens;
            if limit.saturating_sub(probe_tokens) <= bracket.tolerance {
                break;
            }
            if last_was_low == Some(true) {
                same_side_steps = same_side_steps.saturating_add(1);
            } else {
                same_side_steps = 1;
                last_was_low = Some(true);
            }
        } else {
            bracket.high = probe;
            bracket.high_tokens = probe_tokens;
            if last_was_low == Some(false) {
                same_side_steps = same_side_steps.saturating_add(1);
            } else {
                same_side_steps = 1;
                last_was_low = Some(false);
            }
        }
    }

    if bracket.fit == 0 {
        return Err(AppError::InvalidInput(
            "Embedding context prefix leaves no room for the passage".into(),
        ));
    }
    Ok((bracket.fit, bracket.fit_tokens))
}

/// Byte offsets inside `fitted` where a chunk could end, best first: a
/// paragraph break, a sentence end, then whitespace.
///
/// Paragraph and sentence cuts must leave at least half the budget behind, so
/// one stray blank line near the start cannot halve every chunk; when they do
/// not, the next class answers instead. None of them lands inside a fenced code
/// block or a markdown table, where a cut would orphan a closing fence or a
/// table row. Whitespace keeps the tighter three-quarter floor it always had,
/// because in a script that does not space its words the nearest space can be
/// arbitrarily far back and a plain character boundary is the better cut.
fn cut_candidates(fitted: &str) -> Vec<usize> {
    let floor = fitted.len() / 2;
    let (mut paragraph, mut sentence) = (None, None);
    // Carried from the line before: (inside a code fence, is a table row, is
    // blank). A ``` delimiter counts as fenced itself, so a cut never separates
    // one from its block.
    let mut before: Option<(bool, bool, bool)> = None;
    let mut in_fence = false;
    let mut start = 0;
    for line in fitted.split_inclusive('\n') {
        let trimmed = line.trim_start();
        let delimiter = trimmed.starts_with("```");
        if delimiter {
            in_fence = !in_fence;
        }
        let (fenced, table, blank) = (
            in_fence || delimiter,
            trimmed.starts_with('|'),
            line.trim().is_empty(),
        );
        if let Some((was_fenced, was_table, was_blank)) = before {
            let joined = (fenced && was_fenced) || (table && was_table);
            if !joined && was_blank && !blank && start >= floor {
                paragraph = Some(start);
            }
        }
        before = Some((fenced, table, blank));
        if !fenced && !table {
            for (i, ch) in line.char_indices() {
                // The ideographic stops end a sentence on their own; the shared
                // ASCII ones also end abbreviations and decimals, so they need
                // whitespace or the end of the passage behind them.
                let terminal = match ch {
                    '。' | '！' | '？' => true,
                    '.' | '!' | '?' | '…' => false,
                    _ => continue,
                };
                let after = start + i + ch.len_utf8();
                let run: usize = fitted
                    .get(after..)
                    .unwrap_or_default()
                    .chars()
                    .take_while(|c| c.is_whitespace())
                    .map(char::len_utf8)
                    .sum();
                if !terminal && run == 0 && after != fitted.len() {
                    continue;
                }
                if after + run >= floor {
                    sentence = Some(after + run);
                }
            }
        }
        start += line.len();
    }
    // The separating whitespace stays with the chunk before it.
    let whitespace = fitted
        .char_indices()
        .rev()
        .find(|(i, c)| *i >= fitted.len() * 3 / 4 && c.is_whitespace())
        .map(|(i, c)| i + c.len_utf8());
    [paragraph, sentence, whitespace]
        .into_iter()
        .flatten()
        .collect()
}

fn slice(text: &str, start: usize, end: usize) -> Result<&str> {
    text.get(start..end)
        .ok_or_else(|| AppError::InvalidState("Invalid embedding passage boundary".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use regex::Regex;
    use std::sync::LazyLock;

    /// One token per word or run of punctuation, with no special tokens.
    struct Words;

    static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\w+|[^\w\s]+").unwrap());

    #[async_trait]
    impl TokenCounter for Words {
        async fn count(&self, text: &str) -> Result<usize> {
            Ok(WORD.find_iter(text).count())
        }
    }

    fn policy(limit: usize) -> InputPolicy {
        InputPolicy::new(limit).unwrap()
    }
    #[tokio::test]
    async fn preserves_tail_unicode_and_prefix_budget() {
        let policy = policy(8);
        let text = format!("{}末尾 🧪", "word ".repeat(800));
        let chunks = policy
            .split(&Words, &text, "document title ")
            .await
            .unwrap();
        assert!(chunks.len() > 1);
        assert_eq!(
            chunks.iter().map(|c| c.text.as_str()).collect::<String>(),
            text
        );
        for c in chunks {
            assert_eq!(&text[c.start..c.end], c.text);
            let counted = Words
                .count(&format!("document title {}", c.text))
                .await
                .unwrap();
            assert!(counted <= policy.max_tokens);
        }
        assert!(Words.count(&text).await.unwrap() > policy.max_tokens);
    }
    #[tokio::test]
    async fn rejects_exhausted_prefix_and_accepts_empty_document() {
        assert!(policy(1).split(&Words, "word", "word word ").await.is_err());
        assert!(policy(1).split(&Words, "", "").await.unwrap().is_empty());
    }
    /// Every chunk fits the policy, the spans tile the source exactly, and the
    /// texts concatenate back to it. This is the contract the whole pipeline
    /// rests on: citation offsets resolve against it.
    async fn assert_tiles(
        policy: &InputPolicy,
        text: &str,
        prefix: &str,
        chunks: &[EmbeddingTextChunk],
    ) {
        assert_eq!(
            chunks.iter().map(|c| c.text.as_str()).collect::<String>(),
            text
        );
        let mut expected = 0;
        for chunk in chunks {
            assert_eq!(chunk.start, expected);
            assert_eq!(&text[chunk.start..chunk.end], chunk.text);
            assert!(chunk.token_count <= policy.max_tokens);
            let counted = Words
                .count(&format!("{prefix}{}", chunk.text))
                .await
                .unwrap();
            assert!(
                counted <= policy.max_tokens,
                "every chunk fits the model window"
            );
            expected = chunk.end;
        }
        assert_eq!(expected, text.len());
    }

    #[tokio::test]
    async fn the_retrieval_target_caps_chunks_below_a_large_model_window() {
        let policy = policy(4096);
        let text = "word ".repeat(2000);
        let chunks = policy.split(&Words, &text, "").await.unwrap();
        assert!(
            chunks.len() >= 4,
            "a 2000-token passage must not become one vector: {} chunks",
            chunks.len()
        );
        assert_tiles(&policy, &text, "", &chunks).await;
        for chunk in &chunks {
            assert!(chunk.token_count <= RETRIEVAL_CHUNK_TARGET_TOKENS);
        }
        // The prefix gets its own budget on top of the target, so a long
        // prefix shortens nothing until the model window is the binding limit.
        let prefixed = policy
            .split(&Words, &text, "heading collection filename ")
            .await
            .unwrap();
        assert_eq!(prefixed.len(), chunks.len());
    }

    #[tokio::test]
    async fn a_passage_under_the_target_stays_one_chunk() {
        let policy = policy(4096);
        let text = "word ".repeat(100);
        let chunks = policy.split(&Words, &text, "title ").await.unwrap();
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].text, text);
    }

    #[tokio::test]
    async fn a_small_model_window_still_binds() {
        let policy = policy(24);
        let text = "word ".repeat(200);
        let chunks = policy.split(&Words, &text, "title ").await.unwrap();
        assert!(chunks.len() > 8);
        assert_tiles(&policy, &text, "title ", &chunks).await;
    }

    #[tokio::test]
    async fn a_tiny_trailing_fragment_joins_the_chunk_before_it() {
        let policy = policy(4096);
        // Just past one target: the remainder is a couple of tokens, which is
        // not a passage anybody would want to retrieve on its own.
        let text = "word ".repeat(482);
        let chunks = policy.split(&Words, &text, "").await.unwrap();
        assert_eq!(chunks.len(), 1, "the stray tail merged back");
        assert_tiles(&policy, &text, "", &chunks).await;
        assert!(chunks[0].token_count > RETRIEVAL_CHUNK_TARGET_TOKENS);

        // A tail worth keeping is kept.
        let text = "word ".repeat(900);
        let chunks = policy.split(&Words, &text, "").await.unwrap();
        assert_eq!(chunks.len(), 2);
        assert!(chunks[1].token_count * 100 >= RETRIEVAL_CHUNK_TARGET_TOKENS * 15);
    }

    #[tokio::test]
    async fn a_merge_that_would_overflow_the_window_is_refused() {
        let policy = policy(20);
        let text = "word ".repeat(41);
        let chunks = policy.split(&Words, &text, "").await.unwrap();
        assert!(chunks.len() > 2);
        assert_tiles(&policy, &text, "", &chunks).await;
    }

    #[tokio::test]
    async fn a_paragraph_break_wins_over_a_word_boundary() {
        let paragraph = "aaaa aaaa\n\nbbbb bbbb";
        assert_eq!(cut_candidates(paragraph).first(), Some(&11));
        let policy = policy(20);
        let text = format!("{}\n\n{}", "aa ".repeat(11).trim(), "bb ".repeat(11).trim());
        let chunks = policy.split(&Words, &text, "").await.unwrap();
        assert!(chunks[0].text.ends_with("\n\n"));
        assert!(chunks[1].text.starts_with("bb"));
        assert_tiles(&policy, &text, "", &chunks).await;
    }

    #[test]
    fn a_break_in_the_first_half_falls_through_to_the_next_class() {
        // The only blank line is 3 bytes in; cutting there would waste the
        // budget, so the whitespace class answers instead.
        let candidates = cut_candidates("a\n\nbbbb bbbb bbbb bbbb");
        assert!(!candidates.contains(&3));
        assert!(candidates.iter().all(|cut| *cut >= 11));
    }

    #[test]
    fn a_sentence_end_wins_when_there_is_no_paragraph_break() {
        // Ordinary prose: the stop needs whitespace behind it, so "3.5" and
        // "e.g." inside a line are not sentence ends.
        assert_eq!(
            cut_candidates("Alpha beta gamma. Delta epsilon").first(),
            Some(&18)
        );
        assert!(
            cut_candidates("Alpha beta 3.5 gamma delta epsilon").is_empty()
                || !cut_candidates("Alpha beta 3.5 gamma delta epsilon").contains(&13)
        );
        // The ideographic stops end a sentence with nothing behind them.
        let cjk = "これは最初のとても長い文章です。次の文です";
        let stop = cjk.find('。').unwrap() + '。'.len_utf8();
        assert!(cut_candidates(cjk).contains(&stop));
    }

    #[test]
    fn code_fences_and_tables_are_never_cut_open() {
        let fenced = "intro text here\n\n```\ncode one\n\ncode two\n```\n\ntail text";
        let inside = fenced.find("code two").unwrap();
        assert!(!cut_candidates(fenced).contains(&inside));
        // The blank line after the closing fence is still a fine place to cut.
        assert!(cut_candidates(fenced).contains(&fenced.find("tail text").unwrap()));

        let table = "| a | b |\n| - | - |\n| 1 | 2 |\n| 3 | 4 |\n";
        let row = table.find("| 3 ").unwrap();
        assert!(!cut_candidates(table).contains(&row));
        // A stop inside a table cell is not a sentence end either: a cut may
        // land before the table or after it, never between its rows.
        let prose_table = "Lead in line.\n| x | End. |\n| y | More. |\n";
        let table_start = prose_table.find("| x").unwrap();
        assert!(cut_candidates(prose_table)
            .iter()
            .all(|cut| *cut <= table_start || *cut == prose_table.len()));
    }

    #[tokio::test]
    async fn unspaced_and_non_latin_scripts_split_on_character_boundaries() {
        let policy = policy(12);
        for text in [
            "これは日本語のテキストです。句読点で区切ります。最後に絵文字🧪があります。".repeat(8),
            "Это кириллический текст. Он состоит из нескольких предложений. Конец.".repeat(8),
            "한국어텍스트입니다".repeat(40),
        ] {
            let chunks = policy.split(&Words, &text, "doc ").await.unwrap();
            assert!(!chunks.is_empty());
            assert_tiles(&policy, &text, "doc ", &chunks).await;
        }
    }

    #[tokio::test]
    async fn interpolation_slashes_tokenize_round_trips_on_multi_chunk_documents() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct CountingWords(AtomicUsize);

        #[async_trait]
        impl TokenCounter for CountingWords {
            async fn count(&self, text: &str) -> Result<usize> {
                self.0.fetch_add(1, Ordering::Relaxed);
                Words.count(text).await
            }
        }

        // Varying word lengths prevent a trivial constant stride from hitting
        // every boundary by accident while remaining realistic prose.
        let mut text = String::new();
        for i in 0..2_500 {
            match i % 5 {
                0 => text.push_str("alpha "),
                1 => text.push_str("extraordinary "),
                2 => text.push_str("to "),
                3 => text.push_str("document. "),
                _ => text.push_str("implementation\n\n"),
            }
        }

        let counter = CountingWords(AtomicUsize::new(0));
        let policy = policy(4096);
        let chunks = policy.split(&counter, &text, "heading: ").await.unwrap();
        assert_tiles(&policy, &text, "heading: ", &chunks).await;
        assert!(chunks.len() >= 5);

        let calls = counter.0.load(Ordering::Relaxed);
        // Blind binary search over 3,840 chars took ~14-16 calls per chunk
        // (~75-85 calls total); interpolation + density seeding needs <= 5/chunk.
        assert!(
            calls <= chunks.len() * 5 + 2,
            "expected <= {} tokenize calls for {} chunks, got {}",
            chunks.len() * 5 + 2,
            chunks.len(),
            calls
        );
    }
}
