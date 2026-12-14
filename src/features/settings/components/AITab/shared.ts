/**
 * Shared constants and utilities for AI settings sub-tabs.
 */

import type { CustomToolSettings as ApiCustomToolSettings } from '@/types/api/settings';

export type CustomToolPreset = {
  id: string;
  label: string;
  summary: string;
  docsUrl?: string;
  tool: ApiCustomToolSettings;
};

/**
 * Starter templates for custom JSON HTTP tools.
 *
 * Academic and web search engines (SearXNG, OpenAlex, Crossref, Semantic Scholar,
 * Europe PMC, Brave, Tavily, Exa) are first-class native finders in
 * `Settings -> Search & Indexing -> Web Sources`, so presets here focus on
 * general JSON REST endpoints that are not built into Web Sources.
 */
export const CUSTOM_TOOL_PRESETS: CustomToolPreset[] = [
  {
    id: 'openlibrary_search',
    label: 'Open Library',
    summary: 'Books, editions, and bibliographic records',
    docsUrl: 'https://openlibrary.org/dev/docs/api/search',
    tool: {
      enabled: true,
      name: 'openlibrary_search',
      description: 'Search books and editions via Open Library (free, no API key)',
      endpoint: 'https://openlibrary.org/search.json',
      queryParam: 'q',
      maxResultsParam: 'limit',
      defaultMaxResults: 10,
    },
  },
  {
    id: 'hn_algolia_search',
    label: 'Hacker News (Algolia)',
    summary: 'Technical stories and discussions via the public Algolia JSON API',
    docsUrl: 'https://hn.algolia.com/api',
    tool: {
      enabled: true,
      name: 'hn_search',
      description: 'Search Hacker News stories and discussions',
      endpoint: 'https://hn.algolia.com/api/v1/search',
      queryParam: 'query',
      maxResultsParam: 'hitsPerPage',
      defaultMaxResults: 10,
    },
  },
  {
    id: 'npm_registry_search',
    label: 'npm Registry',
    summary: 'JavaScript and TypeScript package metadata from registry.npmjs.org',
    docsUrl: 'https://github.com/npm/registry/blob/main/docs/REGISTRY-API.md',
    tool: {
      enabled: true,
      name: 'npm_package_search',
      description: 'Search npm packages and versions',
      endpoint: 'https://registry.npmjs.org/-/v1/search',
      queryParam: 'text',
      maxResultsParam: 'size',
      defaultMaxResults: 10,
    },
  },
  {
    id: 'crates_io_search',
    label: 'crates.io Registry',
    summary: 'Rust crate listings and metadata from crates.io',
    docsUrl: 'https://crates.io/data-access',
    tool: {
      enabled: true,
      name: 'crates_search',
      description: 'Search Rust crates on crates.io',
      endpoint: 'https://crates.io/api/v1/crates',
      queryParam: 'q',
      maxResultsParam: 'per_page',
      defaultMaxResults: 10,
    },
  },
];

export { NUMBER_FIELD_CLASS, ROW_ACTION_CLASS, SWITCH_CLASS } from '../settingsStyles';

export const normalizeCustomTool = (tool: ApiCustomToolSettings): ApiCustomToolSettings => {
  const maxResults = Number.isFinite(tool.defaultMaxResults)
    ? Math.max(1, Math.round(tool.defaultMaxResults))
    : 5;
  const maxResultsParam = (tool.maxResultsParam || '').trim();

  return {
    enabled: tool.enabled,
    name: tool.name.trim(),
    description: tool.description.trim(),
    endpoint: tool.endpoint.trim(),
    queryParam: tool.queryParam.trim(),
    maxResultsParam: maxResultsParam.length > 0 ? maxResultsParam : null,
    defaultMaxResults: maxResults,
  };
};
