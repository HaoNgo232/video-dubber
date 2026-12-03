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

export interface DubBatchRequest {
  video_id: string
  request_id?: string
  target_lang: string
  cues: SubtitleCue[]
  synthesize: boolean
}

export interface DubBatchCueResult {
  id: string
  start_ms: number
  end_ms: number
  source_text: string
  translated_text: string
  audio_base64: string | null
  audio_mime: string | null
  error: string | null
}

export interface DubBatchResponse {
  video_id: string
  target_lang: string
  active_tts_model: string
  cancelled: boolean
  cues: DubBatchCueResult[]
}

export interface CancelRequest {
  request_id?: string
  video_id?: string
}

export class CompanionClient {
  private readonly baseUrl: string
  private readonly fetchImpl: typeof fetch

  constructor(port: number = DEFAULT_COMPANION_PORT, fetchImpl: typeof fetch = fetch) {
    this.baseUrl = `http://127.0.0.1:${port}`
    this.fetchImpl = fetchImpl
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
}
