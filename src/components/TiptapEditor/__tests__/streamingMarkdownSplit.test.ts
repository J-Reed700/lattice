import { describe, expect, it } from 'vitest';

import { splitStreamingMarkdown } from '../streamingMarkdownSplit';

describe('splitStreamingMarkdown', () => {
  it('keeps single-block content in the tail without splitting', () => {
    expect(splitStreamingMarkdown('Just one paragraph streaming...')).toEqual({
      settled: [],
      tail: 'Just one paragraph streaming...',
    });
  });

  it('splits completed top-level paragraphs and headings from the trailing block', () => {
    const md = '# Heading\n\nFirst paragraph.\n\nSecond paragraph still writ';
    expect(splitStreamingMarkdown(md)).toEqual({
      settled: ['# Heading', 'First paragraph.'],
      tail: 'Second paragraph still writ',
    });
  });

  it('never splits inside an open fenced code block', () => {
    const md = 'Intro.\n\n```ts\nconst a = 1;\n\nconst b = 2;';
    expect(splitStreamingMarkdown(md)).toEqual({
      settled: ['Intro.'],
      tail: '```ts\nconst a = 1;\n\nconst b = 2;',
    });
  });

  it('settles a closed fenced code block once a new top-level block begins', () => {
    const md = 'Intro.\n\n```ts\nconst a = 1;\n\nconst b = 2;\n```\n\nSummary text';
    expect(splitStreamingMarkdown(md)).toEqual({
      settled: ['Intro.', '```ts\nconst a = 1;\n\nconst b = 2;\n```'],
      tail: 'Summary text',
    });
  });

  it('never splits inside a block math fence', () => {
    const md = 'Formula:\n\n$$\nx = 1\n\ny = 2\n$$\n\nAfter math';
    expect(splitStreamingMarkdown(md)).toEqual({
      settled: ['Formula:', '$$\nx = 1\n\ny = 2\n$$'],
      tail: 'After math',
    });
  });

  it('does not split loose lists, blockquotes, or tables', () => {
    const looseList = '- item 1\n\n- item 2\n\n  continued';
    expect(splitStreamingMarkdown(looseList)).toEqual({
      settled: [],
      tail: looseList,
    });

    const quote = '> line 1\n\n> line 2';
    expect(splitStreamingMarkdown(quote)).toEqual({
      settled: [],
      tail: quote,
    });

    const table = '| a | b |\n| - | - |\n\n| 1 | 2 |';
    expect(splitStreamingMarkdown(table)).toEqual({
      settled: [],
      tail: table,
    });
  });

  it('splits prose paragraphs containing operators, arrows, or numbers mid-line', () => {
    const md = 'First paragraph.\n\nUse a + b -> c (step 1. done) with x - y > 0.';
    expect(splitStreamingMarkdown(md)).toEqual({
      settled: ['First paragraph.'],
      tail: 'Use a + b -> c (step 1. done) with x - y > 0.',
    });
  });

  it('tracks 1-3 space indented backtick fences and ignores 4-space indented closing fences', () => {
    const indentedOpen = 'Intro.\n\n  ```ts\nconst a = 1;\n\nconst b = 2;';
    expect(splitStreamingMarkdown(indentedOpen)).toEqual({
      settled: ['Intro.'],
      tail: '  ```ts\nconst a = 1;\n\nconst b = 2;',
    });

    const fourSpaceClose = 'Intro.\n\n```md\n    ```\n\nStill inside fence';
    expect(splitStreamingMarkdown(fourSpaceClose)).toEqual({
      settled: ['Intro.'],
      tail: '```md\n    ```\n\nStill inside fence',
    });
  });
});
