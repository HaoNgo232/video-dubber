import type {SubtitleCue} from './sentenceSegmenter'
import type {SubtitleStyle} from './subtitleStyle'

export const DEFAULT_COMPANION_PORT = 17890
export const HEALTH_TIMEOUT_MS = 10_000
export const LONG_REQUEST_TIMEOUT_MS = 10 * 60_000

export interface RequestDeadline {
  timeoutMs?: number
}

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

  // Every fetch gets its own AbortController deadline so a dead server fails
  // fast instead of hanging. A caller signal still aborts early and wins.
  private async fetchWithDeadline(
    path: string,
    init: RequestInit,
    callerSignal: AbortSignal | undefined,
    timeoutMs: number
  ): Promise<Response> {
    callerSignal?.throwIfAborted()
    const controller = new AbortController()
    const onCallerAbort = () => controller.abort(callerSignal?.reason)
    callerSignal?.addEventListener('abort', onCallerAbort, {once: true})
    const timer = setTimeout(() => controller.abort(new Error('Request timed out')), timeoutMs)
    try {
      return await this.fetchImpl(`${this.baseUrl}${path}`, {...init, signal: controller.signal})
    } finally {
      clearTimeout(timer)
      callerSignal?.removeEventListener('abort', onCallerAbort)
    }
  }

  async health(signal?: AbortSignal, deadline?: RequestDeadline): Promise<HealthResponse> {
    const res = await this.fetchWithDeadline(
      '/health',
      {method: 'GET'},
      signal,
      deadline?.timeoutMs ?? HEALTH_TIMEOUT_MS
    )
    if (!res.ok) {
      const body = await res.text().catch(() => '')
      throw new Error(`Companion /health failed (${res.status}): ${body}`)
    }
    return (await res.json()) as HealthResponse
  }

  async dubBatch(
    request: DubBatchRequest,
    signal?: AbortSignal,
    deadline?: RequestDeadline
  ): Promise<DubBatchResponse> {
    const res = await this.fetchWithDeadline(
      '/api/dub-batch',
      {
        method: 'POST',
        headers: {'Content-Type': 'application/json'},
        body: JSON.stringify(request)
      },
      signal,
      deadline?.timeoutMs ?? LONG_REQUEST_TIMEOUT_MS
    )
    if (!res.ok) {
      const body = await res.text().catch(() => '')
      throw new Error(`Companion /api/dub-batch failed (${res.status}): ${body}`)
    }
    return (await res.json()) as DubBatchResponse
  }

  async cancel(request: CancelRequest): Promise<void> {
    await this.fetchWithDeadline(
      '/api/cancel',
      {
        method: 'POST',
        headers: {'Content-Type': 'application/json'},
        body: JSON.stringify(request)
      },
      undefined,
      HEALTH_TIMEOUT_MS
    ).catch(() => undefined)
  }

  // Best-effort: desktop may be offline; the extension style stays authoritative.
  async pushStyle(style: SubtitleStyle): Promise<void> {
    await this.fetchWithDeadline(
      '/api/style',
      {
        method: 'POST',
        headers: {'Content-Type': 'application/json'},
        body: JSON.stringify(style)
      },
      undefined,
      HEALTH_TIMEOUT_MS
    ).catch(() => undefined)
  }

  async transcribeUrl(
    request: TranscribeUrlRequest,
    signal?: AbortSignal,
    deadline?: RequestDeadline
  ): Promise<TranscribeUrlResponse> {
    const res = await this.fetchWithDeadline(
      '/api/transcribe-url',
      {
        method: 'POST',
        headers: {'Content-Type': 'application/json'},
        body: JSON.stringify(request)
      },
      signal,
      deadline?.timeoutMs ?? LONG_REQUEST_TIMEOUT_MS
    )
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
