import {CompanionClient} from './lib/companionClient'
import type {BackgroundMessage} from './shared/messages'
import {getSettings} from './shared/storage'

interface CapturedTimedTextEntry {
  url: string
  score: number
}

const timedTextUrlByTab = new Map<string, CapturedTimedTextEntry>()

function scoreTimedTextUrl(url: URL): number {
  const hasPot = Boolean(url.searchParams.get('pot'))
  const hasPlayerClient =
    Boolean(url.searchParams.get('cplayer')) || Boolean(url.searchParams.get('c'))
  if (hasPot && hasPlayerClient) return 3
  if (hasPot) return 2
  if (hasPlayerClient) return 1
  return 0
}

if (typeof chrome !== 'undefined' && chrome.webRequest?.onBeforeRequest) {
  chrome.webRequest.onBeforeRequest.addListener(
    (details) => {
      if (details.tabId < 0 || !details.url.includes('/api/timedtext')) return
      try {
        const parsed = new URL(details.url)
        const score = scoreTimedTextUrl(parsed)
        if (score === 0) return
        const videoId = parsed.searchParams.get('v') ?? ''
        const key = `${details.tabId}:${videoId}`
        const existing = timedTextUrlByTab.get(key)
        if (!existing || score >= existing.score) {
          timedTextUrlByTab.set(key, {url: details.url, score})
        }
      } catch {
        // Ignore malformed URLs.
      }
    },
    {urls: ['https://www.youtube.com/api/timedtext*']}
  )
}

function handleCompanionMessage<T>(
  portOverride: number | undefined,
  sendResponse: (response: unknown) => void,
  action: (client: CompanionClient) => Promise<T>
): true {
  void (async () => {
    try {
      const settings = await getSettings()
      const client = new CompanionClient(portOverride ?? settings.companionPort)
      const data = await action(client)
      sendResponse({ok: true, data})
    } catch (err) {
      sendResponse({
        ok: false,
        error: err instanceof Error ? err.message : String(err)
      })
    }
  })()
  return true
}

chrome.runtime.onMessage.addListener(
  (message: BackgroundMessage | undefined, _sender, sendResponse) => {
    if (!message || !message.type) return false

    switch (message.type) {
      case 'HEALTH_CHECK':
        return handleCompanionMessage(message.port, sendResponse, (client) => client.health())
      case 'DUB_BATCH':
        return handleCompanionMessage(message.port, sendResponse, (client) =>
          client.dubBatch(message.payload)
        )
      case 'CANCEL_DUB':
        return handleCompanionMessage(message.port, sendResponse, async (client) => {
          await client.cancel(message.payload)
          return null
        })
      case 'TRANSCRIBE_URL':
        return handleCompanionMessage(message.port, sendResponse, (client) =>
          client.transcribeUrl(message.payload)
        )
      case 'GET_TIMEDTEXT_URL': {
        const tabId = _sender.tab?.id
        const url =
          tabId != null
            ? (timedTextUrlByTab.get(`${tabId}:${message.videoId}`)?.url ?? null)
            : null
        sendResponse({ok: true, data: url})
        return false
      }
      default:
        return false
    }
  }
)
