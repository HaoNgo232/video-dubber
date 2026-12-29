import type {
  CancelRequest,
  DubBatchCueInput,
  DubBatchRequest,
  DubBatchResponse
} from './companionClient'
import {computeAudioCacheKey, type OpfsAudioCache} from './opfsAudioCache'
import type {SubtitleCue} from './sentenceSegmenter'
import type {DisplayCue} from './subtitleSync'

export const DEFAULT_SYNTHESIS_LOOKAHEAD_MS = 30_000
export const DEFAULT_TRANSLATE_LOOKAHEAD_MS = 90_000
export const DEFAULT_PAST_GRACE_MS = 2_000
export const DEFAULT_MAX_BATCH_SIZE = 3

export interface ScheduledCue extends DisplayCue {
  audioData: Uint8Array | null
  audioMime: string | null
  ttsModel: string | null
  error: string | null
}

export interface DubbingSchedulerOptions {
  videoId: string
  targetLang: string
  cues: SubtitleCue[]
  synthesisLookaheadMs?: number
  translateLookaheadMs?: number
  pastGraceMs?: number
  maxBatchSize?: number
  synthesizeEnabled?: boolean
  cache?: OpfsAudioCache | null
  initialTtsModel?: string | null
  dubBatch: (request: DubBatchRequest, signal: AbortSignal) => Promise<DubBatchResponse>
  cancel: (request: CancelRequest) => Promise<void>
  onCuesUpdated?: (cues: ScheduledCue[]) => void
  onError?: (error: unknown) => void
}

function decodeBase64ToBytes(b64: string): Uint8Array {
  const binary = atob(b64)
  const bytes = new Uint8Array(binary.length)
  for (let i = 0; i < binary.length; i++) {
    bytes[i] = binary.charCodeAt(i)
  }
  return bytes
}

export class DubbingScheduler {
  private readonly videoId: string
  private readonly targetLang: string
  private readonly sourceCues: SubtitleCue[]
  private readonly cueStates: ScheduledCue[]
  private readonly cueIndexById = new Map<string, number>()
  private readonly synthesisLookaheadMs: number
  private readonly translateLookaheadMs: number
  private readonly pastGraceMs: number
  private readonly maxBatchSize: number
  private readonly cache: OpfsAudioCache | null
  private synthesizeEnabled: boolean
  private activeTtsModel: string | null
  private readonly dubBatch: DubbingSchedulerOptions['dubBatch']
  private readonly cancel: DubbingSchedulerOptions['cancel']
  private readonly onCuesUpdated?: DubbingSchedulerOptions['onCuesUpdated']
  private readonly onError?: DubbingSchedulerOptions['onError']

  private readonly instanceId = Math.random().toString(36).slice(2, 10)
  private epoch = 0
  private reqCounter = 0
  private consecutiveErrors = 0
  private nextRetryAtMs = 0
  private disposed = false
  private readonly inFlightTranslate = new Set<string>()
  private readonly inFlightSynth = new Set<string>()
  private readonly activeRequests = new Map<string, AbortController>()

  constructor(options: DubbingSchedulerOptions) {
    this.videoId = options.videoId
    this.targetLang = options.targetLang
    this.sourceCues = options.cues
    this.synthesisLookaheadMs =
      options.synthesisLookaheadMs ?? DEFAULT_SYNTHESIS_LOOKAHEAD_MS
    this.translateLookaheadMs =
      options.translateLookaheadMs ?? DEFAULT_TRANSLATE_LOOKAHEAD_MS
    this.pastGraceMs = options.pastGraceMs ?? DEFAULT_PAST_GRACE_MS
    this.maxBatchSize = options.maxBatchSize ?? DEFAULT_MAX_BATCH_SIZE
    this.cache = options.cache ?? null
    this.synthesizeEnabled = options.synthesizeEnabled ?? true
    this.activeTtsModel = options.initialTtsModel ?? null
    this.dubBatch = options.dubBatch
    this.cancel = options.cancel
    this.onCuesUpdated = options.onCuesUpdated
    this.onError = options.onError

    this.cueStates = options.cues.map((c, idx) => {
      this.cueIndexById.set(c.id, idx)
      return {
        id: c.id,
        start_ms: c.start_ms,
        end_ms: c.end_ms,
        source_text: c.text,
        translated_text: '',
        audioData: null,
        audioMime: null,
        ttsModel: null,
        error: null
      }
    })
  }

  getCues(): ScheduledCue[] {
    return this.cueStates.map((c) => ({...c}))
  }

  getCueById(id: string): ScheduledCue | null {
    const idx = this.cueIndexById.get(id)
    return idx === undefined ? null : {...this.cueStates[idx]}
  }

  setSynthesizeEnabled(enabled: boolean): void {
    this.synthesizeEnabled = enabled
  }

  async updatePlayhead(currentTimeMs: number): Promise<void> {
    if (this.disposed) return

    const runEpoch = this.epoch
    const minTimeMs = Math.max(0, currentTimeMs - this.pastGraceMs)
    const synthEndMs = currentTimeMs + this.synthesisLookaheadMs
    const translateEndMs = currentTimeMs + this.translateLookaheadMs

    const synthCandidates: SubtitleCue[] = []
    const translateCandidates: SubtitleCue[] = []

    for (let i = 0; i < this.sourceCues.length; i++) {
      const src = this.sourceCues[i]
      const state = this.cueStates[i]

      if (src.end_ms < minTimeMs) continue
      if (src.start_ms > translateEndMs) break

      if (!this.synthesizeEnabled) {
        if (!state.translated_text && !this.inFlightTranslate.has(src.id)) {
          translateCandidates.push(src)
        }
        continue
      }

      const inSynthWindow = src.start_ms <= synthEndMs
      if (inSynthWindow) {
        if (!state.audioData && !this.inFlightSynth.has(src.id)) {
          // Try OPFS cache before scheduling server synthesis
          if (state.translated_text && this.activeTtsModel && this.cache) {
            const key = await computeAudioCacheKey(state.translated_text, this.activeTtsModel)
            if (this.disposed || this.epoch !== runEpoch) return
            const cached = await this.cache.get(key)
            if (this.disposed || this.epoch !== runEpoch) return
            if (cached) {
              state.audioData = cached.data
              state.audioMime = cached.mimeType
              state.ttsModel = this.activeTtsModel
              this.onCuesUpdated?.(this.getCues())
              continue
            }
          }
          synthCandidates.push(src)
        }
      } else if (!state.translated_text && !this.inFlightTranslate.has(src.id)) {
        translateCandidates.push(src)
      }
    }

    const tasks: Array<Promise<void>> = []

    if (Date.now() >= this.nextRetryAtMs) {
      for (let i = 0; i < synthCandidates.length; i += this.maxBatchSize) {
        const batch = synthCandidates.slice(i, i + this.maxBatchSize)
        tasks.push(this.dispatchBatch(batch, true, runEpoch))
      }

      for (let i = 0; i < translateCandidates.length; i += this.maxBatchSize) {
        const batch = translateCandidates.slice(i, i + this.maxBatchSize)
        tasks.push(this.dispatchBatch(batch, false, runEpoch))
      }
    }

    if (tasks.length > 0) {
      await Promise.all(tasks)
    }
  }

  async seek(newTimeMs: number): Promise<void> {
    if (this.disposed) return
    this.abortInFlight()
    await this.updatePlayhead(newTimeMs)
  }

  dispose(): void {
    if (this.disposed) return
    this.disposed = true
    this.abortInFlight()
  }

  private abortInFlight(): void {
    this.epoch++
    const reqIds = Array.from(this.activeRequests.keys())
    for (const controller of this.activeRequests.values()) {
      controller.abort()
    }
    this.activeRequests.clear()
    this.inFlightSynth.clear()
    this.inFlightTranslate.clear()

    for (const request_id of reqIds) {
      void this.cancel({video_id: this.videoId, request_id}).catch(() => undefined)
    }
  }

  private async dispatchBatch(
    batch: SubtitleCue[],
    synthesize: boolean,
    runEpoch: number
  ): Promise<void> {
    if (this.disposed || this.epoch !== runEpoch || batch.length === 0) return

    const requestId = `${this.instanceId}-${this.videoId}-${runEpoch}-${++this.reqCounter}`
    const controller = new AbortController()
    this.activeRequests.set(requestId, controller)

    const trackSet = synthesize ? this.inFlightSynth : this.inFlightTranslate
    for (const cue of batch) {
      trackSet.add(cue.id)
    }

    const requestCues: DubBatchCueInput[] = batch.map((cue) => {
      if (!synthesize) return cue
      const idx = this.cueIndexById.get(cue.id)
      const state = idx !== undefined ? this.cueStates[idx] : undefined
      return state?.translated_text
        ? {
            ...cue,
            translated_text: state.translated_text,
            ...(state.tts_text ? {tts_text: state.tts_text} : {})
          }
        : cue
    })

    try {
      const response = await this.dubBatch(
        {
          video_id: this.videoId,
          request_id: requestId,
          target_lang: this.targetLang,
          cues: requestCues,
          synthesize
        },
        controller.signal
      )

      if (this.disposed || this.epoch !== runEpoch || response.cancelled) {
        return
      }

      this.consecutiveErrors = 0
      this.nextRetryAtMs = 0

      if (response.active_tts_model) {
        this.activeTtsModel = response.active_tts_model
      }

      let changed = false
      for (const resCue of response.cues) {
        const idx = this.cueIndexById.get(resCue.id)
        if (idx === undefined) continue
        const state = this.cueStates[idx]

        if (resCue.translated_text && resCue.translated_text !== state.translated_text) {
          state.translated_text = resCue.translated_text
          changed = true
        }
        if (resCue.tts_text && resCue.tts_text !== state.tts_text) {
          state.tts_text = resCue.tts_text
        }
        if (resCue.error) {
          state.error = resCue.error
          changed = true
        }
        if (synthesize && resCue.audio_base64) {
          const bytes = decodeBase64ToBytes(resCue.audio_base64)
          const mime = resCue.audio_mime ?? 'audio/mp3'
          state.audioData = bytes
          state.audioMime = mime
          state.ttsModel = response.active_tts_model || this.activeTtsModel
          changed = true

          if (this.cache && state.translated_text && state.ttsModel) {
            const key = await computeAudioCacheKey(state.translated_text, state.ttsModel)
            if (this.disposed || this.epoch !== runEpoch) return
            try {
              await this.cache.set(key, bytes, mime)
            } catch {
              // Ignore OPFS write failures so audio playback and onCuesUpdated are not blocked.
            }
          }
        }
      }

      if (changed) {
        this.onCuesUpdated?.(this.getCues())
      }
    } catch (err) {
      if (this.disposed || this.epoch !== runEpoch || controller.signal.aborted) {
        return
      }
      this.consecutiveErrors++
      const backoffMs = Math.min(30_000, 1_000 * Math.pow(2, this.consecutiveErrors - 1))
      this.nextRetryAtMs = Date.now() + backoffMs
      this.onError?.(err)
    } finally {
      this.activeRequests.delete(requestId)
      if (this.epoch === runEpoch) {
        for (const cue of batch) {
          trackSet.delete(cue.id)
        }
      }
    }
  }
}
