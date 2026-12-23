import { describe, expect, it } from 'vitest';

import { TUNING_GROUPS } from './retrievalTuningFields';
import { normalizeNumericSetting } from './SettingControls';

describe('retrievalTuningFields', () => {
  it('groups every knob with sane bounds', () => {
    expect(TUNING_GROUPS.map((group) => group.title)).toContain('Reranking');
    for (const field of TUNING_GROUPS.flatMap((group) => group.fields)) {
      expect(field.min).toBeLessThanOrEqual(field.max ?? Infinity);
    }
  });

  it('rounds whole-number fields without a ceiling, and clamps and keeps two decimals for ratios', () => {
    const whole = { key: 'deepResearchDepth', label: '', min: 1, step: 1 } as const;
    const ratio = { key: 'sufficiencyMinTopScore', label: '', min: 0, max: 1, step: 0.01, decimals: 2 } as const;
    expect(normalizeNumericSetting(300, whole)).toBe(300);
    expect(normalizeNumericSetting(0, whole)).toBe(1);
    expect(normalizeNumericSetting(2.6, whole)).toBe(3);
    expect(normalizeNumericSetting(0.12345, ratio)).toBe(0.12);
    expect(normalizeNumericSetting(-1, ratio)).toBe(0);
  });
});
