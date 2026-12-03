export type OverlayMode = 'bilingual' | 'translated' | 'hidden'

export interface DisplayCue {
  id: string
  start_ms: number
  end_ms: number
  source_text: string
  translated_text: string
}

export interface BufferStallInput {
  dubbingEnabled: boolean
  active: DisplayCue | null
  pausedForBuffering: boolean
  videoPaused: boolean
  userInitiated: boolean
}

export interface BufferStallDecision {
  pauseVideo: boolean
  resumeVideo: boolean
  pausedForBuffering: boolean
}

/**
 * Decides whether to auto-pause a video stalled on an untranslated cue or to
 * resume from such a stall. A user-initiated play/seek during a stall clears
 * the stall flag so the video never re-pauses itself into a permanent stall.
 */
export function decideBufferPause(input: BufferStallInput): BufferStallDecision {
  const {dubbingEnabled, active, pausedForBuffering, videoPaused, userInitiated} = input

  if (!dubbingEnabled) {
    return {pauseVideo: false, resumeVideo: false, pausedForBuffering: false}
  }

  if (pausedForBuffering && userInitiated) {
    return {pauseVideo: false, resumeVideo: false, pausedForBuffering: false}
  }

  if (active && !active.translated_text) {
    if (!videoPaused) {
      return {pauseVideo: true, resumeVideo: false, pausedForBuffering: true}
    }
    return {pauseVideo: false, resumeVideo: false, pausedForBuffering}
  }

  if (pausedForBuffering) {
    return {pauseVideo: false, resumeVideo: true, pausedForBuffering: false}
  }
  return {pauseVideo: false, resumeVideo: false, pausedForBuffering}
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
