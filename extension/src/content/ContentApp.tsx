import {useCallback, useEffect, useRef, useState} from 'react'
import {createVideoAudioDucker} from '../lib/audioDucker'
import {DubbedAudioPlayer} from '../lib/dubbedAudioPlayer'
import {DubbingScheduler, type ScheduledCue} from '../lib/dubbingScheduler'
import {createBrowserAudioCache, type OpfsAudioCache} from '../lib/opfsAudioCache'
import {logEvent} from '../lib/logger'
import {findActiveCue, decideBufferPause, type OverlayMode} from '../lib/subtitleSync'
import type {DubBatchResult, TranscribeUrlResult} from '../shared/messages'
import {
  DEFAULT_SETTINGS,
  getSettings,
  saveSettings,
  subscribeSettings,
  type ExtensionSettings
} from '../shared/storage'
import {SubtitleOverlay} from './SubtitleOverlay'
import {shouldMountVideoPollers} from './videoPageGate'
import {extractVideoId, fetchSegmentedCuesForVideo} from './youtubeExtractor'

function nextMode(mode: OverlayMode): OverlayMode {
  if (mode === 'bilingual') return 'translated'
  if (mode === 'translated') return 'hidden'
  return 'bilingual'
}

function getYouTubeVideoElement(): HTMLVideoElement | null {
  return document.querySelector<HTMLVideoElement>('video.html5-main-video, video')
}

export default function ContentApp() {
  const [settings, setSettings] = useState<ExtensionSettings>(DEFAULT_SETTINGS)
  const [videoEl, setVideoEl] = useState<HTMLVideoElement | null>(() => getYouTubeVideoElement())
  const [cues, setCues] = useState<ScheduledCue[]>([])
  const [activeCue, setActiveCue] = useState<ScheduledCue | null>(null)
  const [statusText, setStatusText] = useState<string | null>(null)
  const [isOffline, setIsOffline] = useState(false)
  const [isDucked, setIsDucked] = useState(false)

  const loadedVideoIdRef = useRef<string | null>(null)
  const runIdRef = useRef(0)
  const pausedForBufferingRef = useRef(false)
  const cacheRef = useRef<OpfsAudioCache | null>(null)
  const schedulerRef = useRef<DubbingScheduler | null>(null)
  const playerRef = useRef<DubbedAudioPlayer | null>(null)
  const cuesRef = useRef<ScheduledCue[]>([])
  const settingsRef = useRef<ExtensionSettings>(settings)

  cuesRef.current = cues
  settingsRef.current = settings

  useEffect(() => {
    cacheRef.current = createBrowserAudioCache()
    void cacheRef.current?.prune()
    void getSettings().then(setSettings)
    return subscribeSettings(setSettings)
  }, [])

  const disposeScheduler = useCallback(() => {
    schedulerRef.current?.dispose()
    schedulerRef.current = null
    playerRef.current?.handleSeek()
  }, [])

  const syncPlaybackState = useCallback(
    (
      video: HTMLVideoElement | null,
      cuesList: ScheduledCue[],
      currentMs: number,
      dubbingEnabled: boolean
    ): ScheduledCue | null => {
      if (!video) {
        setActiveCue(null)
        return null
      }
      const active = findActiveCue(cuesList, currentMs)
      const activeIndex = active ? cuesList.findIndex((c) => c.id === active.id) : -1
      const nextCue =
        activeIndex >= 0 && activeIndex + 1 < cuesList.length ? cuesList[activeIndex + 1] : null
      setActiveCue(active)
      const decision = decideBufferPause({
        dubbingEnabled,
        active,
        pausedForBuffering: pausedForBufferingRef.current,
        videoPaused: video.paused,
        userInitiated: false
      })
      pausedForBufferingRef.current = decision.pausedForBuffering
      if (decision.pauseVideo) {
        video.pause()
        logEvent('info', 'ContentApp', `paused for buffering at cue ${active?.id}`)
        const readyCount = cuesList.filter((c) => Boolean(c.translated_text)).length
        setStatusText(`Đang dịch & tạo giọng (${readyCount}/${cuesList.length} câu)…`)
      } else if (decision.resumeVideo) {
        logEvent('info', 'ContentApp', `resumed from buffering at cue ${active?.id ?? 'none'}`)
        void video.play().catch(() => undefined)
      }
      if (dubbingEnabled && !decision.pauseVideo && cuesList.length > 0) {
        setStatusText(null)
      }
      playerRef.current?.sync({
        cue: active,
        nextCue,
        videoTimeMs: currentMs,
        videoPaused: video.paused,
        videoPlaybackRate: video.playbackRate,
        enabled: dubbingEnabled,
        setVideoPlaybackRate: (rate) => {
          if (Math.abs(video.playbackRate - rate) >= 0.001) {
            video.playbackRate = rate
          }
        }
      })
      setIsDucked(playerRef.current?.isDucked() ?? false)
      return active
    },
    []
  )

  const loadVideoCaptions = useCallback(
    async (videoId: string, activeSettings: ExtensionSettings) => {
      const currentRun = ++runIdRef.current
      disposeScheduler()
      setCues([])
      setActiveCue(null)

      if (!activeSettings.dubbingEnabled) {
        setStatusText('Paused')
        return
      }

      setStatusText('Loading captions…')
      setIsOffline(false)
      try {
        const extracted = await fetchSegmentedCuesForVideo('en')
        if (runIdRef.current !== currentRun) return

        let sourceCues = extracted?.cues ?? []
        if (sourceCues.length === 0) {
          logEvent('info', 'ContentApp', `no captions found for ${videoId}, falling back to transcribe-url`)
          setStatusText('No captions — transcribing audio…')
          const transcribeResult = (await chrome.runtime.sendMessage({
            type: 'TRANSCRIBE_URL',
            port: activeSettings.companionPort,
            payload: {
              url: location.href,
              video_id: videoId,
              request_id: `transcribe-${videoId}-${currentRun}`
            }
          })) as TranscribeUrlResult | undefined

          if (runIdRef.current !== currentRun) return

          if (!transcribeResult || !transcribeResult.ok) {
            setStatusText(transcribeResult?.error ?? 'Transcription failed: Companion offline')
            setIsOffline(true)
            return
          }

          if (transcribeResult.data.cancelled || transcribeResult.data.cues.length === 0) {
            setStatusText('No captions')
            return
          }

          sourceCues = transcribeResult.data.cues
        }

        const scheduler = new DubbingScheduler({
          videoId,
          targetLang: activeSettings.targetLang,
          cues: sourceCues,
          cache: cacheRef.current,
          dubBatch: async (payload, signal) => {
            if (signal.aborted) {
              throw new DOMException('Aborted', 'AbortError')
            }
            const result = (await chrome.runtime.sendMessage({
              type: 'DUB_BATCH',
              port: activeSettings.companionPort,
              payload
            })) as DubBatchResult | undefined

            if (!result || !result.ok) {
              throw new Error(result?.error ?? 'Companion offline')
            }
            return result.data
          },
          cancel: async (payload) => {
            await chrome.runtime
              .sendMessage({
                type: 'CANCEL_DUB',
                port: activeSettings.companionPort,
                payload
              })
              .catch(() => undefined)
          },
          onCuesUpdated: (updated) => {
            if (runIdRef.current !== currentRun) return
            setCues(updated)
            setStatusText(null)

            const video = getYouTubeVideoElement()
            if (video) {
              const currentMs = Math.round(video.currentTime * 1000)
              syncPlaybackState(video, updated, currentMs, activeSettings.dubbingEnabled)
            }
          },
          onError: () => {
            if (runIdRef.current === currentRun) {
              setStatusText('Companion offline')
              setIsOffline(true)
            }
          }
        })

        schedulerRef.current = scheduler
        setCues(scheduler.getCues())
        setStatusText('Translating…')

        const video = getYouTubeVideoElement()
        const initialMs = video ? Math.round(video.currentTime * 1000) : 0
        await scheduler.updatePlayhead(initialMs)
      } catch (err) {
        if (runIdRef.current === currentRun) {
          setStatusText(err instanceof Error ? err.message : 'Caption error')
        }
      }
    },
    [disposeScheduler, syncPlaybackState]
  )

  useEffect(() => {
    const checkAndLoad = () => {
      const videoId = extractVideoId(location.href)
      if (!videoId) {
        loadedVideoIdRef.current = null
        disposeScheduler()
        setCues([])
        setActiveCue(null)
        setStatusText(null)
        return
      }
      if (loadedVideoIdRef.current !== videoId) {
        loadedVideoIdRef.current = videoId
        void loadVideoCaptions(videoId, settingsRef.current)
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
  }, [disposeScheduler, loadVideoCaptions])

  useEffect(() => {
    const videoId = extractVideoId(location.href)
    if (!videoId) return
    if (!settings.dubbingEnabled) {
      runIdRef.current++
      disposeScheduler()
      pausedForBufferingRef.current = false
      setCues([])
      setActiveCue(null)
      setStatusText('Paused')
      return
    }
    if (loadedVideoIdRef.current === videoId && cues.length === 0) {
      void loadVideoCaptions(videoId, settingsRef.current)
    }
  }, [
    settings.dubbingEnabled,
    settings.companionPort,
    settings.targetLang,
    cues.length,
    disposeScheduler,
    loadVideoCaptions
  ])

  useEffect(() => {
    // No video page, no pollers: skip background work on feed/home/channel.
    if (!shouldMountVideoPollers()) return
    const syncVideoElement = () => {
      const found = getYouTubeVideoElement()
      setVideoEl((prev) => (prev === found ? prev : found))
    }
    syncVideoElement()
    const timer = window.setInterval(syncVideoElement, 500)
    window.addEventListener('yt-navigate-finish', syncVideoElement)
    return () => {
      window.clearInterval(timer)
      window.removeEventListener('yt-navigate-finish', syncVideoElement)
    }
  }, [])

  useEffect(() => {
    const video = videoEl
    if (!video) {
      setActiveCue(null)
      return
    }

    const ducker = createVideoAudioDucker(video)
    const player = new DubbedAudioPlayer(ducker)
    playerRef.current = player

    const syncToVideo = () => {
      const currentMs = Math.round(video.currentTime * 1000)
      syncPlaybackState(video, cuesRef.current, currentMs, settings.dubbingEnabled)
      if (settings.dubbingEnabled) {
        void schedulerRef.current?.updatePlayhead(currentMs)
      }
    }

    const clearStall = () => {
      if (pausedForBufferingRef.current) {
        pausedForBufferingRef.current = false
        logEvent('info', 'ContentApp', 'cleared buffering stall on user play/seek')
      }
    }

    const onPlay = () => {
      clearStall()
      syncToVideo()
    }

    const onSeeked = () => {
      clearStall()
      const currentMs = Math.round(video.currentTime * 1000)
      player.handleSeek()
      if (settings.dubbingEnabled) {
        void schedulerRef.current?.seek(currentMs)
      }
      syncPlaybackState(video, cuesRef.current, currentMs, settings.dubbingEnabled)
    }

    syncToVideo()
    video.addEventListener('timeupdate', syncToVideo)
    video.addEventListener('play', onPlay)
    video.addEventListener('pause', syncToVideo)
    video.addEventListener('ratechange', syncToVideo)
    video.addEventListener('seeked', onSeeked)

    return () => {
      video.removeEventListener('timeupdate', syncToVideo)
      video.removeEventListener('play', onPlay)
      video.removeEventListener('pause', syncToVideo)
      video.removeEventListener('ratechange', syncToVideo)
      video.removeEventListener('seeked', onSeeked)
      player.dispose()
      if (playerRef.current === player) {
        playerRef.current = null
      }
    }
  }, [videoEl, settings.dubbingEnabled, syncPlaybackState])

  useEffect(() => {
    const STYLE_ID = 'vd-hide-yt-captions-style'
    const shouldHide = settings.dubbingEnabled && settings.overlayMode !== 'hidden'
    let styleEl = document.getElementById(STYLE_ID) as HTMLStyleElement | null
    if (shouldHide) {
      if (!styleEl) {
        styleEl = document.createElement('style')
        styleEl.id = STYLE_ID
        styleEl.textContent =
          '#movie_player .ytp-caption-window-container, .html5-video-player .ytp-caption-window-container { display: none !important; opacity: 0 !important; }'
        document.head.appendChild(styleEl)
      }
    } else if (styleEl) {
      styleEl.remove()
    }
    return () => {
      document.getElementById(STYLE_ID)?.remove()
    }
  }, [settings.dubbingEnabled, settings.overlayMode])

  const handleCycleMode = () => {
    const updated = nextMode(settings.overlayMode)
    setSettings((prev) => ({...prev, overlayMode: updated}))
    void saveSettings({overlayMode: updated})
  }

  const handleToggleDubbing = () => {
    const updated = !settings.dubbingEnabled
    setSettings((prev) => ({...prev, dubbingEnabled: updated}))
    void saveSettings({dubbingEnabled: updated})
  }

  const handleRetry = () => {
    const videoId = loadedVideoIdRef.current ?? extractVideoId(location.href)
    if (videoId) {
      void loadVideoCaptions(videoId, settingsRef.current)
    }
  }

  if (!extractVideoId(location.href)) {
    return null
  }

  return (
    <SubtitleOverlay
      cue={settings.dubbingEnabled ? activeCue : null}
      mode={settings.overlayMode}
      statusText={statusText}
      style={settings.style}
      ducked={isDucked}
      dubbingEnabled={settings.dubbingEnabled}
      onCycleMode={handleCycleMode}
      onToggleDubbing={handleToggleDubbing}
      onRetry={isOffline ? handleRetry : undefined}
    />
  )
}
