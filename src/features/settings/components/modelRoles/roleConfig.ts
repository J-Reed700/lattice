/**
 * Role configuration for model assignment.
 *
 * A single source of truth for the five roles a model can fulfill:
 * - `chat`      — primary LLM used for user-facing conversation
 * - `utility`   — fast small model for HyDE expansion, routing, intent
 * - `embedding` — semantic vector generator for search
 * - `learning`  — the model every learning job runs on; never a chat's
 * - `verifier`  — audits a lesson's claims before it publishes, for courses
 *                 that opt in
 *
 * Adding a role is a one-object append here: every consumer picks it up.
 * Downloaded Chat, Utility and Embedding assignments live as model row flags.
 * Connected Chat models use the provider setting; connected Utility models,
 * Learning and Verifier use model references. Every connection offers the
 * same four language-model roles.
 */

import type { ActiveModels } from '@/lib/bindings';
import type { LLMSettings } from '@/types/api/settings';
import type { DownloadedModel } from '@/types/downloadedModels';
import { modelRefForRow, sameModelRef } from '@/utils/chatModelSelection';

export type RoleId = 'chat' | 'utility' | 'embedding' | 'learning' | 'verifier';

export type ConnectionRole = Exclude<RoleId, 'embedding'>;
export const CONNECTION_ROLES: ReadonlyArray<ConnectionRole> = ['chat', 'utility', 'learning', 'verifier'];

export interface RoleDescriptor {
  id: RoleId;
  label: string;
  /** What the role is used for, in a few words. */
  purpose: string;
  /** Short verb used on buttons — "Set as Chat", "Set as Utility", etc. */
  assignLabel: string;
  /** Verb shown while the button is mid-flight. */
  pendingLabel: string;
  /** Verb shown when the role is already assigned. */
  activeLabel: string;
  /** Whether `model` holds this role now, given the saved settings and what the backend runs. */
  isActive: (
    model: DownloadedModel,
    settings: LLMSettings | undefined,
    active: ActiveModels | null | undefined,
  ) => boolean;
  /** Model types allowed for this role. Cards hide the button otherwise. */
  allowedTypes: ReadonlyArray<string>;
  /** Short helper text shown under the button / in the Ollama meta-card. */
  hint: string;
}

/**
 * The row is the utility model. A utility reference in Settings (the
 * llama.cpp or a cloud connection) wins over the row flag, so the flag counts only
 * while no reference is saved.
 */
export function isUtilityModel(model: DownloadedModel, settings: LLMSettings | undefined): boolean {
  return model.is_active_for_utility && !settings?.utilityModel;
}

/** The row names the model Settings saved as the Learning model. */
export function isLearningModel(model: DownloadedModel, settings: LLMSettings | undefined): boolean {
  return sameModelRef(settings?.learningModel, modelRefForRow(model, settings));
}

/** The row names the model Settings saved as the Verifier model. */
export function isVerifierModel(model: DownloadedModel, settings: LLMSettings | undefined): boolean {
  return sameModelRef(settings?.verifierModel, modelRefForRow(model, settings));
}

/** Roles saved in Settings as a model reference rather than a row flag. */
export function isReferenceRole(role: RoleId): role is 'learning' | 'verifier' {
  return role === 'learning' || role === 'verifier';
}

export const ROLES: ReadonlyArray<RoleDescriptor> = [
  {
    id: 'chat',
    label: 'Chat',
    purpose: 'Conversations',
    assignLabel: 'Set as Chat',
    pendingLabel: 'Setting…',
    activeLabel: 'Active (Chat)',
    isActive: (model, settings, active) => sameModelRef(active?.chat[0], modelRefForRow(model, settings)),
    allowedTypes: ['language_model', 'chat', 'cloud'],
    hint: 'The main model that answers the user.',
  },
  {
    id: 'utility',
    label: 'Utility',
    purpose: 'Background tasks',
    assignLabel: 'Set as Utility',
    pendingLabel: 'Setting…',
    activeLabel: 'Active (Utility)',
    isActive: isUtilityModel,
    allowedTypes: ['language_model', 'chat', 'cloud'],
    hint: 'Fast small model for query expansion and routing (HyDE).',
  },
  {
    id: 'embedding',
    label: 'Embedding',
    purpose: 'Library search',
    assignLabel: 'Set as Embedding',
    pendingLabel: 'Setting…',
    activeLabel: 'Active (Embedding)',
    isActive: (model) => model.is_active_for_embedding,
    allowedTypes: ['text_embeddings', 'embedding'],
    hint: 'Generates vectors for semantic search.',
  },
  {
    id: 'learning',
    label: 'Learning',
    purpose: 'Lessons and study decks',
    assignLabel: 'Set as Learning',
    pendingLabel: 'Setting…',
    activeLabel: 'Active (Learning)',
    isActive: isLearningModel,
    allowedTypes: ['language_model', 'chat', 'cloud'],
    hint: 'Prepares lessons, outlines, practice and study decks. Needs a large context window.',
  },
  {
    id: 'verifier',
    label: 'Verifier',
    purpose: 'Lesson statement audits',
    assignLabel: 'Set as Verifier',
    pendingLabel: 'Setting…',
    activeLabel: 'Active (Verifier)',
    isActive: isVerifierModel,
    allowedTypes: ['language_model', 'chat', 'cloud'],
    hint: 'Audits every statement of a lesson against its cited passages before it publishes.',
  },
];

/** The descriptor for one role; every {@link RoleId} has one in {@link ROLES}. */
export function roleDescriptor(id: RoleId): RoleDescriptor {
  const descriptor = ROLES.find((role) => role.id === id);
  if (!descriptor) throw new Error(`No role descriptor for ${id}`);
  return descriptor;
}

export function canModelFulfillRole(
  model: Pick<DownloadedModel, 'model_type'>,
  role: RoleDescriptor,
): boolean {
  return role.allowedTypes.includes(model.model_type);
}
