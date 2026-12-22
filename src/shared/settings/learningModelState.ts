import type { LLMSettings } from '@/types/api/settings';
import type { DownloadedModel } from '@/types/downloadedModels';
import { modelRefLabel } from '@/utils/chatModelSelection';

type LearningModelState =
  | { kind: 'unset' }
  | { kind: 'unavailable'; message: string }
  | { kind: 'set' };

/** Whether learning work has a model it can run on, as far as Settings and the rows know. */
export function learningModelState(settings: LLMSettings, models: DownloadedModel[]): LearningModelState {
  const ref = settings.learningModel;
  if (!ref) return { kind: 'unset' };
  const label = modelRefLabel(ref, models);
  switch (ref.kind) {
    case 'local':
      return models.some((model) => model.model_id === ref.model_id)
        ? { kind: 'set' }
        : { kind: 'unavailable', message: `Learning model ${label} is not downloaded any more` };
    case 'ollama':
      return settings.ollamaUrl.trim()
        ? { kind: 'set' }
        : { kind: 'unavailable', message: `Learning model ${label} runs on Ollama, and no Ollama connection is configured` };
    case 'llama_cpp':
      return settings.llamaCpp.url.trim()
        ? { kind: 'set' }
        : { kind: 'unavailable', message: `Learning model ${label} runs on llama.cpp, and no llama.cpp connection is configured` };
    case 'cloud':
      return { kind: 'set' };
  }
}
