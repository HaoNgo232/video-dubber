import {DEFAULT_COMPANION_PORT} from '../lib/companionClient'
import {
  coerceSubtitleStyle,
  DEFAULT_SUBTITLE_STYLE,
  type SubtitleStyle
} from '../lib/subtitleStyle'
import type {OverlayMode} from '../lib/subtitleSync'

export interface ExtensionSettings {
  companionPort: number
  dubbingEnabled: boolean
  overlayMode: OverlayMode
  targetLang: string
  style: SubtitleStyle
}

export const DEFAULT_SETTINGS: ExtensionSettings = {
  companionPort: DEFAULT_COMPANION_PORT,
  dubbingEnabled: true,
  overlayMode: 'bilingual',
  targetLang: 'vi',
  style: {...DEFAULT_SUBTITLE_STYLE}
}

export async function getSettings(): Promise<ExtensionSettings> {
  if (typeof chrome === 'undefined' || !chrome.storage?.local) {
    return {...DEFAULT_SETTINGS}
  }
  const stored = await chrome.storage.local.get(DEFAULT_SETTINGS)
  return {
    companionPort:
      typeof stored.companionPort === 'number' && stored.companionPort > 0
        ? stored.companionPort
        : DEFAULT_COMPANION_PORT,
    dubbingEnabled:
      typeof stored.dubbingEnabled === 'boolean'
        ? stored.dubbingEnabled
        : DEFAULT_SETTINGS.dubbingEnabled,
    overlayMode:
      stored.overlayMode === 'bilingual' ||
      stored.overlayMode === 'translated' ||
      stored.overlayMode === 'hidden'
        ? stored.overlayMode
        : DEFAULT_SETTINGS.overlayMode,
    targetLang:
      typeof stored.targetLang === 'string' && stored.targetLang.length > 0
        ? stored.targetLang
        : DEFAULT_SETTINGS.targetLang,
    style: coerceSubtitleStyle(stored.style)
  }
}

let saveQueue: Promise<unknown> = Promise.resolve()

export function saveSettings(
  partial: Partial<ExtensionSettings>
): Promise<ExtensionSettings> {
  const run = saveQueue.then(async () => {
    const current = await getSettings()
    const next: ExtensionSettings = {...current, ...partial}
    if (typeof chrome !== 'undefined' && chrome.storage?.local) {
      await chrome.storage.local.set(next)
    }
    return next
  })
  saveQueue = run.catch(() => undefined)
  return run
}

export function subscribeSettings(
  onChange: (settings: ExtensionSettings) => void
): () => void {
  if (typeof chrome === 'undefined' || !chrome.storage?.onChanged) {
    return () => undefined
  }
  const listener = (
    changes: Record<string, {newValue?: unknown; oldValue?: unknown}>,
    areaName: string
  ) => {
    if (areaName !== 'local') return
    if (
      changes.companionPort ||
      changes.dubbingEnabled ||
      changes.overlayMode ||
      changes.targetLang ||
      changes.style
    ) {
      void getSettings().then(onChange)
    }
  }
  chrome.storage.onChanged.addListener(listener)
  return () => chrome.storage.onChanged.removeListener(listener)
}
