import fs from 'node:fs/promises'
import http from 'node:http'
import path from 'node:path'
import {fileURLToPath} from 'node:url'
import {chromium, expect, test} from '@playwright/test'

const __dirname = path.dirname(fileURLToPath(import.meta.url))
const EXTENSION_DIR = path.resolve(__dirname, '../dist/chrome')
const ARTIFACTS_DIR = path.resolve(__dirname, 'artifacts')
const DEFAULT_YOUTUBE_URL =
  process.env.SMOKE_YOUTUBE_URL ?? 'https://www.youtube.com/watch?v=UF8uR6Z6KLc'

function createSilentWavBase64(durationSec = 1.5, sampleRate = 8000): string {
  const numSamples = Math.floor(durationSec * sampleRate)
  const dataSize = numSamples * 2
  const buf = Buffer.alloc(44 + dataSize)
  buf.write('RIFF', 0)
  buf.writeUInt32LE(36 + dataSize, 4)
  buf.write('WAVE', 8)
  buf.write('fmt ', 12)
  buf.writeUInt32LE(16, 16)
  buf.writeUInt16LE(1, 20)
  buf.writeUInt16LE(1, 22)
  buf.writeUInt32LE(sampleRate, 24)
  buf.writeUInt32LE(sampleRate * 2, 28)
  buf.writeUInt16LE(2, 32)
  buf.writeUInt16LE(16, 34)
  buf.write('data', 36)
  buf.writeUInt32LE(dataSize, 40)
  return buf.toString('base64')
}

async function startSmokeCompanionServer() {
  const wavBase64 = createSilentWavBase64(1.2)
  const batches: Array<{video_id: string; cues: Array<{id: string; text: string}>}> = []
  const transcribeCalls: Array<{url: string; video_id: string}> = []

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
            version: '0.1.0-smoke',
            chat_model: 'smoke-mock',
            tts_model: 'smoke-mock',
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
        batches.push({
          video_id: parsed.video_id,
          cues: parsed.cues.map((c) => ({id: c.id, text: c.text}))
        })
        res.writeHead(200)
        res.end(
          JSON.stringify({
            video_id: parsed.video_id,
            target_lang: parsed.target_lang,
            active_tts_model: 'smoke-mock',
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
        transcribeCalls.push({url: parsed.url, video_id: parsed.video_id})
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
                end_ms: 6000,
                text: 'Live YouTube smoke fallback cue.'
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

  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', () => resolve()))
  const addr = server.address()
  if (!addr || typeof addr === 'string') {
    throw new Error('Failed to bind smoke companion server')
  }

  return {
    port: addr.port,
    batches,
    transcribeCalls,
    close: () => new Promise<void>((resolve) => server.close(() => resolve()))
  }
}

test.describe('Real YouTube Smoke Test', () => {
  test('extracts live captionTracks, renders overlay, records sync telemetry, and captures screenshots', async () => {
    await fs.mkdir(ARTIFACTS_DIR, {recursive: true})
    const smokeServer = await startSmokeCompanionServer()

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

    const uncaughtErrors: string[] = []

    try {
      let [serviceWorker] = context.serviceWorkers()
      if (!serviceWorker) {
        serviceWorker = await context.waitForEvent('serviceworker')
      }
      const extensionId = new URL(serviceWorker.url()).host

      await serviceWorker.evaluate(async (port) => {
        await chrome.storage.local.set({
          companionPort: port,
          dubbingEnabled: true,
          overlayMode: 'bilingual',
          targetLang: 'vi'
        })
      }, smokeServer.port)

      const popupPage = await context.newPage()
      popupPage.on('pageerror', (err) => uncaughtErrors.push(`popup pageerror: ${err.message}`))
      await popupPage.goto(`chrome-extension://${extensionId}/action/index.html`)
      await expect(popupPage.locator('.status-badge')).toHaveText('Connected')
      const popupScreenshotPath = path.join(ARTIFACTS_DIR, 'extension-popup.png')
      await popupPage.screenshot({path: popupScreenshotPath})
      await popupPage.close()

      const page = await context.newPage()
      page.on('pageerror', (err) => uncaughtErrors.push(`youtube pageerror: ${err.message}`))

      await page.goto(DEFAULT_YOUTUBE_URL, {waitUntil: 'domcontentloaded'})

      // Verify live captionTracks are present in YouTube's ytInitialPlayerResponse
      await expect
        .poll(
          async () =>
            page.evaluate(() => {
              const scripts = Array.from(document.scripts)
              for (const s of scripts) {
                const t = s.textContent ?? ''
                if (t.includes('"captionTracks"')) return true
              }
              return false
            }),
          {timeout: 20_000}
        )
        .toBe(true)

      // Wait for extension overlay root and live captionTracks -> /api/dub-batch
      await expect(page.locator('.vd-overlay-root')).toBeVisible({timeout: 30_000})
      try {
        await expect
          .poll(() => smokeServer.batches.length, {timeout: 25_000})
          .toBeGreaterThanOrEqual(1)
      } catch (err) {
        const statusPill = await page.locator('.vd-status-pill').textContent().catch(() => null)
        console.log('[smoke debug] statusPill =', statusPill)
        throw err
      }

      // Advance/play video to ensure an active cue is rendered
      await page.evaluate(async () => {
        const video = document.querySelector<HTMLVideoElement>('video.html5-main-video, video')
        if (video) {
          video.muted = true
          if (video.currentTime < 2) {
            video.currentTime = 2
          }
          await video.play().catch(() => undefined)
          video.dispatchEvent(new Event('timeupdate'))
        }
      })

      await expect(page.locator('.vd-subtitle-box')).toBeVisible({timeout: 20_000})

      const overlayScreenshotPath = path.join(ARTIFACTS_DIR, 'youtube-overlay.png')
      await page.screenshot({path: overlayScreenshotPath})

      const telemetry = await page.evaluate(() => {
        const video = document.querySelector<HTMLVideoElement>('video.html5-main-video, video')
        const root = document.querySelector('[data-video-dubber-root="true"]')?.shadowRoot
        const overlayRoot = root?.querySelector('.vd-overlay-root')
        const translated = root?.querySelector('.vd-line-translated')?.textContent ?? null
        const source = root?.querySelector('.vd-line-source')?.textContent ?? null
        return {
          videoCurrentTimeSec: video?.currentTime ?? null,
          videoPaused: video?.paused ?? null,
          videoPlaybackRate: video?.playbackRate ?? null,
          duckedAttr: overlayRoot?.getAttribute('data-vd-ducked') ?? null,
          modeAttr: overlayRoot?.getAttribute('data-vd-mode') ?? null,
          translatedText: translated,
          sourceText: source
        }
      })

      const extractedCuesCount = smokeServer.batches.reduce((acc, b) => acc + b.cues.length, 0)
      expect(extractedCuesCount).toBeGreaterThan(0)
      expect(telemetry.translatedText).toBeTruthy()
      expect(telemetry.sourceText).toBeTruthy()
      expect(uncaughtErrors).toEqual([])

      const telemetryReport = {
        timestamp: new Date().toISOString(),
        videoUrl: DEFAULT_YOUTUBE_URL,
        captionSource: smokeServer.transcribeCalls.length > 0 ? 'transcribe-url-fallback' : 'timedtext',
        extractedCuesCount,
        firstCueSample: smokeServer.batches[0]?.cues[0] ?? null,
        telemetry,
        screenshots: {
          overlay: overlayScreenshotPath,
          popup: popupScreenshotPath
        },
        uncaughtErrors
      }

      await fs.writeFile(
        path.join(ARTIFACTS_DIR, 'smoke-telemetry.json'),
        JSON.stringify(telemetryReport, null, 2),
        'utf8'
      )

      await page.close()
    } finally {
      await context.close()
      await smokeServer.close()
    }
  })
})
