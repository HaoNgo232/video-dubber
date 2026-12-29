import {describe, expect, it, vi} from 'vitest'
import type {DubBatchRequest, DubBatchResponse} from './companionClient'
import {DEFAULT_MAX_BATCH_SIZE, DubbingScheduler} from './dubbingScheduler'
import {
  OpfsAudioCache,
  computeAudioCacheKey,
  type CacheDirectoryBackend
} from './opfsAudioCache'
import type {SubtitleCue} from './sentenceSegmenter'

function createMemoryBackend(): CacheDirectoryBackend {
  const files = new Map<string, Uint8Array>()
  return {
    async readFile(name: string): Promise<Uint8Array | null> {
      return files.get(name) ?? null
    },
    async writeFile(name: string, data: Uint8Array): Promise<void> {
      files.set(name, new Uint8Array(data))
    },
    async deleteFile(name: string): Promise<void> {
      files.delete(name)
    },
    async listFiles(): Promise<string[]> {
      return Array.from(files.keys())
    }
  }
}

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

describe('DubbingScheduler', () => {
  it('keeps DEFAULT_MAX_BATCH_SIZE <= 3', () => {
    expect(DEFAULT_MAX_BATCH_SIZE).toBeLessThanOrEqual(3)
  })

  it('pre-fetches synthesis-ahead and translate-ahead within lookahead windows', async () => {
    const requests: DubBatchRequest[] = []
    const dubBatch = vi.fn(async (req: DubBatchRequest) => {
      requests.push(req)
      return makeFakeResponse(req)
    })
    const cancel = vi.fn(async () => undefined)

    const scheduler = new DubbingScheduler({
      videoId: 'vid-1',
      targetLang: 'vi',
      cues: makeCues(8, 10_000), // 0..80s
      synthesisLookaheadMs: 20_000,
      translateLookaheadMs: 45_000,
      dubBatch,
      cancel
    })

    await scheduler.updatePlayhead(0)

    const synthReqs = requests.filter((r) => r.synthesize)
    const transReqs = requests.filter((r) => !r.synthesize)

    // Cues 0, 1, 2 overlap [0, 20_000] -> synthesize: true
    expect(synthReqs.flatMap((r) => r.cues.map((c) => c.id))).toEqual(['c0', 'c1', 'c2'])
    // Cues 3, 4 overlap (20_000, 45_000] -> synthesize: false
    expect(transReqs.flatMap((r) => r.cues.map((c) => c.id))).toEqual(['c3', 'c4'])
    // Cues 5, 6, 7 are beyond 45_000ms -> not requested yet
    expect(requests.flatMap((r) => r.cues.map((c) => c.id))).not.toContain('c5')

    // Advance playhead to 30_000ms -> c3, c4, c5 enter synthesis window [30_000, 50_000]; c6, c7 enter translate window
    requests.length = 0
    await scheduler.updatePlayhead(30_000)

    const nextSynthIds = requests.filter((r) => r.synthesize).flatMap((r) => r.cues.map((c) => c.id))
    const nextTransIds = requests.filter((r) => !r.synthesize).flatMap((r) => r.cues.map((c) => c.id))
    expect(nextSynthIds).toEqual(['c3', 'c4', 'c5'])
    expect(nextTransIds).toEqual(['c6', 'c7'])
  })

  it('cancels in-flight requests and reschedules cleanly on seek', async () => {
    const signals: AbortSignal[] = []
    let resolveFirst: ((res: DubBatchResponse) => void) | undefined

    const dubBatch = vi.fn((req: DubBatchRequest, signal: AbortSignal) => {
      signals.push(signal)
      if (signals.length === 1) {
        return new Promise<DubBatchResponse>((resolve) => {
          resolveFirst = resolve
        })
      }
      return Promise.resolve(makeFakeResponse(req))
    })
    const cancel = vi.fn(async () => undefined)

    const scheduler = new DubbingScheduler({
      videoId: 'vid-seek',
      targetLang: 'vi',
      cues: makeCues(8, 10_000),
      synthesisLookaheadMs: 15_000,
      translateLookaheadMs: 25_000,
      dubBatch,
      cancel
    })

    const initialPromise = scheduler.updatePlayhead(0)
    expect(signals.length).toBeGreaterThanOrEqual(1)
    expect(signals[0].aborted).toBe(false)

    // Seek to 60_000ms while initial request is still pending
    await scheduler.seek(60_000)

    expect(signals[0].aborted).toBe(true)
    expect(cancel).toHaveBeenCalled()

    // Even if the stale request resolves late, it must not overwrite or corrupt state
    if (resolveFirst) {
      resolveFirst({
        video_id: 'vid-seek',
        target_lang: 'vi',
        active_tts_model: 'edge-tts',
        cancelled: false,
        cues: [
          {
            id: 'c0',
            start_ms: 0,
            end_ms: 9500,
            source_text: 'Sentence 0',
            translated_text: 'STALE',
            audio_base64: btoa('stale'),
            audio_mime: 'audio/mp3',
            error: null
          }
        ]
      })
    }
    await initialPromise

    expect(scheduler.getCueById('c0')?.translated_text).toBe('')
    expect(scheduler.getCueById('c6')?.translated_text).toBe('VI:Sentence 6')
    expect(scheduler.getCueById('c6')?.audioData).not.toBeNull()
  })

  it('replays audio from OPFS cache without calling server synthesis', async () => {
    const backend = createMemoryBackend()
    const cache = new OpfsAudioCache(backend)

    // Pre-populate OPFS cache as if c2 was synthesized earlier
    const key2 = await computeAudioCacheKey('VI:Sentence 2', 'edge-tts')
    await cache.set(key2, new Uint8Array([42, 43]), 'audio/mp3')

    const dubBatchCalls: DubBatchRequest[] = []
    const scheduler = new DubbingScheduler({
      videoId: 'vid-cache-2',
      targetLang: 'vi',
      cues: makeCues(3, 10_000), // c0: 0..9.5s, c1: 10..19.5s, c2: 20..29.5s
      synthesisLookaheadMs: 5_000,
      translateLookaheadMs: 25_000,
      cache,
      initialTtsModel: 'edge-tts',
      dubBatch: async (req) => {
        dubBatchCalls.push(req)
        return makeFakeResponse(req)
      },
      cancel: vi.fn(async () => undefined)
    })

    // At t=0: c0 is synthesized, c1 & c2 are translated (synthesize: false)
    await scheduler.updatePlayhead(0)
    expect(dubBatchCalls.some((r) => !r.synthesize && r.cues.some((c) => c.id === 'c2'))).toBe(true)

    dubBatchCalls.length = 0
    // Advance to t=22_000: only c2 is in [20_000, 27_000], and its audio is in OPFS cache!
    await scheduler.updatePlayhead(22_000)
    expect(dubBatchCalls.filter((r) => r.synthesize)).toHaveLength(0)
    expect(Array.from(scheduler.getCueById('c2')?.audioData ?? [])).toEqual([42, 43])
  })

  it('forwards tts_text from translate batch to subsequent synthesize batch', async () => {
    const dubBatchCalls: DubBatchRequest[] = []
    const scheduler = new DubbingScheduler({
      videoId: 'vid-tts-text',
      targetLang: 'vi',
      cues: makeCues(2, 10_000), // c0: 0..9.5s, c1: 10..19.5s
      synthesisLookaheadMs: 5_000,
      translateLookaheadMs: 25_000,
      dubBatch: async (req) => {
        dubBatchCalls.push(req)
        return {
          ...makeFakeResponse(req),
          cues: req.cues.map((c) => ({
            id: c.id,
            start_ms: c.start_ms,
            end_ms: c.end_ms,
            source_text: c.text,
            translated_text: c.translated_text ?? 'Dùng Claude API',
            tts_text: c.tts_text ?? 'Dùng Clo-đờ ây-pi-ai',
            audio_base64: req.synthesize ? 'SUQz' : null,
            audio_mime: req.synthesize ? 'audio/mp3' : null,
            error: null
          }))
        }
      },
      cancel: vi.fn(async () => undefined)
    })

    await scheduler.updatePlayhead(0)
    await scheduler.updatePlayhead(8_000)

    const synthC1 = dubBatchCalls.find(
      (r) => r.synthesize && r.cues.some((c) => c.id === 'c1')
    )
    expect(synthC1?.cues.find((c) => c.id === 'c1')?.tts_text).toBe(
      'Dùng Clo-đờ ây-pi-ai'
    )
    expect(scheduler.getCueById('c1')?.translated_text).toBe('Dùng Claude API')
  })

  it('translates but never synthesizes when voice is muted', async () => {
    const requests: DubBatchRequest[] = []
    const scheduler = new DubbingScheduler({
      videoId: 'vid-muted',
      targetLang: 'vi',
      cues: makeCues(3, 10_000),
      synthesizeEnabled: false,
      dubBatch: async (req) => {
        requests.push(req)
        return makeFakeResponse(req)
      },
      cancel: vi.fn(async () => undefined)
    })

    await scheduler.updatePlayhead(0)
    expect(requests.length).toBeGreaterThan(0)
    expect(requests.every((r) => !r.synthesize)).toBe(true)
  })
})
