import {readFileSync} from 'node:fs'
import {resolve} from 'node:path'
import {describe, expect, it, vi} from 'vitest'
import type {DubBatchRequest, DubBatchResponse} from './companionClient'
import {DubbingScheduler} from './dubbingScheduler'
import type {OpfsAudioCache} from './opfsAudioCache'
import {segmentCaptionsIntoSentences, type SubtitleCue} from './sentenceSegmenter'
import {extractVideoId} from '../content/youtubeExtractor'
import {saveSettings} from '../shared/storage'

function makeCues(count: number, stepMs = 10_000): SubtitleCue[] {
  return Array.from({length: count}, (_, i) => ({
    id: `c${i}`,
    start_ms: i * stepMs,
    end_ms: (i + 1) * stepMs - 500,
    text: `Sentence ${i}`
  }))
}

function makeFakeResponse(req: DubBatchRequest): DubBatchResponse {
  return {
    video_id: req.video_id,
    target_lang: req.target_lang,
    active_tts_model: 'edge-tts',
    cancelled: false,
    cues: req.cues.map((c) => ({
      id: c.id,
      start_ms: c.start_ms,
      end_ms: c.end_ms,
      source_text: c.text,
      translated_text: `VI:${c.text}`,
      audio_base64: req.synthesize ? btoa('fake-audio') : null,
      audio_mime: req.synthesize ? 'audio/mp3' : null,
      error: null
    }))
  }
}

describe('Cubic Dev AI RED regression tests', () => {
  it('manifest_firefox_has_loopback_permissions', () => {
    const manifestPath = resolve(__dirname, '../manifest.json')
    const manifest = JSON.parse(readFileSync(manifestPath, 'utf8')) as {
      permissions?: string[]
      'firefox:permissions'?: string[]
    }
    const perms = new Set([
      ...(manifest.permissions ?? []),
      ...(manifest['firefox:permissions'] ?? [])
    ])
    expect(perms.has('http://127.0.0.1/*')).toBe(true)
    expect(perms.has('http://localhost/*')).toBe(true)
  })

  it('segmenter_preserves_whitespace_only_json3_segment', () => {
    const cues = segmentCaptionsIntoSentences([
      {
        startMs: 0,
        endMs: 2000,
        segs: [
          {text: 'Hello', offsetMs: 0},
          {text: ' ', offsetMs: 300},
          {text: 'world.', offsetMs: 500}
        ]
      }
    ])
    expect(cues).toHaveLength(1)
    expect(cues[0].text).toBe('Hello world.')
  })

  it('segmenter_splits_oversized_single_segment', () => {
    const longText =
      'This is a very long single json3 segment that exceeds the maximum character limit and should be split cleanly at word boundaries.'
    const cues = segmentCaptionsIntoSentences(
      [
        {
          startMs: 0,
          endMs: 5000,
          segs: [{text: longText, offsetMs: 0}]
        }
      ],
      {maxChars: 50}
    )
    expect(cues.length).toBeGreaterThan(1)
    for (const cue of cues) {
      expect(cue.text.length).toBeLessThanOrEqual(50)
    }
  })

  it('scheduler_does_not_retranslate_already_translated_cue', async () => {
    const requests: DubBatchRequest[] = []
    const dubBatch = vi.fn(async (req: DubBatchRequest) => {
      requests.push(req)
      return makeFakeResponse(req)
    })
    const cancel = vi.fn(async () => undefined)

    const scheduler = new DubbingScheduler({
      videoId: 'vid-retranslate',
      targetLang: 'vi',
      cues: makeCues(5, 10_000),
      synthesisLookaheadMs: 20_000,
      translateLookaheadMs: 45_000,
      dubBatch,
      cancel
    })

    // First pass: c3 is in translate-ahead (20s..45s]
    await scheduler.updatePlayhead(0)
    // Second pass: playhead advances so c3 enters synthesis window
    await scheduler.updatePlayhead(25_000)

    const synthReqsForC3 = requests.filter(
      (r) => r.synthesize && r.cues.some((c) => c.id === 'c3')
    )
    expect(synthReqsForC3.length).toBeGreaterThan(0)
    for (const req of synthReqsForC3) {
      const cue = req.cues.find((c) => c.id === 'c3') as
        | {id: string; translated_text?: string}
        | undefined
      expect(cue?.translated_text).toBe('VI:Sentence 3')
    }
  })

  it('scheduler_publishes_audio_even_when_opfs_put_throws', async () => {
    const dubBatch = vi.fn(async (req: DubBatchRequest) => makeFakeResponse(req))
    const cancel = vi.fn(async () => undefined)
    const onCuesUpdated = vi.fn()

    const failingCache = {
      get: vi.fn(async () => null),
      put: vi.fn(async () => {
        throw new Error('OPFS quota exceeded')
      })
    } as unknown as OpfsAudioCache

    const scheduler = new DubbingScheduler({
      videoId: 'vid-opfs-fail',
      targetLang: 'vi',
      cues: makeCues(1, 10_000),
      synthesisLookaheadMs: 20_000,
      translateLookaheadMs: 45_000,
      cache: failingCache,
      dubBatch,
      cancel,
      onCuesUpdated
    })

    await scheduler.updatePlayhead(0)

    const lastCall = onCuesUpdated.mock.calls.at(-1)?.[0] as
      | Array<{id: string; audioData?: Uint8Array | null}>
      | undefined
    expect(lastCall).toBeDefined()
    const c0 = lastCall?.find((c) => c.id === 'c0')
    expect(c0?.audioData).toBeInstanceOf(Uint8Array)
    expect(c0?.audioData?.length).toBeGreaterThan(0)
  })

  it('scheduler_unique_request_ids_across_instances', async () => {
    const reqIds: string[] = []
    const dubBatch = vi.fn(async (req: DubBatchRequest) => {
      if (req.request_id) reqIds.push(req.request_id)
      return makeFakeResponse(req)
    })
    const cancel = vi.fn(async () => undefined)

    const s1 = new DubbingScheduler({
      videoId: 'same-vid',
      targetLang: 'vi',
      cues: makeCues(1, 10_000),
      dubBatch,
      cancel
    })
    const s2 = new DubbingScheduler({
      videoId: 'same-vid',
      targetLang: 'vi',
      cues: makeCues(1, 10_000),
      dubBatch,
      cancel
    })

    await s1.updatePlayhead(0)
    await s2.updatePlayhead(0)

    expect(reqIds).toHaveLength(2)
    expect(reqIds[0]).not.toBe(reqIds[1])
  })

  it('youtube_extractor_supports_shorts_video_id', () => {
    expect(extractVideoId('https://www.youtube.com/shorts/abc123XYZ00')).toBe('abc123XYZ00')
  })

  it('storage_save_settings_merges_concurrent_partial_updates', async () => {
    let store: Record<string, unknown> = {}
    const chromeMock = {
      storage: {
        local: {
          get: vi.fn(async () => {
            await Promise.resolve()
            return {...store}
          }),
          set: vi.fn(async (next: Record<string, unknown>) => {
            await Promise.resolve()
            store = {...store, ...next}
          })
        }
      }
    }
    vi.stubGlobal('chrome', chromeMock)

    try {
      const [, second] = await Promise.all([
        saveSettings({companionPort: 19999}),
        saveSettings({dubbingEnabled: false})
      ])
      expect(second).toMatchObject({
        companionPort: 19999,
        dubbingEnabled: false
      })
    } finally {
      vi.unstubAllGlobals()
    }
  })
})
