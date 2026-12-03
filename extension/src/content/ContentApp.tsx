import {useCallback, useEffect, useRef, useState} from 'react'
import {findActiveCue, type DisplayCue, type OverlayMode} from '../lib/subtitleSync'
import type {DubBatchResult} from '../shared/messages'
import {
  DEFAULT_SETTINGS,
  getSettings,
  saveSettings,
  subscribeSettings,
  type ExtensionSettings
} from '../shared/storage'
import {SubtitleOverlay} from './SubtitleOverlay'
import {extractVideoId, fetchSegmentedCuesForVideo} from './youtubeExtractor'

const BATCH_SIZE = 25

function nextMode(mode: OverlayMode): OverlayMode {
  if (mode === 'bilingual') return 'translated'
  if (mode === 'translated') return 'hidden'
  return 'bilingual'
}

export default function ContentApp() {
  const [settings, setSettings] = useState<ExtensionSettings>(DEFAULT_SETTINGS)
  const [cues, setCues] = useState<DisplayCue[]>([])
  const [activeCue, setActiveCue] = useState<DisplayCue | null>(null)
  const [statusText, setStatusText] = useState<string | null>(null)

  const loadedVideoIdRef = useRef<string | null>(null)
  const runIdRef = useRef(0)

  useEffect(() => {
    void getSettings().then(setSettings)
    return subscribeSettings(setSettings)
  }, [])

  const loadVideoCaptions = useCallback(
    async (videoId: string, activeSettings: ExtensionSettings) => {
      const currentRun = ++runIdRef.current
      setCues([])
      setActiveCue(null)

      if (!activeSettings.dubbingEnabled) {
        setStatusText('Paused')
        return
      }

      setStatusText('Loading captions…')
      try {
        const extracted = await fetchSegmentedCuesForVideo('en')
        if (runIdRef.current !== currentRun) return

        if (!extracted || extracted.cues.length === 0) {
          setStatusText('No captions')
          return
        }

        const initialCues: DisplayCue[] = extracted.cues.map((c) => ({
          id: c.id,
          start_ms: c.start_ms,
          end_ms: c.end_ms,
          source_text: c.text,
          translated_text: ''
        }))
        setCues(initialCues)
        setStatusText(`Translating (${initialCues.length})…`)

        for (let i = 0; i < extracted.cues.length; i += BATCH_SIZE) {
          if (runIdRef.current !== currentRun) return
          const batch = extracted.cues.slice(i, i + BATCH_SIZE)

          const result = (await chrome.runtime.sendMessage({
            type: 'DUB_BATCH',
            port: activeSettings.companionPort,
            payload: {
              video_id: videoId,
              request_id: `${videoId}-${currentRun}-${i}`,
              target_lang: activeSettings.targetLang,
              cues: batch,
              synthesize: false
            }
          })) as DubBatchResult | undefined

          if (runIdRef.current !== currentRun) return

          if (!result || !result.ok) {
            setStatusText('Companion offline')
            return
          }

          const translatedById = new Map(
            result.data.cues.map((c) => [c.id, c.translated_text])
          )

          setCues((prev) =>
            prev.map((cue) =>
              translatedById.has(cue.id)
                ? {...cue, translated_text: translatedById.get(cue.id) ?? cue.translated_text}
                : cue
            )
          )
        }

        if (runIdRef.current === currentRun) {
          setStatusText(null)
        }
      } catch (err) {
        if (runIdRef.current === currentRun) {
          setStatusText(err instanceof Error ? err.message : 'Caption error')
        }
      }
    },
    []
  )

  useEffect(() => {
    const checkAndLoad = () => {
      const videoId = extractVideoId(location.href)
      if (!videoId) {
        loadedVideoIdRef.current = null
        setCues([])
        setActiveCue(null)
        setStatusText(null)
        return
      }
      if (loadedVideoIdRef.current !== videoId) {
        loadedVideoIdRef.current = videoId
        void loadVideoCaptions(videoId, settings)
      }
    }

    checkAndLoad()

    const onNavigate = () => {
      loadedVideoIdRef.current = null
      checkAndLoad()
    }

    window.addEventListener('yt-navigate-finish', onNavigate)
    window.addEventListener('popstate', onNavigate)
    return () => {
      window.removeEventListener('yt-navigate-finish', onNavigate)
      window.removeEventListener('popstate', onNavigate)
    }
  }, [loadVideoCaptions, settings])

  useEffect(() => {
    const videoId = extractVideoId(location.href)
    if (!videoId) return
    if (!settings.dubbingEnabled) {
      runIdRef.current++
      setStatusText('Paused')
      return
    }
    if (loadedVideoIdRef.current === videoId && cues.length === 0) {
      void loadVideoCaptions(videoId, settings)
    }
  }, [settings.dubbingEnabled, settings.companionPort, settings.targetLang, cues.length, loadVideoCaptions, settings])

  useEffect(() => {
    const syncToVideo = () => {
      const video = document.querySelector<HTMLVideoElement>('video.html5-main-video, video')
      if (!video) {
        setActiveCue(null)
        return
      }
      const currentMs = Math.round(video.currentTime * 1000)
      setActiveCue(findActiveCue(cues, currentMs))
    }

    syncToVideo()
    const video = document.querySelector<HTMLVideoElement>('video.html5-main-video, video')
    if (!video) return

    video.addEventListener('timeupdate', syncToVideo)
    video.addEventListener('seeked', syncToVideo)
    return () => {
      video.removeEventListener('timeupdate', syncToVideo)
      video.removeEventListener('seeked', syncToVideo)
    }
  }, [cues])

  const handleCycleMode = () => {
    const updated = nextMode(settings.overlayMode)
    setSettings((prev) => ({...prev, overlayMode: updated}))
    void saveSettings({overlayMode: updated})
  }

  if (!extractVideoId(location.href) || !settings.dubbingEnabled) {
    return null
  }

  return (
    <SubtitleOverlay
      cue={activeCue}
      mode={settings.overlayMode}
      statusText={statusText}
      onCycleMode={handleCycleMode}
    />
  )
}
