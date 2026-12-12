/**
 * A change request's description, made ready to draw (design §12.11, §13).
 *
 * Forge text is untrusted. The viewer that draws it builds ProseMirror nodes
 * and never sets HTML (`html: false`), so nothing here is what keeps a script
 * out; this makes the text read well and keeps the page from reaching a host:
 *
 * - raw HTML a template leaves behind (`<!-- comments -->`, `<img>`, `<br>`,
 *   `<details>`) is turned into Markdown or removed, outside code;
 * - a link that isn't http, https or mailto is dropped to its text, and a
 *   relative one is resolved against the change request's address;
 * - every remote picture is replaced by a reference (`img-1`), and the list of
 *   addresses comes back, so the page can say "Load images" and have the
 *   backend fetch them. The renderer never asks an outside host for anything.
 *   (A comment's pictures become links instead: they are rarely the point of
 *   a comment, and a link is something the reader chooses to follow.)
 */

/** What a picture becomes: a reference the page can fill once the reader asks, or a plain link. */
export type PictureMode = 'refs' | 'links';

export interface PreparedMarkdown {
  /** The Markdown to draw, its pictures written as `![alt](img-N)`. */
  text: string;
  /** The address behind each `img-N`, in order: `images[0]` is `img-1`. */
  images: string[];
}

const FENCE = /^\s*(```|~~~)/;
const SAFE_LINK = /^(https?:|mailto:)/i;

/** The page an address is relative to, or `null` when there is none to resolve against. */
function baseOf(webUrl: string | null): URL | null {
  if (webUrl === null) return null;
  try {
    return new URL(webUrl);
  } catch {
    return null;
  }
}

/** An address made absolute and checked: `null` for one that must not be followed (`javascript:`, `data:`, …). */
export function resolveLink(target: string, base: URL | null): string | null {
  const trimmed = target.trim();
  if (trimmed === '') return null;
  if (SAFE_LINK.test(trimmed)) return trimmed;
  // Any other scheme (`javascript:`, `data:`, `file:`, `vbscript:`) is no link we follow.
  if (/^[a-z][a-z0-9+.-]*:/i.test(trimmed)) return null;
  if (base === null) return null;
  try {
    const resolved = new URL(trimmed, base);
    return /^https?:$/.test(resolved.protocol) ? resolved.toString() : null;
  } catch {
    return null;
  }
}

function attribute(tag: string, name: string): string | null {
  const match = new RegExp(`\\b${name}\\s*=\\s*(?:"([^"]*)"|'([^']*)'|([^\\s>]+))`, 'i').exec(tag);
  return match ? (match[1] ?? match[2] ?? match[3] ?? null) : null;
}

const decode = (value: string): string =>
  value.replace(/&amp;/g, '&').replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/&quot;/g, '"').replace(/&#39;/g, "'");

/** The Markdown outside code, one line at a time: a fence's lines are left exactly as written. */
function mapOutsideCode(text: string, edit: (line: string) => string): string {
  let fence: string | null = null;
  return text
    .split('\n')
    .map((line) => {
      const opened = FENCE.exec(line)?.[1];
      if (fence !== null) {
        if (opened === fence) fence = null;
        return line;
      }
      if (opened) {
        fence = opened;
        return line;
      }
      return edit(line);
    })
    .join('\n');
}

/** Raw HTML to Markdown for the few tags templates use; every other tag goes and its words stay. */
function htmlToMarkdown(line: string): string {
  return line
    .replace(/<img\b[^>]*>/gi, (tag) => {
      const src = attribute(tag, 'src');
      if (src === null) return '';
      return `![${decode(attribute(tag, 'alt') ?? '').replace(/[[\]]/g, '')}](${decode(src)})`;
    })
    .replace(/<br\s*\/?>/gi, '  \n')
    .replace(/<\/?(?:details|summary|p|div|span|picture|source|center|b|i|u|em|strong|sup|sub|kbd|small|h[1-6]|ul|ol|li|table|thead|tbody|tfoot|tr|td|th|hr)\b[^>]*>/gi, '');
}

// An address may hold one level of parentheses (`wiki/Foo_(bar)`, `javascript:alert(1)`).
const TARGET = String.raw`\(\s*<?((?:[^()\s>]|\([^()\s]*\))+)>?(?:\s+"[^"]*")?\s*\)`;
const PICTURE = new RegExp(String.raw`!\[([^\]]*)\]${TARGET}`, 'g');
// A link's text may hold a picture (a badge): `[![alt](address)](address)`.
const LINK = new RegExp(String.raw`\[((?:[^\][]|!\[[^\]]*\]\([^)]*\))*)\]${TARGET}`, 'g');

/** Pictures in one line become references to the list, or links; one that is not http(s) is never fetched. */
function rewritePictures(line: string, base: URL | null, images: string[], mode: PictureMode): string {
  return line.replace(PICTURE, (_whole, alt: string, target: string) => {
    const address = resolveLink(target, base);
    if (address === null || !/^https?:/i.test(address)) return alt === '' ? '' : `(${alt})`;
    if (mode === 'links') return `[${alt === '' ? 'picture' : alt}](${address})`;
    let at = images.indexOf(address);
    if (at < 0) {
      images.push(address);
      at = images.length - 1;
    }
    return `![${alt}](img-${at + 1})`;
  });
}

/** Links in one line: an address that must not be followed leaves its text. A picture (`![`) is not a link. */
function rewriteLinks(line: string, base: URL | null): string {
  return line.replace(LINK, (whole, text: string, target: string, offset: number, source: string) => {
    if (source[offset - 1] === '!') return whole;
    const address = resolveLink(target, base);
    return address === null ? text : `[${text}](${address})`;
  });
}

/**
 * The description (or a comment) ready for the Markdown viewer, and the
 * pictures it asks for. `webUrl` is the change request's own address, for
 * relative links.
 */
export function prepareMarkdown(markdown: string, webUrl: string | null, pictures: PictureMode = 'refs'): PreparedMarkdown {
  const base = baseOf(webUrl);
  const images: string[] = [];
  // A comment may run over several lines, so which side of one a line is on is kept between lines.
  let inComment = false;
  const withoutComments = (line: string): string => {
    let rest = line;
    let kept = '';
    while (rest !== '') {
      if (inComment) {
        const end = rest.indexOf('-->');
        if (end < 0) return kept;
        rest = rest.slice(end + 3);
        inComment = false;
      } else {
        const start = rest.indexOf('<!--');
        if (start < 0) return kept + rest;
        kept += rest.slice(0, start);
        rest = rest.slice(start + 4);
        inComment = true;
      }
    }
    return kept;
  };
  const text = mapOutsideCode(markdown, (line) =>
    rewriteLinks(rewritePictures(htmlToMarkdown(withoutComments(line)), base, images, pictures), base),
  );
  return { text: text.trim(), images };
}

/** The words of each reference `img-N` in prepared text, by reference: the caption a picture is shown with. */
export function pictureAlts(text: string): Map<string, string> {
  const alts = new Map<string, string>();
  for (const match of text.matchAll(/!\[([^\]]*)\]\((img-\d+)\)/g)) {
    if (match[2] !== undefined && !alts.has(match[2])) alts.set(match[2], match[1] ?? '');
  }
  return alts;
}
