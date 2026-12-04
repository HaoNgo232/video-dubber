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
import {logEvent} from '../lib/logger'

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
  const currentVideoId = extractVideoId(location.href)
  // 1. Scan inline <script> tags in the current DOM (works in MV3 isolated world).
  const scripts = Array.from(document.scripts)
  for (const script of scripts) {
    const text = script.textContent
    if (!text || !text.includes('captionTracks')) continue
    const playerResponse = findPlayerResponseInText(text) as
      | {videoDetails?: {videoId?: string}}
      | null
    if (playerResponse) {
      const scriptVideoId = playerResponse.videoDetails?.videoId
      if (currentVideoId && scriptVideoId && scriptVideoId !== currentVideoId) {
        continue
      }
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

async function queryCapturedTimedTextUrl(videoId: string): Promise<string | null> {
  if (typeof performance !== 'undefined' && performance.getEntriesByType) {
    const entries = performance.getEntriesByType('resource')
    for (let i = entries.length - 1; i >= 0; i--) {
      const name = entries[i].name
      if (
        name.includes('/api/timedtext') &&
        name.includes('pot=') &&
        (!videoId || name.includes(`v=${videoId}`))
      ) {
        return name
      }
    }
  }

  if (typeof chrome !== 'undefined' && chrome.runtime?.sendMessage) {
    try {
      const res = (await chrome.runtime.sendMessage({
        type: 'GET_TIMEDTEXT_URL',
        videoId
      })) as {ok?: boolean; data?: string | null} | undefined
      if (res?.ok && res.data) return res.data
    } catch {
      // Ignore messaging errors.
    }
  }
  return null
}

async function resolvePotTimedTextUrl(videoId: string): Promise<string | null> {
  const existing = await queryCapturedTimedTextUrl(videoId)
  if (existing) return existing

  const ccBtn = document.querySelector<HTMLButtonElement>('.ytp-subtitles-button')
  if (!ccBtn) return null

  const wasPressed = ccBtn.getAttribute('aria-pressed') === 'true'
  if (!wasPressed) {
    ccBtn.click()
  }

  const deadline = Date.now() + 1800
  let captured: string | null = null
  while (Date.now() < deadline) {
    await new Promise((r) => setTimeout(r, 120))
    captured = await queryCapturedTimedTextUrl(videoId)
    if (captured) break
  }

  if (!wasPressed) {
    setTimeout(() => {
      if (ccBtn.getAttribute('aria-pressed') === 'true') {
        ccBtn.click()
      }
    }, 80)
  }
  return captured
}

export async function fetchSegmentedCuesForVideo(
  preferredLang = 'en'
): Promise<{track: CaptionTrack; cues: SubtitleCue[]} | null> {
  const tracks = await extractCaptionTracksForCurrentPage()
  const track = selectBestCaptionTrack(tracks, preferredLang)
  if (!track) return null

  const videoId = new URLSearchParams(location.search).get('v') ?? ''
  const potUrl = await resolvePotTimedTextUrl(videoId)
  if (potUrl) {
    logEvent('info', 'youtubeExtractor', `timedtext pot= hit for video ${videoId || 'unknown'}`)
  } else {
    logEvent('debug', 'youtubeExtractor', `timedtext pot= miss for video ${videoId || 'unknown'}, using track.baseUrl`)
  }
  const candidateBase = potUrl ?? (
    track.baseUrl.startsWith('http')
      ? track.baseUrl
      : new URL(track.baseUrl, location.origin).toString()
  )
  const json3Url = buildJson3Url(candidateBase)
  let rawText = ''
  try {
    const response = await fetch(json3Url, {credentials: 'include'})
    if (!response.ok) {
      logEvent('warn', 'youtubeExtractor', `timedtext fetch failed (${response.status})`)
      return null
    }
    rawText = await response.text()
  } catch (err) {
    logEvent('error', 'youtubeExtractor', `timedtext fetch error: ${String(err)}`)
    return null
  }
  if (!rawText.trim()) {
    return null
  }

  let payload: unknown
  try {
    payload = JSON.parse(rawText)
  } catch {
    logEvent('warn', 'youtubeExtractor', 'timedtext parse failed, falling back to transcribe-url')
    return null
  }
  const events = parseJson3Events(payload)
  const cues = segmentCaptionsIntoSentences(events)
  return {track, cues}
}
