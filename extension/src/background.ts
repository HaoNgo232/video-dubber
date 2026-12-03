import {CompanionClient} from './lib/companionClient'
import type {BackgroundMessage} from './shared/messages'
import {getSettings} from './shared/storage'

chrome.runtime.onMessage.addListener(
  (message: BackgroundMessage | undefined, _sender, sendResponse) => {
    if (!message || !message.type) return false

    if (message.type === 'HEALTH_CHECK') {
      void (async () => {
        try {
          const settings = await getSettings()
          const client = new CompanionClient(message.port ?? settings.companionPort)
          const data = await client.health()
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

    if (message.type === 'DUB_BATCH') {
      void (async () => {
        try {
          const settings = await getSettings()
          const client = new CompanionClient(message.port ?? settings.companionPort)
          const data = await client.dubBatch(message.payload)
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

    if (message.type === 'CANCEL_DUB') {
      void (async () => {
        try {
          const settings = await getSettings()
          const client = new CompanionClient(message.port ?? settings.companionPort)
          await client.cancel(message.payload)
          sendResponse({ok: true, data: null})
        } catch (err) {
          sendResponse({
            ok: false,
            error: err instanceof Error ? err.message : String(err)
          })
        }
      })()
      return true
    }

    if (message.type === 'TRANSCRIBE_URL') {
      void (async () => {
        try {
          const settings = await getSettings()
          const client = new CompanionClient(message.port ?? settings.companionPort)
          const data = await client.transcribeUrl(message.payload)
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

    return false
  }
)
