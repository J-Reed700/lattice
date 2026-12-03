import type { TextSelector } from './types';

const encoder = new TextEncoder();

export interface Utf16Span {
  start: number;
  end: number;
}

function utf8Length(codePoint: number): number {
  if (codePoint <= 0x7f) return 1;
  if (codePoint <= 0x7ff) return 2;
  if (codePoint <= 0xffff) return 3;
  return 4;
}

/** Bytes of the UTF-8 encoding of text.slice(0, index). An index inside a surrogate pair counts from the pair's start. */
export function utf16ToByte(text: string, index: number): number {
  let clamped = Math.max(0, Math.min(index, text.length));
  if (clamped > 0 && clamped < text.length) {
    const code = text.charCodeAt(clamped);
    const prev = text.charCodeAt(clamped - 1);
    if (code >= 0xdc00 && code <= 0xdfff && prev >= 0xd800 && prev <= 0xdbff) {
      clamped -= 1;
    }
  }
  return encoder.encode(text.slice(0, clamped)).length;
}

/**
 * The UTF-16 range of `text` that holds bytes `[startByte, endByte)` of its UTF-8 form.
 * Null when either byte falls inside a character, past the end, or `endByte < startByte`.
 */
export function utf16Span(text: string, startByte: number, endByte: number): Utf16Span | null {
  if (
    !Number.isInteger(startByte) ||
    !Number.isInteger(endByte) ||
    startByte < 0 ||
    endByte < startByte
  ) {
    return null;
  }
  let start: number | null = startByte === 0 ? 0 : null;
  let end: number | null = endByte === 0 ? 0 : null;
  let byte = 0;
  let unit = 0;
  for (const char of text) {
    if (byte >= endByte) break;
    byte += utf8Length(char.codePointAt(0) ?? 0);
    unit += char.length;
    if (byte === startByte) start = unit;
    if (byte === endByte) end = unit;
  }
  return start !== null && end !== null ? { start, end } : null;
}

/** The UTF-16 index at that byte; null when the byte is past the end or inside a character. */
export function byteToUtf16(text: string, byte: number): number | null {
  return utf16Span(text, byte, byte)?.start ?? null;
}

/** The UTF-16 range a selector names in value; null unless value.slice(start, end) === selector.exact. */
export function rangeOf(value: string, selector: TextSelector): [number, number] | null {
  const span = utf16Span(value, selector.startByte, selector.endByte);
  if (!span) return null;
  if (value.slice(span.start, span.end) !== selector.exact) return null;
  return [span.start, span.end];
}
