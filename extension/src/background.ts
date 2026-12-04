import {CompanionClient} from './lib/companionClient'
import type {BackgroundMessage} from './shared/messages'
import {getSettings} from './shared/storage'

const timedTextUrlByTab = new Map<string, string>()

if (typeof chrome !== 'undefined' && chrome.webRequest?.onBeforeRequest) {
  chrome.webRequest.onBeforeRequest.addListener(
    (details) => {
      if (details.tabId < 0 || !details.url.includes('/api/timedtext')) return
      try {
        const parsed = new URL(details.url)
        if (!parsed.searchParams.get('pot')) return
        const videoId = parsed.searchParams.get('v') ?? ''
        timedTextUrlByTab.set(`${details.tabId}:${videoId}`, details.url)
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
      case 'PUSH_STYLE':
        return handleCompanionMessage(message.port, sendResponse, async (client) => {
          await client.pushStyle(message.payload)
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
            ? (timedTextUrlByTab.get(`${tabId}:${message.videoId}`) ?? null)
            : null
        sendResponse({ok: true, data: url})
        return false
      }
      default:
        return false
    }
  }
)
