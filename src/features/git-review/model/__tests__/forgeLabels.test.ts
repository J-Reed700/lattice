import { describe, expect, it } from 'vitest';

import type * as Wire from '@/lib/bindings';

import { capabilitiesFixture, READ_ONLY_CAPABILITIES } from '../../components/forge/__tests__/forgeFixtures';
import {
  allowedVerdicts,
  EVERY_HOST_NAME,
  EVERY_NOUN_PLURAL,
  forgeLabels,
  SELF_HOSTED_KINDS,
  WELL_KNOWN_HOSTS,
} from '../forgeLabels';

const KINDS: Wire.ForgeKindDto[] = ['github', 'gitlab'];

describe('the label table', () => {
  it('has a complete set of words for every kind of forge, and the same words to fill', () => {
    const neutral = forgeLabels(null);
    for (const kind of KINDS) {
      const labels = forgeLabels(kind);
      expect(Object.keys(labels).sort()).toEqual(Object.keys(neutral).sort());
      expect(Object.keys(labels.verdicts).sort()).toEqual(['approve', 'comment', 'requestChanges']);
      expect(Object.keys(labels.reviewerVerdicts).sort()).toEqual(['approved', 'changesRequested', 'commented', 'requested']);
      expect(labels.token?.scopes.length).toBeGreaterThan(0);
      expect(labels.Icon).toBeDefined();
    }
  });

  it('gives each forge its own name for a change request and its own reference prefix', () => {
    expect(forgeLabels('github')).toMatchObject({ host: 'GitHub', noun: 'pull request', nounTitle: 'Pull request', prefix: '#' });
    expect(forgeLabels('gitlab')).toMatchObject({ host: 'GitLab', noun: 'merge request', nounTitle: 'Merge request', prefix: '!' });
    expect(forgeLabels('github').nounPlural).toBe('pull requests');
    expect(forgeLabels('gitlab').nounPlural).toBe('merge requests');
  });

  it('is neutral for a host that is not known, and says so without naming a forge', () => {
    expect(forgeLabels(null)).toMatchObject({ host: 'the code host', noun: 'change request', token: null });
    expect(forgeLabels(undefined)).toBe(forgeLabels(null));
  });

  it('can name every forge at once, for text about hosts in general', () => {
    expect(EVERY_NOUN_PLURAL).toBe('pull requests and merge requests');
    expect(EVERY_HOST_NAME).toBe('GitHub or GitLab');
  });

  it('lists the two common hosts ready to connect, and the hosts of your own it can add', () => {
    expect(WELL_KNOWN_HOSTS).toEqual([
      { host: 'github.com', kind: 'github' },
      { host: 'gitlab.com', kind: 'gitlab' },
    ]);
    expect(SELF_HOSTED_KINDS.map((option) => option.kind)).toEqual(['github', 'gitlab']);
  });
});

describe('the verdicts a host allows', () => {
  it('offers every verdict where the host can approve and request changes', () => {
    expect(allowedVerdicts(capabilitiesFixture())).toEqual(['comment', 'approve', 'requestChanges']);
  });

  it('leaves out what the host cannot do, and always keeps Comment', () => {
    expect(allowedVerdicts(capabilitiesFixture({ requestChanges: false }))).toEqual(['comment', 'approve']);
    expect(allowedVerdicts(capabilitiesFixture({ approve: false }))).toEqual(['comment', 'requestChanges']);
    expect(allowedVerdicts(READ_ONLY_CAPABILITIES)).toEqual(['comment']);
  });
});
