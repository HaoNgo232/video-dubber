import {CompanionClient} from './lib/companionClient'
import type {BackgroundMessage} from './shared/messages'
import {getSettings} from './shared/storage'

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
      default:
        return false
    }
  }
)
