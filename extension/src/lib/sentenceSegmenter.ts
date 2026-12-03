import type {ParsedCaptionEvent} from './youtubeCaptions'

export interface SubtitleCue {
  id: string
  start_ms: number
  end_ms: number
  text: string
}

export interface SegmentationOptions {
  /** Split if silence gap between segments reaches this threshold (ms). Default: 900 */
  silenceGapMs?: number
  /** Split if accumulated sentence exceeds this character length. Default: 140 */
  maxChars?: number
  /** Split if accumulated sentence exceeds this duration (ms). Default: 10000 */
  maxDurationMs?: number
}

interface TimedToken {
  text: string
  startMs: number
  endMs: number
}

const SENTENCE_END_RE = /[.!?。！？;]\s*$/
const CLAUSE_END_RE = /[,，、:]\s*$/

/**
 * Flattens parsed `json3` events into individual timed tokens so we can merge
 * across event boundaries and split cleanly at sentence boundaries.
 */
function flattenEventsToTokens(events: ParsedCaptionEvent[]): TimedToken[] {
  const tokens: TimedToken[] = []

  for (let eIdx = 0; eIdx < events.length; eIdx++) {
    const ev = events[eIdx]
    const nextEventStart = events[eIdx + 1]?.startMs
    const fallbackEventEnd =
      ev.endMs > ev.startMs
        ? ev.endMs
        : nextEventStart && nextEventStart > ev.startMs
          ? nextEventStart
          : ev.startMs + 500

    for (let sIdx = 0; sIdx < ev.segs.length; sIdx++) {
      const seg = ev.segs[sIdx]
      const segStart = ev.startMs + seg.offsetMs
      const nextSeg = ev.segs[sIdx + 1]
      const segEnd = nextSeg
        ? Math.max(segStart, ev.startMs + nextSeg.offsetMs)
        : Math.max(segStart + 200, fallbackEventEnd)

      tokens.push({
        text: seg.text,
        startMs: segStart,
        endMs: segEnd
      })
    }
  }

  return tokens
}

function normalizeCueText(raw: string): string {
  return raw.replace(/\s+/g, ' ').trim()
}

function splitAtWordBoundaries(text: string, maxChars: number): string[] {
  if (text.length <= maxChars || maxChars <= 0) return [text]
  const chunks: string[] = []
  let remaining = text
  while (remaining.length > maxChars) {
    let splitIdx = remaining.lastIndexOf(' ', maxChars)
    if (splitIdx <= 0) {
      splitIdx = maxChars
    }
    const chunk = remaining.slice(0, splitIdx).trim()
    if (chunk.length > 0) chunks.push(chunk)
    remaining = remaining.slice(splitIdx).trimStart()
  }
  if (remaining.length > 0) chunks.push(remaining)
  return chunks
}

/**
 * Segments YouTube `json3` caption events into coherent sentences suitable for
 * batch translation and TTS synthesis. Never emits word-by-word cues for
 * multi-word captions.
 */
export function segmentCaptionsIntoSentences(
  events: ParsedCaptionEvent[],
  options: SegmentationOptions = {}
): SubtitleCue[] {
  const silenceGapMs = options.silenceGapMs ?? 900
  const maxChars = options.maxChars ?? 140
  const maxDurationMs = options.maxDurationMs ?? 10000

  const tokens = flattenEventsToTokens(events)
  if (tokens.length === 0) return []

  const cues: SubtitleCue[] = []
  let bufText = ''
  let bufStartMs = 0
  let bufEndMs = 0
  let prevCueEndMs = 0

  const flush = () => {
    const text = normalizeCueText(bufText)
    if (text.length === 0) {
      bufText = ''
      return
    }
    const start_ms = Math.max(prevCueEndMs, bufStartMs)
    const end_ms = Math.max(start_ms + 500, bufEndMs)
    const chunks = splitAtWordBoundaries(text, maxChars)
    if (chunks.length === 1) {
      cues.push({
        id: String(cues.length + 1),
        start_ms,
        end_ms,
        text: chunks[0]
      })
      prevCueEndMs = end_ms
    } else {
      const totalChars = chunks.reduce((sum, c) => sum + c.length, 0) || 1
      const totalDuration = end_ms - start_ms
      let cursor = start_ms
      for (let i = 0; i < chunks.length; i++) {
        const chunk = chunks[i]
        const isLast = i === chunks.length - 1
        const chunkStart = Math.max(prevCueEndMs, cursor)
        const sliceMs = Math.max(200, Math.round((totalDuration * chunk.length) / totalChars))
        const chunkEnd = isLast ? Math.max(chunkStart + 200, end_ms) : chunkStart + sliceMs
        cues.push({
          id: String(cues.length + 1),
          start_ms: chunkStart,
          end_ms: chunkEnd,
          text: chunk
        })
        prevCueEndMs = chunkEnd
        cursor = chunkEnd
      }
    }
    bufText = ''
  }

  for (const token of tokens) {
    const trimmedToken = token.text.trim()
    if (trimmedToken.length === 0) {
      if (bufText.length > 0) {
        bufText += token.text
        bufEndMs = Math.max(bufEndMs, token.endMs)
      }
      continue
    }

    if (bufText.length === 0) {
      bufStartMs = token.startMs
      bufEndMs = token.endMs
      bufText = token.text
    } else {
      const gap = token.startMs - bufEndMs
      const candidateText = normalizeCueText(bufText + token.text)
      const candidateDuration = token.endMs - bufStartMs

      const hitSilenceGap = gap >= silenceGapMs
      const hitMaxChars = candidateText.length > maxChars
      const hitMaxDuration =
        candidateDuration > maxDurationMs &&
        (CLAUSE_END_RE.test(bufText) || candidateText.length > maxChars * 0.6)

      if (hitSilenceGap || hitMaxChars || hitMaxDuration) {
        flush()
        bufStartMs = token.startMs
        bufEndMs = token.endMs
        bufText = token.text
      } else {
        bufText += token.text
        bufEndMs = Math.max(bufEndMs, token.endMs)
      }
    }

    if (SENTENCE_END_RE.test(bufText)) {
      flush()
    }
  }

  flush()
  return cues
}
