import {afterEach, describe, expect, it, vi} from 'vitest'
import {fetchSegmentedCuesForVideo} from './youtubeExtractor'

function setupDomAndLocation(baseUrl: string) {
  const playerResponse = {
    captions: {
      playerCaptionsTracklistRenderer: {
        captionTracks: [
          {
            baseUrl,
            languageCode: 'en',
            name: {simpleText: 'English'}
          }
        ]
      }
    }
  }
  const scriptContent = `var ytInitialPlayerResponse = ${JSON.stringify(playerResponse)};`
  vi.stubGlobal('document', {
    scripts: [{textContent: scriptContent}],
    querySelector: vi.fn(() => null)
  })
  vi.stubGlobal('location', {
    href: 'https://www.youtube.com/watch?v=vid123',
    origin: 'https://www.youtube.com',
    search: '?v=vid123'
  })
}

const SAMPLE_JSON3 = JSON.stringify({
  events: [
    {
      tStartMs: 0,
      dDurationMs: 2000,
      segs: [{utf8: 'Hello world.'}]
    }
  ]
})

describe('fetchSegmentedCuesForVideo', () => {
  afterEach(() => {
    vi.unstubAllGlobals()
  })

  it('prioritizes performance-captured pot= timedtext URL over track.baseUrl', async () => {
    setupDomAndLocation('/api/timedtext?v=vid123&lang=en')
    const potUrl = 'https://www.youtube.com/api/timedtext?v=vid123&lang=en&pot=abc123'
    vi.stubGlobal('performance', {
      getEntriesByType: vi.fn(() => [{name: potUrl}])
    })
    const fetchMock = vi.fn(async (_input: RequestInfo | URL, _init?: RequestInit) => ({
      ok: true,
      text: async () => SAMPLE_JSON3
    }))
    vi.stubGlobal('fetch', fetchMock)

    const result = await fetchSegmentedCuesForVideo('en')

    expect(result).not.toBeNull()
    expect(result?.cues).toHaveLength(1)
    expect(result?.cues[0].text).toBe('Hello world.')
    expect(fetchMock).toHaveBeenCalledTimes(1)
    const calledUrl = String(fetchMock.mock.calls[0][0])
    expect(calledUrl).toContain('pot=abc123')
    expect(calledUrl).toContain('fmt=json3')
  })

  it('resolves relative track.baseUrl against location.origin when no pot= URL is captured', async () => {
    setupDomAndLocation('/api/timedtext?v=vid123&lang=en')
    vi.stubGlobal('performance', {
      getEntriesByType: vi.fn(() => [])
    })
    const fetchMock = vi.fn(async (_input: RequestInfo | URL, _init?: RequestInit) => ({
      ok: true,
      text: async () => SAMPLE_JSON3
    }))
    vi.stubGlobal('fetch', fetchMock)

    const result = await fetchSegmentedCuesForVideo('en')

    expect(result).not.toBeNull()
    expect(fetchMock).toHaveBeenCalledTimes(1)
    const calledUrl = String(fetchMock.mock.calls[0][0])
    expect(calledUrl.startsWith('https://www.youtube.com/api/timedtext')).toBe(true)
    expect(calledUrl).toContain('fmt=json3')
  })

  it('returns null without throwing on network error', async () => {
    setupDomAndLocation('/api/timedtext?v=vid123&lang=en')
    vi.stubGlobal('performance', {
      getEntriesByType: vi.fn(() => [])
    })
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => {
        throw new Error('Network failure')
      })
    )

    await expect(fetchSegmentedCuesForVideo('en')).resolves.toBeNull()
  })

  it('uses player-captured timedtext URL without pot= (e.g. c=WEB&cplayer=UNIPLAYER) over raw track.baseUrl', async () => {
    setupDomAndLocation('/api/timedtext?v=vid123&lang=en')
    const playerUrl =
      'https://www.youtube.com/api/timedtext?v=vid123&lang=en&c=WEB&cplayer=UNIPLAYER&xorb=2'
    vi.stubGlobal('performance', {
      getEntriesByType: vi.fn(() => [{name: playerUrl}])
    })
    const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input)
      if (url.includes('cplayer=UNIPLAYER')) {
        return {
          ok: true,
          text: async () => SAMPLE_JSON3
        }
      }
      return {
        ok: true,
        text: async () => ''
      }
    })
    vi.stubGlobal('fetch', fetchMock)

    const result = await fetchSegmentedCuesForVideo('en')

    expect(result).not.toBeNull()
    expect(result?.cues).toHaveLength(1)
    expect(result?.cues[0].text).toBe('Hello world.')
    expect(fetchMock).toHaveBeenCalledTimes(1)
    expect(String(fetchMock.mock.calls[0][0])).toContain('cplayer=UNIPLAYER')
  })

  it('falls back to track.baseUrl when captured URL returns empty 200 body', async () => {
    setupDomAndLocation('/api/timedtext?v=vid123&lang=en&signature=fallback')
    const stalePotUrl = 'https://www.youtube.com/api/timedtext?v=vid123&lang=en&pot=expired123'
    vi.stubGlobal('performance', {
      getEntriesByType: vi.fn(() => [{name: stalePotUrl}])
    })
    const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input)
      if (url.includes('pot=expired123')) {
        return {ok: true, text: async () => ''}
      }
      return {ok: true, text: async () => SAMPLE_JSON3}
    })
    vi.stubGlobal('fetch', fetchMock)

    const result = await fetchSegmentedCuesForVideo('en')

    expect(result).not.toBeNull()
    expect(result?.cues[0].text).toBe('Hello world.')
    expect(fetchMock).toHaveBeenCalledTimes(2)
  })
})
