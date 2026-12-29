import type {SubtitleCue} from './sentenceSegmenter'

export const DEFAULT_COMPANION_PORT = 17890

export interface CompanionCapabilities {
  translate: boolean
  tts: boolean
  yt_dlp_available: boolean
  transcriber_available: boolean
}

export interface HealthResponse {
  status: string
  version: string
  chat_model: string
  tts_model: string
  tts_mode: string
  capabilities: CompanionCapabilities
}

export interface DubBatchCueInput extends SubtitleCue {
  translated_text?: string
  tts_text?: string
}

export interface DubBatchRequest {
  video_id: string
  request_id?: string
  target_lang: string
  cues: DubBatchCueInput[]
  synthesize: boolean
}

export interface DubBatchCueResult {
  id: string
  start_ms: number
  end_ms: number
  source_text: string
  translated_text: string
  tts_text?: string | null
  audio_base64: string | null
  audio_mime: string | null
  error: string | null
  soft_fail?: boolean
}

export interface SpokenFitReport {
  utterances: number
  fits_at_1_0: number
  fit_at_1_0_rate: number
  fits_after_silence: number
  after_silence_fit_rate: number
  atempo_applied_count: number
  speed_factor_mean: number | null
  speed_factor_p95: number | null
  speed_factor_max: number | null
  speed_factor_samples: number[]
  speed_factor_over_1_4_count: number
  overflow_after_cap_count: number
  overflow_after_cap_rate: number
  truncated_count: number
  truncated_rate: number
}

export interface DubBatchResponse {
  video_id: string
  target_lang: string
  active_tts_model: string
  cancelled: boolean
  cues: DubBatchCueResult[]
  spoken_fit?: SpokenFitReport | null
}

export interface CancelRequest {
  request_id?: string
  video_id?: string
}

export interface TranscribeUrlRequest {
  url: string
  video_id: string
  request_id?: string
  language?: string
}

export interface TranscribeUrlResponse {
  video_id: string
  language: string | null
  cancelled: boolean
  cues: SubtitleCue[]
}

export class CompanionClient {
  private readonly baseUrl: string
  private readonly fetchImpl: typeof fetch

  constructor(port: number = DEFAULT_COMPANION_PORT, fetchImpl?: typeof fetch) {
    this.baseUrl = `http://127.0.0.1:${port}`
    this.fetchImpl = fetchImpl ?? ((...args) => globalThis.fetch(...args))
  }

  async health(signal?: AbortSignal): Promise<HealthResponse> {
    const res = await this.fetchImpl(`${this.baseUrl}/health`, {
      method: 'GET',
      signal
    })
    if (!res.ok) {
      const body = await res.text().catch(() => '')
      throw new Error(`Companion /health failed (${res.status}): ${body}`)
    }
    return (await res.json()) as HealthResponse
  }

  async dubBatch(
    request: DubBatchRequest,
    signal?: AbortSignal
  ): Promise<DubBatchResponse> {
    const res = await this.fetchImpl(`${this.baseUrl}/api/dub-batch`, {
      method: 'POST',
      headers: {'Content-Type': 'application/json'},
      body: JSON.stringify(request),
      signal
    })
    if (!res.ok) {
      const body = await res.text().catch(() => '')
      throw new Error(`Companion /api/dub-batch failed (${res.status}): ${body}`)
    }
    return (await res.json()) as DubBatchResponse
  }

  async cancel(request: CancelRequest): Promise<void> {
    await this.fetchImpl(`${this.baseUrl}/api/cancel`, {
      method: 'POST',
      headers: {'Content-Type': 'application/json'},
      body: JSON.stringify(request)
    }).catch(() => undefined)
  }

  async transcribeUrl(
    request: TranscribeUrlRequest,
    signal?: AbortSignal
  ): Promise<TranscribeUrlResponse> {
    const res = await this.fetchImpl(`${this.baseUrl}/api/transcribe-url`, {
      method: 'POST',
      headers: {'Content-Type': 'application/json'},
      body: JSON.stringify(request),
      signal
    })
    if (!res.ok) {
      const body = await res.text().catch(() => '')
      let detail = body
      try {
        const parsed = JSON.parse(body) as {error?: string}
        if (parsed.error) detail = parsed.error
      } catch {
        // Keep raw body text when response is not JSON.
      }
      throw new Error(`Companion /api/transcribe-url failed (${res.status}): ${detail}`)
    }
    return (await res.json()) as TranscribeUrlResponse
  }
}
