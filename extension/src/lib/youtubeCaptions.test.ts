import {describe, expect, it} from 'vitest'
import {
  buildJson3Url,
  extractCaptionTracksFromPlayerResponse,
  parseJson3Events,
  selectBestCaptionTrack,
  type CaptionTrack
} from './youtubeCaptions'

describe('youtubeCaptions', () => {
  it('extracts captionTracks from YouTube playerResponse metadata', () => {
    const playerResponse = {
      captions: {
        playerCaptionsTracklistRenderer: {
          captionTracks: [
            {
              baseUrl: 'https://www.youtube.com/api/timedtext?v=abc&lang=en',
              languageCode: 'en',
              kind: 'asr',
              name: {simpleText: 'English (auto-generated)'}
            },
            {
              baseUrl: 'https://www.youtube.com/api/timedtext?v=abc&lang=en&tlang=',
              languageCode: 'en',
              name: {simpleText: 'English'}
            }
          ]
        }
      }
    }

    const tracks = extractCaptionTracksFromPlayerResponse(playerResponse)
    expect(tracks).toHaveLength(2)
    expect(tracks[0].kind).toBe('asr')
    expect(tracks[1].kind).toBeUndefined()
  })

  it('returns empty array when playerResponse has no captions', () => {
    expect(extractCaptionTracksFromPlayerResponse(null)).toEqual([])
    expect(extractCaptionTracksFromPlayerResponse({})).toEqual([])
    expect(extractCaptionTracksFromPlayerResponse({captions: {}})).toEqual([])
  })

  it('prioritizes manual tracks over asr tracks, preferring requested language', () => {
    const tracks: CaptionTrack[] = [
      {baseUrl: 'https://yt/asr-en', languageCode: 'en', kind: 'asr'},
      {baseUrl: 'https://yt/manual-fr', languageCode: 'fr'},
      {baseUrl: 'https://yt/manual-en', languageCode: 'en'}
    ]

    expect(selectBestCaptionTrack(tracks, 'en')?.baseUrl).toBe('https://yt/manual-en')
    expect(selectBestCaptionTrack(tracks, 'de')?.baseUrl).toBe('https://yt/manual-fr')

    const asrOnly: CaptionTrack[] = [
      {baseUrl: 'https://yt/asr-es', languageCode: 'es', kind: 'asr'},
      {baseUrl: 'https://yt/asr-en', languageCode: 'en', kind: 'asr'}
    ]
    expect(selectBestCaptionTrack(asrOnly, 'en')?.baseUrl).toBe('https://yt/asr-en')
    expect(selectBestCaptionTrack([])).toBeNull()
  })

  it('builds a timedtext URL with fmt=json3 without duplicating fmt param', () => {
    expect(buildJson3Url('https://www.youtube.com/api/timedtext?v=123&lang=en')).toBe(
      'https://www.youtube.com/api/timedtext?v=123&lang=en&fmt=json3'
    )
    expect(
      buildJson3Url('https://www.youtube.com/api/timedtext?v=123&fmt=srv3&lang=en')
    ).toBe('https://www.youtube.com/api/timedtext?v=123&fmt=json3&lang=en')
  })

  it('parses json3 events and skips empty/newline-only segments', () => {
    const json3 = {
      events: [
        {tStartMs: 0, dDurationMs: 5000, segs: [{utf8: '\n'}]},
        {
          tStartMs: 1200,
          dDurationMs: 2400,
          segs: [
            {utf8: 'Hello'},
            {utf8: ' world', tOffsetMs: 400},
            {utf8: '!', tOffsetMs: 900}
          ]
        },
        {
          tStartMs: 4000,
          segs: [{utf8: '  Next  '}]
        }
      ]
    }

    const parsed = parseJson3Events(json3)
    expect(parsed).toEqual([
      {
        startMs: 1200,
        endMs: 3600,
        segs: [
          {text: 'Hello', offsetMs: 0},
          {text: ' world', offsetMs: 400},
          {text: '!', offsetMs: 900}
        ]
      },
      {
        startMs: 4000,
        endMs: 4000,
        segs: [{text: '  Next  ', offsetMs: 0}]
      }
    ])
  })
})
