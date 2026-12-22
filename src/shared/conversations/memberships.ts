import { VaultAPI, type ApiClient } from '@/lib/api';
import type { DocumentSpaceMembershipDto } from '@/types';
import { unwrapApiResult } from '@/types/api/result';

/** The spaces a document is filed in. */
export const fetchMemberships = async (documentId: string, api: ApiClient = VaultAPI): Promise<DocumentSpaceMembershipDto[]> =>
  unwrapApiResult(await api.listDocumentSpaceMemberships(documentId));
