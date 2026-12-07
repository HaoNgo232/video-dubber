export type OverlayMode = 'bilingual' | 'translated' | 'hidden'

export interface DisplayCue {
  id: string
  start_ms: number
  end_ms: number
  source_text: string
  translated_text: string
  tts_text?: string
}

/**
 * Finds the cue active at `currentTimeMs` using binary search on sorted cues.
 */
export function findActiveCue<T extends DisplayCue>(
  cues: T[],
  currentTimeMs: number
): T | null {
  let low = 0
  let high = cues.length - 1

  while (low <= high) {
    const mid = (low + high) >> 1
    const cue = cues[mid]
    if (currentTimeMs < cue.start_ms) {
      high = mid - 1
    } else if (currentTimeMs >= cue.end_ms) {
      low = mid + 1
    } else {
      return cue
    }
  }

  return null
}
