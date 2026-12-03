import http from 'node:http'
import path from 'node:path'
import {fileURLToPath} from 'node:url'
import {chromium, expect, test} from '@playwright/test'

const __dirname = path.dirname(fileURLToPath(import.meta.url))
const EXTENSION_DIR = path.resolve(__dirname, '../dist/chrome')

function createSilentWavBase64(durationSec = 1.5, sampleRate = 8000): string {
  const numSamples = Math.floor(durationSec * sampleRate)
  const dataSize = numSamples * 2
  const buf = Buffer.alloc(44 + dataSize)
  buf.write('RIFF', 0)
  buf.writeUInt32LE(36 + dataSize, 4)
  buf.write('WAVE', 8)
  buf.write('fmt ', 12)
  buf.writeUInt32LE(16, 16) // PCM chunk size
  buf.writeUInt16LE(1, 20) // PCM format
  buf.writeUInt16LE(1, 22) // mono
  buf.writeUInt32LE(sampleRate, 24)
  buf.writeUInt32LE(sampleRate * 2, 28)
  buf.writeUInt16LE(2, 32)
  buf.writeUInt16LE(16, 34)
  buf.write('data', 36)
  buf.writeUInt32LE(dataSize, 40)
  return buf.toString('base64')
}

interface MockServerState {
  port: number
  dubBatchRequests: Array<{video_id: string; cues: Array<{id: string; text: string}>}>
  transcribeRequests: Array<{url: string; video_id: string}>
  close: () => Promise<void>
}

async function startMockCompanionServer(): Promise<MockServerState> {
  const dubBatchRequests: MockServerState['dubBatchRequests'] = []
  const transcribeRequests: MockServerState['transcribeRequests'] = []
  const wavBase64 = createSilentWavBase64(1.2)

  const server = http.createServer((req, res) => {
    const chunks: Buffer[] = []
    req.on('data', (c: Buffer) => chunks.push(c))
    req.on('end', () => {
      const bodyStr = Buffer.concat(chunks).toString('utf8')
      res.setHeader('Content-Type', 'application/json')

      if (req.method === 'GET' && req.url === '/health') {
        res.writeHead(200)
        res.end(
          JSON.stringify({
            status: 'ok',
            version: '0.1.0-mock',
            chat_model: 'mock-llm',
            tts_model: 'mock-tts',
            tts_mode: 'edge-tts',
            capabilities: {
              translate: true,
              tts: true,
              yt_dlp_available: true,
              transcriber_available: true
            }
          })
        )
        return
      }

      if (req.method === 'POST' && req.url === '/api/dub-batch') {
        const parsed = JSON.parse(bodyStr) as {
          video_id: string
          target_lang: string
          cues: Array<{id: string; start_ms: number; end_ms: number; text: string}>
        }
        dubBatchRequests.push({
          video_id: parsed.video_id,
          cues: parsed.cues.map((c) => ({id: c.id, text: c.text}))
        })
        res.writeHead(200)
        res.end(
          JSON.stringify({
            video_id: parsed.video_id,
            target_lang: parsed.target_lang,
            active_tts_model: 'mock-tts',
            cancelled: false,
            cues: parsed.cues.map((c) => ({
              id: c.id,
              start_ms: c.start_ms,
              end_ms: c.end_ms,
              source_text: c.text,
              translated_text: `[VI] ${c.text}`,
              audio_base64: wavBase64,
              audio_mime: 'audio/wav',
              error: null
            }))
          })
        )
        return
      }

      if (req.method === 'POST' && req.url === '/api/transcribe-url') {
        const parsed = JSON.parse(bodyStr) as {url: string; video_id: string}
        transcribeRequests.push({url: parsed.url, video_id: parsed.video_id})
        res.writeHead(200)
        res.end(
          JSON.stringify({
            video_id: parsed.video_id,
            language: 'en',
            cancelled: false,
            cues: [
              {
                id: '1',
                start_ms: 0,
                end_ms: 4000,
                text: 'Fallback transcribed line one.'
              },
              {
                id: '2',
                start_ms: 4000,
                end_ms: 8000,
                text: 'Fallback transcribed line two.'
              }
            ]
          })
        )
        return
      }

      if (req.method === 'POST' && req.url === '/api/cancel') {
        res.writeHead(200)
        res.end(JSON.stringify({cancelled: true}))
        return
      }

      res.writeHead(404)
      res.end(JSON.stringify({error: 'not found'}))
    })
  })

  await new Promise<void>((resolve) => {
    server.listen(0, '127.0.0.1', () => resolve())
  })
  const addr = server.address()
  if (!addr || typeof addr === 'string') {
    throw new Error('Failed to bind mock companion server')
  }

  return {
    port: addr.port,
    dubBatchRequests,
    transcribeRequests,
    close: () => new Promise<void>((resolve) => server.close(() => resolve()))
  }
}

test.describe('Video Dubber Extension Fixture E2E', () => {
  test('renders bilingual overlay, ducks GainNode, hits OPFS cache on seek, and falls back to /api/transcribe-url', async () => {
    const mockServer = await startMockCompanionServer()
    const mediaWav = Buffer.from(createSilentWavBase64(12.0), 'base64')

    const context = await chromium.launchPersistentContext('', {
      headless: true,
      channel: 'chromium',
      args: [
        '--headless=new',
        `--disable-extensions-except=${EXTENSION_DIR}`,
        `--load-extension=${EXTENSION_DIR}`,
        '--autoplay-policy=no-user-gesture-required'
      ]
    })

    try {
      let [serviceWorker] = context.serviceWorkers()
      if (!serviceWorker) {
        serviceWorker = await context.waitForEvent('serviceworker')
      }

      const extensionId = new URL(serviceWorker.url()).host

      // Point extension to the ephemeral mock companion server port
      await serviceWorker.evaluate(async (port) => {
        await chrome.storage.local.set({
          companionPort: port,
          dubbingEnabled: true,
          overlayMode: 'bilingual',
          targetLang: 'vi'
        })
      }, mockServer.port)

      // Verify popup connects to mock server
      const popupPage = await context.newPage()
      await popupPage.goto(`chrome-extension://${extensionId}/action/index.html`)
      await expect(popupPage.locator('.status-badge')).toHaveText('Connected')
      await popupPage.close()

      // Route mock YouTube pages & timedtext
      await context.route('https://www.youtube.com/**', async (route) => {
        const url = new URL(route.request().url())

        if (url.pathname === '/mock-media.wav') {
          await route.fulfill({
            status: 200,
            contentType: 'audio/wav',
            body: mediaWav
          })
          return
        }

        if (url.pathname === '/api/timedtext') {
          await route.fulfill({
            status: 200,
            contentType: 'application/json',
            body: JSON.stringify({
              events: [
                {tStartMs: 0, dDurationMs: 3500, segs: [{utf8: 'Hello from fixture video.'}]},
                {tStartMs: 4000, dDurationMs: 3500, segs: [{utf8: 'Second caption sentence.'}]}
              ]
            })
          })
          return
        }

        const videoId = url.searchParams.get('v') ?? 'fixtureCap01'
        const playerResponse =
          videoId === 'fixtureNoCap02'
            ? {captions: {playerCaptionsTracklistRenderer: {captionTracks: []}}}
            : {
                captions: {
                  playerCaptionsTracklistRenderer: {
                    captionTracks: [
                      {
                        baseUrl: `https://www.youtube.com/api/timedtext?v=${videoId}&lang=en`,
                        languageCode: 'en',
                        name: {simpleText: 'English'}
                      }
                    ]
                  }
                }
              }

        const html = `<!doctype html>
<html>
  <head><meta charset="utf-8"><title>Mock YouTube</title></head>
  <body>
    <div id="movie_player" class="html5-video-player">
      <video class="html5-main-video" src="https://www.youtube.com/mock-media.wav" controls></video>
      <div class="ytp-caption-window-container">YouTube native caption</div>
      <div class="ytp-right-controls"></div>
    </div>
    <script>var ytInitialPlayerResponse = ${JSON.stringify(playerResponse)};</script>
  </body>
</html>`
        await route.fulfill({status: 200, contentType: 'text/html', body: html})
      })

      const page = await context.newPage()
      const pageErrors: string[] = []
      page.on('pageerror', (err) => pageErrors.push(err.message))

      // 1. Load captioned fixture video
      await page.goto('https://www.youtube.com/watch?v=fixtureCap01')

      // Bilingual overlay renders and native YouTube captions are hidden
      await expect(page.locator('.vd-line-translated')).toHaveText('[VI] Hello from fixture video.')
      await expect(page.locator('.vd-line-source')).toHaveText('Hello from fixture video.')
      await expect(page.locator('.ytp-caption-window-container')).toBeHidden()
      expect(mockServer.dubBatchRequests.length).toBeGreaterThanOrEqual(1)

      // Play video to trigger DubbedAudioPlayer + GainNode ducking
      await page.evaluate(async () => {
        const video = document.querySelector('video')!
        video.currentTime = 0.2
        await video.play()
        video.dispatchEvent(new Event('timeupdate'))
      })

      await expect(page.locator('.vd-overlay-root')).toHaveAttribute('data-vd-ducked', 'true')

      // Verify OPFS cache entry exists and seek back to 0.3s does not re-request Cue 1
      await expect
        .poll(async () => {
          return page.evaluate(async () => {
            try {
              const root = await navigator.storage.getDirectory()
              const dir = await root.getDirectoryHandle('video-dubber-tts-cache')
              const entries: string[] = []
              for await (const [name] of (
                dir as unknown as {entries: () => AsyncIterable<[string, unknown]>}
              ).entries()) {
                entries.push(name)
              }
              return entries.length
            } catch {
              return 0
            }
          })
        })
        .toBeGreaterThanOrEqual(1)

      const batchesBeforeSeek = mockServer.dubBatchRequests.length
      await page.evaluate(() => {
        const video = document.querySelector('video')!
        video.currentTime = 4.2
        video.dispatchEvent(new Event('seeked'))
      })
      await expect(page.locator('.vd-line-translated')).toHaveText('[VI] Second caption sentence.')

      await page.evaluate(() => {
        const video = document.querySelector('video')!
        video.currentTime = 0.3
        video.dispatchEvent(new Event('seeked'))
      })
      await expect(page.locator('.vd-line-translated')).toHaveText('[VI] Hello from fixture video.')
      expect(mockServer.dubBatchRequests.length).toBe(batchesBeforeSeek)

      // Toggle dubbing off -> restores native captions, then toggle back on -> hides them
      const toggleBtn = page.locator('.vd-ytp-dub-btn')
      await toggleBtn.click()
      await expect(page.locator('.ytp-caption-window-container')).toBeVisible()
      await toggleBtn.click()
      await expect(page.locator('.ytp-caption-window-container')).toBeHidden()

      // 2. Load captionless fixture video -> triggers /api/transcribe-url fallback
      await page.goto('https://www.youtube.com/watch?v=fixtureNoCap02')
      await expect
        .poll(() => mockServer.transcribeRequests.length)
        .toBe(1)
      expect(mockServer.transcribeRequests[0].video_id).toBe('fixtureNoCap02')

      await expect(page.locator('.vd-line-translated')).toHaveText(
        '[VI] Fallback transcribed line one.'
      )
      expect(pageErrors).toEqual([])
      await page.close()
    } finally {
      await context.close()
      await mockServer.close()
    }
  })
})
