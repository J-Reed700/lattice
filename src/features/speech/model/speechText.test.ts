import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';

import { describe, expect, it } from 'vitest';

import { sentences, speakableText, speechChunks } from './speechText';

describe('speakableText', () => {
  it('drops code blocks and keeps the prose around them', () => {
    const markdown = 'Run this first:\n\n```ts\nconst x = await load();\n```\n\nThen it is ready.';
    expect(speakableText(markdown)).toBe('Run this first:\n\nThen it is ready.');
  });

  it('drops citation markers, footnotes and URLs but keeps link text', () => {
    const markdown =
      'Spacing helps recall [1][2], as [the review](https://example.org/review) shows [3, 4]. Memory persists [s1][s2, s3]. See https://example.org for more.[^1]\n\n[^1]: A footnote.';
    expect(speakableText(markdown)).toBe('Spacing helps recall, as the review shows. Memory persists. See for more.');
  });

  it('removes markdown symbols and ends headings and list items with a full stop', () => {
    const markdown = '## Key ideas\n\n- **Retrieval** beats *rereading*\n- Space your reviews\n\n> Quoted ~~not~~ text';
    expect(speakableText(markdown)).toBe(
      'Key ideas.\n\nRetrieval beats rereading.\n\nSpace your reviews.\n\nQuoted not text',
    );
  });

  it('keeps short inline code as a word and drops code-like spans', () => {
    expect(speakableText('Call `fetch` once, not `items.map((x) => x)`.')).toBe('Call fetch once, not.');
  });

  it('keeps prices that look like the ends of inline math', () => {
    expect(speakableText('Lunch costs $5 and dinner $10.')).toBe('Lunch costs $5 and dinner $10.');
  });

  it('reads tables row by row and drops math and images', () => {
    const markdown = '| Term | Meaning |\n|---|---|\n| FSRS | A scheduler |\n\n![chart](a.png) The rate is $e^{-t}$ here.\n\n$$\\int f$$';
    expect(speakableText(markdown)).toBe('Term, Meaning. FSRS, A scheduler.\n\nThe rate is here.');
  });
});

describe('sentences', () => {
  it('splits at sentence ends but not abbreviations, initials or decimals', () => {
    expect(sentences('It costs 3.5 dollars, e.g. at lunch. Dr. Smith agreed! Did J. R. R. Tolkien? Yes.')).toEqual([
      'It costs 3.5 dollars, e.g. at lunch.',
      'Dr. Smith agreed!',
      'Did J. R. R. Tolkien?',
      'Yes.',
    ]);
  });

  it('treats No. as an abbreviation only when followed by a digit', () => {
    expect(sentences("The short answer is no. It won't work.")).toEqual([
      'The short answer is no.',
      "It won't work.",
    ]);
    expect(sentences('See issue No. 42 for details. Then continue.')).toEqual([
      'See issue No. 42 for details.',
      'Then continue.',
    ]);
  });
});

describe('speechChunks', () => {
  it('sends the first sentence alone so speech starts quickly, then gathers the rest', () => {
    const chunks = speechChunks('One. Two. Three. Four.', { target: 12 });
    expect(chunks).toEqual(['One.', 'Two. Three.', 'Four.']);
  });

  it('breaks a sentence longer than the limit at a clause', () => {
    const long = `${'word '.repeat(30).trim()}, and then ${'more '.repeat(30).trim()}.`;
    const chunks = speechChunks(long, { max: 200 });
    expect(chunks.length).toBeGreaterThan(1);
    expect(chunks.every((chunk) => chunk.length <= 200)).toBe(true);
    expect(chunks[0].endsWith(',')).toBe(true);
  });

  it('has nothing to say for an answer that is only code', () => {
    expect(speechChunks('```\nprint(1)\n```')).toEqual([]);
  });

  it('satisfies every TTS chunking case in evals/voice/cases-v1.json directly', () => {
    const datasetPath = resolve(process.cwd(), 'evals/voice/cases-v1.json');
    const dataset = JSON.parse(readFileSync(datasetPath, 'utf-8')) as {
      tts_chunking_cases: Array<{
        id: string;
        markdown: string;
        max_chunk_chars: number;
        expected_prose_phrases: string[];
        protected_tokens: string[];
        forbidden_in_chunks: string[];
        expect_empty: boolean;
      }>;
    };
    expect(dataset.tts_chunking_cases.length).toBeGreaterThan(0);

    for (const tc of dataset.tts_chunking_cases) {
      const chunks = speechChunks(tc.markdown, { max: tc.max_chunk_chars });
      if (tc.expect_empty) {
        expect(chunks, `${tc.id} should produce no chunks`).toEqual([]);
        continue;
      }
      expect(chunks.length, `${tc.id} should produce chunks`).toBeGreaterThan(0);
      for (const chunk of chunks) {
        expect(chunk.length, `${tc.id} chunk exceeds max_chunk_chars`).toBeLessThanOrEqual(tc.max_chunk_chars);
      }
      const joined = chunks.join(' ').toLowerCase();
      for (const phrase of tc.expected_prose_phrases) {
        expect(joined, `${tc.id} missing phrase ${phrase}`).toContain(phrase.toLowerCase());
      }
      for (const token of tc.protected_tokens) {
        expect(
          chunks.some((c) => c.toLowerCase().includes(token.toLowerCase())),
          `${tc.id} split protected token ${token}`,
        ).toBe(true);
      }
      for (const forbidden of tc.forbidden_in_chunks) {
        expect(joined, `${tc.id} leaked forbidden token ${forbidden}`).not.toContain(forbidden.toLowerCase());
      }
    }
  });
});
