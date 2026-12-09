import {DEFAULT_COMPANION_PORT} from '../lib/companionClient'
import type {OverlayMode} from '../lib/subtitleSync'

export interface ExtensionSettings {
  companionPort: number
  dubbingEnabled: boolean
  voiceEnabled: boolean
  overlayMode: OverlayMode
  targetLang: string
  subtitleFontSizePx: number
  subtitleBgOpacity: number
  subtitleBottomOffsetPx: number
}

export const DEFAULT_SETTINGS: ExtensionSettings = {
  companionPort: DEFAULT_COMPANION_PORT,
  dubbingEnabled: true,
  voiceEnabled: true,
  overlayMode: 'bilingual',
  targetLang: 'vi',
  subtitleFontSizePx: 18,
  subtitleBgOpacity: 74,
  subtitleBottomOffsetPx: 68
}

function clampNumber(value: unknown, min: number, max: number, fallback: number): number {
  if (typeof value !== 'number' || !Number.isFinite(value)) return fallback
  return Math.min(max, Math.max(min, Math.round(value)))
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
    voiceEnabled:
      typeof stored.voiceEnabled === 'boolean'
        ? stored.voiceEnabled
        : DEFAULT_SETTINGS.voiceEnabled,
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
    subtitleFontSizePx: clampNumber(
      stored.subtitleFontSizePx,
      14,
      32,
      DEFAULT_SETTINGS.subtitleFontSizePx
    ),
    subtitleBgOpacity: clampNumber(
      stored.subtitleBgOpacity,
      0,
      100,
      DEFAULT_SETTINGS.subtitleBgOpacity
    ),
    subtitleBottomOffsetPx: clampNumber(
      stored.subtitleBottomOffsetPx,
      16,
      160,
      DEFAULT_SETTINGS.subtitleBottomOffsetPx
    )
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
    changes: Record<string, chrome.storage.StorageChange>,
    areaName: string
  ) => {
    if (areaName !== 'local') return
    if (
      changes.companionPort ||
      changes.dubbingEnabled ||
      changes.voiceEnabled ||
      changes.overlayMode ||
      changes.targetLang ||
      changes.subtitleFontSizePx ||
      changes.subtitleBgOpacity ||
      changes.subtitleBottomOffsetPx
    ) {
      void getSettings().then(onChange)
    }
  }
  chrome.storage.onChanged.addListener(listener)
  return () => chrome.storage.onChanged.removeListener(listener)
}
