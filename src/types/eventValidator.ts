/**
 * Lightweight, zero-dependency runtime schema validators for Tauri IPC events.
 *
 * Keeps the initial route bundle free of heavy schema libraries while providing
 * strict runtime validation, unknown-key stripping, and structured error reports
 * at the IPC boundary.
 */

export interface ValidationIssue {
  path: string[];
  message: string;
}

export class EventValidationError extends Error {
  readonly issues: ValidationIssue[];

  constructor(issues: ValidationIssue[]) {
    super(
      issues
        .map((issue) => (issue.path.length > 0 ? `${issue.path.join('.')}: ${issue.message}` : issue.message))
        .join('; ')
    );
    this.name = 'EventValidationError';
    this.issues = issues;
  }

  format(): string {
    return this.issues
      .map((issue) =>
        issue.path.length > 0 ? `✖ ${issue.message} (at ${issue.path.join('.')})` : `✖ ${issue.message}`
      )
      .join('\n');
  }
}

export type SafeParseResult<T> =
  | { success: true; data: T }
  | { success: false; error: EventValidationError };

type ParseInternal<T> = (input: unknown, path: string[], issues: ValidationIssue[]) => { ok: true; value: T } | { ok: false };

export interface EventValidator<T> {
  readonly _parse: ParseInternal<T>;
  parse(input: unknown): T;
  safeParse(input: unknown): SafeParseResult<T>;
}

export type InferEvent<S> = S extends EventValidator<infer T> ? T : never;

function makeValidator<T>(_parse: ParseInternal<T>): EventValidator<T> {
  return {
    _parse,
    safeParse(input: unknown): SafeParseResult<T> {
      const issues: ValidationIssue[] = [];
      const result = _parse(input, [], issues);
      if (result.ok) return { success: true, data: result.value };
      return { success: false, error: new EventValidationError(issues) };
    },
    parse(input: unknown): T {
      const result = this.safeParse(input);
      if (!result.success) throw result.error;
      return result.data;
    },
  };
}

function isPlainRecord(input: unknown): input is Record<string, unknown> {
  return typeof input === 'object' && input !== null && !Array.isArray(input);
}

type ShapeOutput<S extends Record<string, EventValidator<unknown>>> = {
  [K in keyof S as undefined extends InferEvent<S[K]> ? never : K]: InferEvent<S[K]>;
} & {
  [K in keyof S as undefined extends InferEvent<S[K]> ? K : never]?: InferEvent<S[K]>;
};

type Prettify<T> = { [K in keyof T]: T[K] } & {};

export const v = {
  string(): EventValidator<string> {
    return makeValidator<string>((input, path, issues) => {
      if (typeof input === 'string') return { ok: true, value: input };
      issues.push({ path, message: `Expected string, received ${typeof input}` });
      return { ok: false };
    });
  },

  number(): EventValidator<number> {
    return makeValidator<number>((input, path, issues) => {
      if (typeof input === 'number' && Number.isFinite(input)) return { ok: true, value: input };
      issues.push({ path, message: `Expected finite number, received ${typeof input}` });
      return { ok: false };
    });
  },

  boolean(): EventValidator<boolean> {
    return makeValidator<boolean>((input, path, issues) => {
      if (typeof input === 'boolean') return { ok: true, value: input };
      issues.push({ path, message: `Expected boolean, received ${typeof input}` });
      return { ok: false };
    });
  },

  literal<const T extends string | number | boolean>(expected: T): EventValidator<T> {
    return makeValidator<T>((input, path, issues) => {
      if (input === expected) return { ok: true, value: expected };
      issues.push({ path, message: `Expected literal ${JSON.stringify(expected)}` });
      return { ok: false };
    });
  },

  enum<const T extends readonly [string, ...string[]]>(values: T): EventValidator<T[number]> {
    const allowed = new Set<string>(values);
    return makeValidator<T[number]>((input, path, issues) => {
      if (typeof input === 'string' && allowed.has(input)) {
        return { ok: true, value: input as T[number] };
      }
      issues.push({ path, message: `Expected one of ${values.join(' | ')}` });
      return { ok: false };
    });
  },

  nullable<T>(inner: EventValidator<T>): EventValidator<T | null> {
    return makeValidator<T | null>((input, path, issues) => {
      if (input === null) return { ok: true, value: null };
      return inner._parse(input, path, issues);
    });
  },

  optional<T>(inner: EventValidator<T>): EventValidator<T | undefined> {
    return makeValidator<T | undefined>((input, path, issues) => {
      if (input === undefined) return { ok: true, value: undefined };
      return inner._parse(input, path, issues);
    });
  },

  array<T>(item: EventValidator<T>): EventValidator<T[]> {
    return makeValidator<T[]>((input, path, issues) => {
      if (!Array.isArray(input)) {
        issues.push({ path, message: `Expected array, received ${typeof input}` });
        return { ok: false };
      }
      const out: T[] = [];
      let allOk = true;
      for (let i = 0; i < input.length; i += 1) {
        const parsed = item._parse(input[i], [...path, String(i)], issues);
        if (parsed.ok) out.push(parsed.value);
        else allOk = false;
      }
      return allOk ? { ok: true, value: out } : { ok: false };
    });
  },

  object<S extends Record<string, EventValidator<unknown>>>(
    shape: S
  ): EventValidator<Prettify<ShapeOutput<S>>> {
    const entries = Object.entries(shape);
    return makeValidator<Prettify<ShapeOutput<S>>>((input, path, issues) => {
      if (!isPlainRecord(input)) {
        issues.push({ path, message: `Expected object, received ${input === null ? 'null' : typeof input}` });
        return { ok: false };
      }
      const out: Record<string, unknown> = {};
      let allOk = true;
      for (const [key, validator] of entries) {
        const parsed = validator._parse(input[key], [...path, key], issues);
        if (parsed.ok) {
          if (parsed.value !== undefined) out[key] = parsed.value;
        } else {
          allOk = false;
        }
      }
      return allOk ? { ok: true, value: out as Prettify<ShapeOutput<S>> } : { ok: false };
    });
  },

  discriminatedUnion<
    K extends string,
    V extends readonly [EventValidator<Record<K, string>>, ...EventValidator<Record<K, string>>[]],
  >(
    discriminator: K,
    variants: V
  ): EventValidator<InferEvent<V[number]>> {
    return makeValidator<InferEvent<V[number]>>((input, path, issues) => {
      if (!isPlainRecord(input)) {
        issues.push({ path, message: `Expected object, received ${input === null ? 'null' : typeof input}` });
        return { ok: false };
      }
      const tag = input[discriminator];
      if (typeof tag !== 'string') {
        issues.push({
          path: [...path, discriminator],
          message: `Expected string discriminator '${discriminator}'`,
        });
        return { ok: false };
      }
      for (const variant of variants) {
        const probeIssues: ValidationIssue[] = [];
        const parsed = variant._parse(input, path, probeIssues);
        if (parsed.ok) {
          return { ok: true, value: parsed.value as InferEvent<V[number]> };
        }
        // If this variant matched the discriminator value, report its field issues directly.
        const matchedDiscriminator = !probeIssues.some(
          (issue) =>
            issue.path.length === path.length + 1 &&
            issue.path[path.length] === discriminator
        );
        if (matchedDiscriminator) {
          issues.push(...probeIssues);
          return { ok: false };
        }
      }
      issues.push({
        path: [...path, discriminator],
        message: `Invalid discriminator value ${JSON.stringify(tag)}`,
      });
      return { ok: false };
    });
  },
};
