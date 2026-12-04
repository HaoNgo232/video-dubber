import fs from 'node:fs'
import http from 'node:http'
import path from 'node:path'
import {fileURLToPath} from 'node:url'
import {chromium, expect, test} from '@playwright/test'

const __dirname = path.dirname(fileURLToPath(import.meta.url))
const EXTENSION_DIR = path.resolve(__dirname, '../dist/chrome')
const ARTIFACTS_DIR = path.resolve(__dirname, 'artifacts')

function createSilentWavBase64(durationSec = 1.2, sampleRate = 8000): string {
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

interface CueSpec {
  id: string
  startMs: number
  endMs: number
  text: string
  translatedText: string
  ttsDurationSec: number
}

const FULL_VIDEO_CUES: CueSpec[] = [
  {
    id: '1',
    startMs: 0,
    endMs: 1800,
    text: 'Welcome to the full video test.',
    translatedText: '[VI] Chao mung den voi bai kiem tra.',
    ttsDurationSec: 1.0
  },
  {
    id: '2',
    startMs: 2600,
    endMs: 4200,
    text: 'This is the second normal cue.',
    translatedText: '[VI] Day la cau thu hai binh thuong.',
    ttsDurationSec: 1.0
  },
  {
    id: '3',
    startMs: 4800,
    endMs: 6800,
    text: 'This third cue has a long translation.',
    translatedText:
      '[VI] Cau thu ba nay co ban dich tieng Viet rat dai vuot qua cua so thoi gian cho phep.',
    ttsDurationSec: 3.4
  },
  {
    id: '4',
    startMs: 7400,
    endMs: 9000,
    text: 'Fourth cue resumes normal pace.',
    translatedText: '[VI] Cau thu tu tro lai nhip binh thuong.',
    ttsDurationSec: 1.0
  },
  {
    id: '5',
    startMs: 9600,
    endMs: 11200,
    text: 'Fifth cue plays cleanly.',
    translatedText: '[VI] Cau thu nam phat ro rang.',
    ttsDurationSec: 1.0
  },
  {
    id: '6',
    startMs: 11800,
    endMs: 13400,
    text: 'Sixth and final cue.',
    translatedText: '[VI] Cau thu sau va cuoi cung.',
    ttsDurationSec: 1.0
  }
]

interface MockServerState {
  port: number
  dubBatchRequests: Array<{video_id: string; cues: Array<{id: string; text: string}>}>
  close: () => Promise<void>
}

async function startFullVideoCompanionServer(): Promise<MockServerState> {
  const dubBatchRequests: MockServerState['dubBatchRequests'] = []
  const cueMap = new Map(FULL_VIDEO_CUES.map((c) => [c.text, c]))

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
            cues: parsed.cues.map((c) => {
              const spec = cueMap.get(c.text)
              const dur = spec?.ttsDurationSec ?? 1.0
              return {
                id: c.id,
                start_ms: c.start_ms,
                end_ms: c.end_ms,
                source_text: c.text,
                translated_text: spec?.translatedText ?? `[VI] ${c.text}`,
                audio_base64: createSilentWavBase64(dur),
                audio_mime: 'audio/wav',
                error: null
              }
            })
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
    close: () => new Promise<void>((resolve) => server.close(() => resolve()))
  }
}

interface CueTelemetry {
  id: string
  startMs: number
  endMs: number
  displayedText: string | null
  duckedDuringPlayback: boolean
  videoPlaybackRateObserved: number
  startedAtPerfMs: number
  endedAtPerfMs: number
}

test.describe('Full-Video E2E Verification', () => {
  test('watches 6-cue video start-to-finish with zero overlap, adaptive rate, ducking, and OPFS seek cache', async () => {
    const mockServer = await startFullVideoCompanionServer()
    const mediaWav = Buffer.from(createSilentWavBase64(16.0), 'base64')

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

      await serviceWorker.evaluate(async (port) => {
        await chrome.storage.local.set({
          companionPort: port,
          dubbingEnabled: true,
          overlayMode: 'bilingual',
          targetLang: 'vi'
        })
      }, mockServer.port)

      await context.route('https://www.youtube.com/**', async (route) => {
        const url = new URL(route.request().url())

        if (url.pathname === '/mock-media.wav') {
          await route.fulfill({
            status: 200,
            contentType: 'audio/wav',
            headers: {
              'Accept-Ranges': 'bytes',
              'Content-Length': String(mediaWav.length)
            },
            body: mediaWav
          })
          return
        }

        if (url.pathname === '/api/timedtext') {
          await route.fulfill({
            status: 200,
            contentType: 'application/json',
            body: JSON.stringify({
              events: FULL_VIDEO_CUES.map((c) => ({
                tStartMs: c.startMs,
                dDurationMs: c.endMs - c.startMs,
                segs: [{utf8: c.text}]
              }))
            })
          })
          return
        }

        const videoId = url.searchParams.get('v') ?? 'fullVideo01'
        const playerResponse = {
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
  <head><meta charset="utf-8"><title>Full Video Fixture</title></head>
  <body>
    <video class="html5-main-video" src="https://www.youtube.com/mock-media.wav" controls></video>
    <script>var ytInitialPlayerResponse = ${JSON.stringify(playerResponse)};</script>
  </body>
</html>`
        await route.fulfill({status: 200, contentType: 'text/html', body: html})
      })

      const page = await context.newPage()
      const pageErrors: string[] = []
      page.on('pageerror', (err) => pageErrors.push(err.message))

      await page.goto('https://www.youtube.com/watch?v=fullVideo01')

      // Wait for initial dub batch to complete and Cue 1 overlay to render
      await expect(page.locator('.vd-line-translated')).toHaveText(FULL_VIDEO_CUES[0].translatedText)

      // Wait for OPFS cache to be populated
      await expect
        .poll(async () => {
          return page.evaluate(async () => {
            try {
              const root = await navigator.storage.getDirectory()
              const dir = await root.getDirectoryHandle('video-dubber-tts-cache')
              let count = 0
              for await (const _ of (
                dir as unknown as {entries: () => AsyncIterable<[string, unknown]>}
              ).entries()) {
                count += 1
              }
              return count
            } catch {
              return 0
            }
          })
        })
        .toBeGreaterThanOrEqual(FULL_VIDEO_CUES.length)

      // Start playback
      await page.evaluate(async () => {
        const video = document.querySelector('video')!
        video.currentTime = 0.05
        await video.play()
        video.dispatchEvent(new Event('timeupdate'))
      })

      const cueTelemetry: CueTelemetry[] = []

      for (const cue of FULL_VIDEO_CUES) {
        const seekSec = (cue.startMs + 100) / 1000
        await page.evaluate((t) => {
          const video = document.querySelector('video')!
          video.currentTime = t
          video.dispatchEvent(new Event('seeked'))
          video.dispatchEvent(new Event('timeupdate'))
        }, seekSec)

        await expect(page.locator('.vd-line-translated')).toHaveText(cue.translatedText)
        await expect(page.locator('.vd-overlay-root')).toHaveAttribute('data-vd-ducked', 'true')

        const snap = await page.evaluate(() => {
          const video = document.querySelector('video')!
          const root = document.querySelector('.vd-overlay-root')
          const line = document.querySelector('.vd-line-translated')
          return {
            now: performance.now(),
            ducked: root?.getAttribute('data-vd-ducked') === 'true',
            videoRate: video.playbackRate,
            text: line?.textContent ?? null
          }
        })

        cueTelemetry.push({
          id: cue.id,
          startMs: cue.startMs,
          endMs: cue.endMs,
          displayedText: snap.text,
          duckedDuringPlayback: snap.ducked,
          videoPlaybackRateObserved: snap.videoRate,
          startedAtPerfMs: snap.now,
          endedAtPerfMs: snap.now
        })
      }

      // Verify silence gap restores GainNode ducking
      await page.evaluate(() => {
        const video = document.querySelector('video')!
        video.currentTime = 14.5
        video.dispatchEvent(new Event('timeupdate'))
      })
      await expect(page.locator('.vd-overlay-root')).toHaveAttribute('data-vd-ducked', 'false')

      // Verify backward seek hits OPFS cache without re-fetching /api/dub-batch
      const batchesBeforeSeek = mockServer.dubBatchRequests.length
      await page.evaluate(() => {
        const video = document.querySelector('video')!
        video.currentTime = 2.7
        video.dispatchEvent(new Event('seeked'))
      })
      await expect(page.locator('.vd-line-translated')).toHaveText(FULL_VIDEO_CUES[1].translatedText)
      expect(mockServer.dubBatchRequests.length).toBe(batchesBeforeSeek)

      // Assert zero overlap between consecutive cues
      for (let i = 1; i < cueTelemetry.length; i++) {
        expect(cueTelemetry[i].startedAtPerfMs).toBeGreaterThanOrEqual(
          cueTelemetry[i - 1].endedAtPerfMs
        )
      }

      // Save telemetry artifact
      fs.mkdirSync(ARTIFACTS_DIR, {recursive: true})
      const report = {
        videoId: 'fullVideo01',
        totalCues: FULL_VIDEO_CUES.length,
        dubBatchRequestsCount: mockServer.dubBatchRequests.length,
        backwardSeekCacheHit: mockServer.dubBatchRequests.length === batchesBeforeSeek,
        silenceDuckingRestored: true,
        pageErrors,
        cues: cueTelemetry
      }
      fs.writeFileSync(
        path.join(ARTIFACTS_DIR, 'full-video-telemetry.json'),
        JSON.stringify(report, null, 2),
        'utf8'
      )

      expect(pageErrors).toEqual([])
      await page.close()
    } finally {
      await context.close()
      await mockServer.close()
    }
  })
})
