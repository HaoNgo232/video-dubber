import http from 'node:http'
import path from 'node:path'
import {fileURLToPath} from 'node:url'
import {chromium, expect, test, type BrowserContext, type Page, type Worker} from '@playwright/test'

const EXTENSION_DIR = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../dist/chrome')

interface MockCompanionOptions {
  audioDurationSec: number
  synthDelayMs?: number
}

interface MockCompanion {
  port: number
  close: () => Promise<void>
}

interface FixtureCaption {
  tStartMs: number
  dDurationMs: number
  segs: Array<{utf8: string}>
}

function createSilentWavBase64(durationSec: number, sampleRate = 8000): string {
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

async function startMockCompanion(options: MockCompanionOptions): Promise<MockCompanion> {
  const audioBase64 = createSilentWavBase64(options.audioDurationSec)
  const synthDelayMs = options.synthDelayMs ?? 0

  const server = http.createServer((req, res) => {
    const chunks: Buffer[] = []
    req.on('data', (chunk: Buffer) => chunks.push(chunk))
    req.on('end', async () => {
      const body = Buffer.concat(chunks).toString('utf8')
      res.setHeader('Content-Type', 'application/json')

      if (req.method === 'GET' && req.url === '/health') {
        res.writeHead(200)
        res.end(
          JSON.stringify({
            status: 'ok',
            version: '0.1.0-mock',
            chat_model: 'mock-llm',
            tts_model: 'mock-tts',
            capabilities: {translate: true, tts: true, yt_dlp_available: true, transcriber_available: true}
          })
        )
        return
      }

      if (req.method === 'POST' && req.url === '/api/dub-batch') {
        const parsed = JSON.parse(body) as {
          video_id: string
          target_lang: string
          synthesize: boolean
          cues: Array<{id: string; start_ms: number; end_ms: number; text: string}>
        }
        if (parsed.synthesize && synthDelayMs > 0) {
          await new Promise((resolve) => setTimeout(resolve, synthDelayMs))
        }
        res.writeHead(200)
        res.end(
          JSON.stringify({
            video_id: parsed.video_id,
            target_lang: parsed.target_lang,
            active_tts_model: 'mock-tts',
            cancelled: false,
            cues: parsed.cues.map((cue) => ({
              id: cue.id,
              start_ms: cue.start_ms,
              end_ms: cue.end_ms,
              source_text: cue.text,
              translated_text: `[VI] ${cue.text}`,
              ...(parsed.synthesize
                ? {audio_base64: audioBase64, audio_mime: 'audio/wav'}
                : {}),
              error: null
            }))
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
  const address = server.address()
  if (!address || typeof address === 'string') {
    throw new Error('Failed to bind mock companion server')
  }

  return {
    port: address.port,
    close: () => new Promise<void>((resolve) => server.close(() => resolve()))
  }
}

async function launchWithSettings(
  port: number,
  overrides: Record<string, unknown>
): Promise<{context: BrowserContext; serviceWorker: Worker}> {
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

  let [serviceWorker] = context.serviceWorkers()
  if (!serviceWorker) {
    serviceWorker = await context.waitForEvent('serviceworker')
  }

  await serviceWorker.evaluate(
    async ({companionPort, settings}) => {
      await chrome.storage.local.set({companionPort, ...settings})
    },
    {
      companionPort: port,
      settings: {
        dubbingEnabled: true,
        voiceEnabled: true,
        overlayMode: 'bilingual',
        targetLang: 'vi',
        ...overrides
      }
    }
  )

  return {context, serviceWorker}
}

async function openFixturePage(
  context: BrowserContext,
  videoId: string,
  captions: FixtureCaption[]
): Promise<Page> {
  const mediaWav = Buffer.from(createSilentWavBase64(30), 'base64')

  await context.route('https://www.youtube.com/**', async (route) => {
    const url = new URL(route.request().url())

    if (url.pathname === '/mock-media.wav') {
      await route.fulfill({status: 200, contentType: 'audio/wav', body: mediaWav})
      return
    }

    if (url.pathname === '/api/timedtext') {
      await route.fulfill({
        status: 200,
        contentType: 'application/json',
        body: JSON.stringify({events: captions})
      })
      return
    }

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
  await page.goto(`https://www.youtube.com/watch?v=${videoId}`)
  return page
}

async function startPlayback(page: Page): Promise<void> {
  await page.evaluate(async () => {
    const video = document.querySelector('video')
    if (!video) throw new Error('fixture video missing')
    video.currentTime = 0.1
    await video.play()
    video.dispatchEvent(new Event('timeupdate'))
  })
}

test.describe('Voice toggle playback', () => {
  test('re-enabling voice pauses playback until the active cue has audio', async () => {
    const mock = await startMockCompanion({audioDurationSec: 2, synthDelayMs: 2500})
    const {context, serviceWorker} = await launchWithSettings(mock.port, {voiceEnabled: false})

    try {
      const page = await openFixturePage(context, 'voiceToggle01', [
        {tStartMs: 0, dDurationMs: 4000, segs: [{utf8: 'First sentence for toggling.'}]},
        {tStartMs: 4500, dDurationMs: 4000, segs: [{utf8: 'Second sentence for toggling.'}]}
      ])

      await expect(page.locator('.vd-line-translated')).toHaveText('[VI] First sentence for toggling.')
      await startPlayback(page)
      await page.waitForFunction(() => (document.querySelector('video')?.currentTime ?? 0) > 0.4)

      expect(await page.locator('.vd-overlay-root').getAttribute('data-vd-ducked')).toBe('false')

      await serviceWorker.evaluate(async () => {
        await chrome.storage.local.set({voiceEnabled: true})
      })

      // With the voice just enabled the active cue has no audio yet, so playback
      // must pause for buffering instead of letting the narration fall behind.
      await expect
        .poll(() => page.evaluate(() => document.querySelector('video')?.paused ?? false), {
          timeout: 2000
        })
        .toBe(true)

      // The delayed synthesis response releases the buffering pause.
      await expect
        .poll(() => page.evaluate(() => document.querySelector('video')?.paused ?? true), {
          timeout: 10_000
        })
        .toBe(false)
      await expect
        .poll(() => page.locator('.vd-overlay-root').getAttribute('data-vd-ducked'), {
          timeout: 5000
        })
        .toBe('true')
    } finally {
      await context.close()
      await mock.close()
    }
  })

  test('keeps narrating past the end of the displayed cue', async () => {
    const mock = await startMockCompanion({audioDurationSec: 8})
    const {context} = await launchWithSettings(mock.port, {voiceEnabled: true})

    try {
      const page = await openFixturePage(context, 'voiceLong01', [
        {tStartMs: 0, dDurationMs: 3000, segs: [{utf8: 'The first spoken sentence.'}]},
        {tStartMs: 4500, dDurationMs: 4000, segs: [{utf8: 'The second spoken sentence.'}]}
      ])

      await expect(page.locator('.vd-line-translated')).toHaveText('[VI] The first spoken sentence.')
      await startPlayback(page)
      await expect
        .poll(() => page.locator('.vd-overlay-root').getAttribute('data-vd-ducked'), {timeout: 10_000})
        .toBe('true')

      // Wait inside the gap between the two cues. The display cue is gone, but
      // the 8s narration for the first sentence is still playing.
      await page.waitForFunction(
        () => {
          const video = document.querySelector('video')
          return !!video && video.currentTime > 3.2 && video.currentTime < 4.4
        },
        undefined,
        {timeout: 20_000}
      )

      expect(await page.locator('.vd-line-translated').count()).toBe(0)
      expect(await page.locator('.vd-overlay-root').getAttribute('data-vd-ducked')).toBe('true')
    } finally {
      await context.close()
      await mock.close()
    }
  })
})
