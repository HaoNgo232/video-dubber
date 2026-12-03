import {
  buildJson3Url,
  extractCaptionTracksFromPlayerResponse,
  parseJson3Events,
  selectBestCaptionTrack,
  type CaptionTrack
} from '../lib/youtubeCaptions'
import {
  segmentCaptionsIntoSentences,
  type SubtitleCue
} from '../lib/sentenceSegmenter'

export function extractVideoId(urlString: string = location.href): string | null {
  try {
    const url = new URL(urlString)
    const v = url.searchParams.get('v')
    if (v) return v
    const shortsMatch = url.pathname.match(/\/shorts\/([^/?]+)/)
    if (shortsMatch) return shortsMatch[1]
    return null
  } catch {
    return null
  }
}

function extractBalancedJson(source: string, startBraceIndex: number): unknown | null {
  let depth = 0
  let inString = false
  let escaped = false

  for (let i = startBraceIndex; i < source.length; i++) {
    const ch = source[i]
    if (escaped) {
      escaped = false
      continue
    }
    if (ch === '\\' && inString) {
      escaped = true
      continue
    }
    if (ch === '"') {
      inString = !inString
      continue
    }
    if (inString) continue
    if (ch === '{') {
      depth++
    } else if (ch === '}') {
      depth--
      if (depth === 0) {
        try {
          return JSON.parse(source.slice(startBraceIndex, i + 1))
        } catch {
          return null
        }
      }
    }
  }
  return null
}

function findPlayerResponseInText(text: string): unknown | null {
  const markers = [
    'var ytInitialPlayerResponse =',
    'ytInitialPlayerResponse =',
    '"playerResponse":'
  ]
  for (const marker of markers) {
    const idx = text.indexOf(marker)
    if (idx === -1) continue
    const braceIdx = text.indexOf('{', idx + marker.length)
    if (braceIdx === -1) continue
    const parsed = extractBalancedJson(text, braceIdx)
    if (parsed) return parsed
  }
  return null
}

export async function extractCaptionTracksForCurrentPage(): Promise<CaptionTrack[]> {
  // 1. Scan inline <script> tags in the current DOM (works in MV3 isolated world).
  const scripts = Array.from(document.scripts)
  for (const script of scripts) {
    const text = script.textContent
    if (!text || !text.includes('captionTracks')) continue
    const playerResponse = findPlayerResponseInText(text)
    if (playerResponse) {
      const tracks = extractCaptionTracksFromPlayerResponse(playerResponse)
      if (tracks.length > 0) return tracks
    }
  }

  // 2. Fallback: fetch the current watch page HTML (handles SPA navigations where
  // inline <script> tags still hold the initial video's playerResponse).
  try {
    const res = await fetch(location.href, {credentials: 'include'})
    if (res.ok) {
      const html = await res.text()
      const playerResponse = findPlayerResponseInText(html)
      if (playerResponse) {
        return extractCaptionTracksFromPlayerResponse(playerResponse)
      }
    }
  } catch {
    // Ignore network errors here; caller handles empty tracks gracefully.
  }

  return []
}

export async function fetchSegmentedCuesForVideo(
  preferredLang = 'en'
): Promise<{track: CaptionTrack; cues: SubtitleCue[]} | null> {
  const tracks = await extractCaptionTracksForCurrentPage()
  const track = selectBestCaptionTrack(tracks, preferredLang)
  if (!track) return null

  const json3Url = buildJson3Url(track.baseUrl)
  const response = await fetch(json3Url, {credentials: 'include'})
  if (!response.ok) {
    throw new Error(`Failed to fetch timedtext json3 (${response.status})`)
  }

  const rawText = await response.text()
  if (!rawText.trim()) {
    return null
  }

  const payload: unknown = JSON.parse(rawText)
  const events = parseJson3Events(payload)
  const cues = segmentCaptionsIntoSentences(events)
  return {track, cues}
}
