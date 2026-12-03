export interface CaptionTrack {
  baseUrl: string
  languageCode: string
  kind?: string
  name?: {simpleText?: string; runs?: Array<{text?: string}>}
  isTranslatable?: boolean
}

export interface Json3Seg {
  utf8?: string
  tOffsetMs?: number
}

export interface Json3Event {
  tStartMs?: number
  dDurationMs?: number
  segs?: Json3Seg[]
}

export interface Json3Payload {
  events?: Json3Event[]
}

export interface ParsedCaptionSeg {
  text: string
  offsetMs: number
}

export interface ParsedCaptionEvent {
  startMs: number
  endMs: number
  segs: ParsedCaptionSeg[]
}

/**
 * Extracts `captionTracks` from a YouTube `ytInitialPlayerResponse` object.
 */
export function extractCaptionTracksFromPlayerResponse(
  playerResponse: unknown
): CaptionTrack[] {
  if (!playerResponse || typeof playerResponse !== 'object') {
    return []
  }

  const pr = playerResponse as {
    captions?: {
      playerCaptionsTracklistRenderer?: {
        captionTracks?: unknown
      }
    }
  }

  const rawTracks = pr.captions?.playerCaptionsTracklistRenderer?.captionTracks
  if (!Array.isArray(rawTracks)) {
    return []
  }

  return rawTracks.filter((item): item is CaptionTrack => {
    if (!item || typeof item !== 'object') return false
    const track = item as Partial<CaptionTrack>
    return (
      typeof track.baseUrl === 'string' &&
      track.baseUrl.length > 0 &&
      typeof track.languageCode === 'string'
    )
  })
}

/**
 * Selects the best caption track: manual tracks first, then `kind: "asr"`,
 * preferring `preferredLang` within each tier.
 */
export function selectBestCaptionTrack(
  tracks: CaptionTrack[],
  preferredLang = 'en'
): CaptionTrack | null {
  if (tracks.length === 0) return null

  const normalizedPref = preferredLang.toLowerCase()
  const matchesPref = (t: CaptionTrack) =>
    t.languageCode.toLowerCase() === normalizedPref ||
    t.languageCode.toLowerCase().startsWith(`${normalizedPref}-`)

  const manualTracks = tracks.filter((t) => t.kind !== 'asr')
  const asrTracks = tracks.filter((t) => t.kind === 'asr')

  return (
    manualTracks.find(matchesPref) ??
    manualTracks[0] ??
    asrTracks.find(matchesPref) ??
    asrTracks[0] ??
    null
  )
}

/**
 * Ensures the timedtext URL requests `fmt=json3`.
 */
export function buildJson3Url(baseUrl: string): string {
  const url = new URL(baseUrl)
  url.searchParams.set('fmt', 'json3')
  return url.toString()
}

/**
 * Parses a YouTube `timedtext?fmt=json3` payload into normalized caption events,
 * skipping events that only contain whitespace or newlines.
 */
export function parseJson3Events(payload: unknown): ParsedCaptionEvent[] {
  if (!payload || typeof payload !== 'object') {
    return []
  }

  const events = (payload as Json3Payload).events
  if (!Array.isArray(events)) {
    return []
  }

  const parsed: ParsedCaptionEvent[] = []
  for (const ev of events) {
    if (!ev || typeof ev.tStartMs !== 'number' || !Array.isArray(ev.segs)) {
      continue
    }

    const segs: ParsedCaptionSeg[] = []
    for (const seg of ev.segs) {
      if (!seg || typeof seg.utf8 !== 'string') continue
      const normalized = seg.utf8.replace(/\r?\n/g, ' ')
      if (normalized.trim().length === 0 && segs.length === 0) {
        continue
      }
      segs.push({
        text: normalized,
        offsetMs: typeof seg.tOffsetMs === 'number' && seg.tOffsetMs >= 0 ? seg.tOffsetMs : 0
      })
    }

    const combinedText = segs.map((s) => s.text).join('').trim()
    if (combinedText.length === 0) {
      continue
    }

    const startMs = Math.max(0, Math.round(ev.tStartMs))
    const durationMs =
      typeof ev.dDurationMs === 'number' && ev.dDurationMs > 0
        ? Math.round(ev.dDurationMs)
        : 0
    parsed.push({
      startMs,
      endMs: startMs + durationMs,
      segs
    })
  }

  return parsed
}
