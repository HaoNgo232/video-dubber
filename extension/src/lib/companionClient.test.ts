import {describe, expect, it, vi} from 'vitest'
import {CompanionClient, DEFAULT_COMPANION_PORT} from './companionClient'
import {DEFAULT_SUBTITLE_STYLE} from './subtitleStyle'

describe('CompanionClient', () => {
  it('fetches GET /health from 127.0.0.1:<port>', async () => {
    const mockFetch = vi.fn().mockResolvedValue({
      ok: true,
      status: 200,
      json: async () => ({
        status: 'ok',
        version: '0.1.0',
        chat_model: 'gpt-4o-mini',
        tts_model: 'edge-tts:vi-VN-HoaiMyNeural',
        tts_mode: 'edge-tts',
        capabilities: {
          translate: true,
          tts: true,
          yt_dlp_available: false,
          transcriber_available: false
        }
      })
    })

    const client = new CompanionClient(DEFAULT_COMPANION_PORT, mockFetch as unknown as typeof fetch)
    const health = await client.health()

    expect(mockFetch).toHaveBeenCalledWith(
      'http://127.0.0.1:17890/health',
      expect.objectContaining({method: 'GET'})
    )
    expect(health.status).toBe('ok')
    expect(health.capabilities.translate).toBe(true)
  })

  it('posts POST /api/dub-batch with exact Rust contract payload', async () => {
    const mockFetch = vi.fn().mockResolvedValue({
      ok: true,
      status: 200,
      json: async () => ({
        video_id: 'dQw4w9WgXcQ',
        target_lang: 'vi',
        active_tts_model: 'edge-tts:vi-VN-HoaiMyNeural',
        cancelled: false,
        cues: [
          {
            id: '1',
            start_ms: 1000,
            end_ms: 2500,
            source_text: 'Hello world.',
            translated_text: 'Xin chào thế giới.',
            audio_base64: null,
            audio_mime: null,
            error: null
          }
        ]
      })
    })

    const client = new CompanionClient(18000, mockFetch as unknown as typeof fetch)
    const res = await client.dubBatch({
      video_id: 'dQw4w9WgXcQ',
      target_lang: 'vi',
      synthesize: false,
      cues: [{id: '1', start_ms: 1000, end_ms: 2500, text: 'Hello world.'}]
    })

    expect(mockFetch).toHaveBeenCalledWith(
      'http://127.0.0.1:18000/api/dub-batch',
      expect.objectContaining({
        method: 'POST',
        headers: {'Content-Type': 'application/json'}
      })
    )
    expect(res.cues[0].translated_text).toBe('Xin chào thế giới.')
  })

  it('fire-and-forget POST /api/style and swallows offline failures', async () => {
    const mockFetch = vi.fn().mockResolvedValue({ok: true, status: 200})
    const client = new CompanionClient(DEFAULT_COMPANION_PORT, mockFetch as unknown as typeof fetch)

    await client.pushStyle(DEFAULT_SUBTITLE_STYLE)

    expect(mockFetch).toHaveBeenCalledWith(
      'http://127.0.0.1:17890/api/style',
      expect.objectContaining({
        method: 'POST',
        headers: {'Content-Type': 'application/json'},
        body: JSON.stringify(DEFAULT_SUBTITLE_STYLE)
      })
    )

    const offline = vi.fn().mockRejectedValue(new Error('offline'))
    const offlineClient = new CompanionClient(
      DEFAULT_COMPANION_PORT,
      offline as unknown as typeof fetch
    )
    await expect(offlineClient.pushStyle(DEFAULT_SUBTITLE_STYLE)).resolves.toBeUndefined()
  })

  it('rejects on deadline when fetch never resolves', async () => {
    const mockFetch = vi.fn(
      (_url: string, init?: {signal?: AbortSignal}) =>
        new Promise((_, reject) => {
          init?.signal?.addEventListener('abort', () => {
            reject(new DOMException('Aborted', 'AbortError'))
          })
        })
    )

    const client = new CompanionClient(17890, mockFetch as unknown as typeof fetch)
    await expect(client.health(undefined, {timeoutMs: 20})).rejects.toThrow()
    expect(mockFetch).toHaveBeenCalledOnce()
  })

  it('propagates caller abort without waiting for the deadline', async () => {
    const controller = new AbortController()
    const mockFetch = vi.fn(
      (_url: string, init?: {signal?: AbortSignal}) =>
        new Promise((_, reject) => {
          init?.signal?.addEventListener('abort', () => {
            reject(controller.signal.reason ?? new DOMException('Aborted', 'AbortError'))
          })
        })
    )

    const client = new CompanionClient(17890, mockFetch as unknown as typeof fetch)
    const pending = client.health(controller.signal, {timeoutMs: 60_000})
    controller.abort(new Error('user cancel'))
    await expect(pending).rejects.toThrow('user cancel')
  })

  it('throws descriptive error when server returns non-OK status', async () => {
    const mockFetch = vi.fn().mockResolvedValue({
      ok: false,
      status: 400,
      text: async () => '{"error":"cues must not be empty"}'
    })

    const client = new CompanionClient(17890, mockFetch as unknown as typeof fetch)
    await expect(
      client.dubBatch({
        video_id: 'abc',
        target_lang: 'vi',
        synthesize: false,
        cues: []
      })
    ).rejects.toThrow(/400/)
  })

  it('posts POST /api/transcribe-url and surfaces server error messages', async () => {
    const mockFetch = vi.fn().mockResolvedValueOnce({
      ok: true,
      status: 200,
      json: async () => ({
        video_id: 'noCap123',
        language: 'en',
        cancelled: false,
        cues: [
          {
            id: '1',
            start_ms: 0,
            end_ms: 2000,
            text: 'Transcribed from audio.'
          }
        ]
      })
    })

    const client = new CompanionClient(17890, mockFetch as unknown as typeof fetch)
    const res = await client.transcribeUrl({
      url: 'https://www.youtube.com/watch?v=noCap123',
      video_id: 'noCap123',
      request_id: 'req-1'
    })

    expect(mockFetch).toHaveBeenCalledWith(
      'http://127.0.0.1:17890/api/transcribe-url',
      expect.objectContaining({
        method: 'POST',
        headers: {'Content-Type': 'application/json'}
      })
    )
    expect(res.cues).toHaveLength(1)
    expect(res.cues[0].text).toBe('Transcribed from audio.')

    mockFetch.mockResolvedValueOnce({
      ok: false,
      status: 503,
      text: async () =>
        JSON.stringify({
          error:
            'yt-dlp is not available. Install yt-dlp and ensure it is in PATH to transcribe videos without captions.'
        })
    })

    await expect(
      client.transcribeUrl({
        url: 'https://www.youtube.com/watch?v=noCap123',
        video_id: 'noCap123'
      })
    ).rejects.toThrow(/yt-dlp is not available/)
  })
})
