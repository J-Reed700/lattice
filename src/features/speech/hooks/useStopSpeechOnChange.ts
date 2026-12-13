import { useEffect } from 'react';

import { stopActiveSpeech } from '../model/speechStopRegistry';

/**
 * Stops read-aloud when `key` changes or the caller unmounts: the page,
 * conversation or course being read has left the screen.
 */
export function useStopSpeechOnChange(key: unknown) {
  useEffect(() => () => stopActiveSpeech(), [key]);
}
