import {useEffect, useState} from 'react'
import {createPortal} from 'react-dom'
import type {DisplayCue, OverlayMode} from '../lib/subtitleSync'

interface SubtitleOverlayProps {
  cue: DisplayCue | null
  mode: OverlayMode
  statusText: string | null
  ducked?: boolean
  dubbingEnabled?: boolean
  fontSizePx?: number
  bgOpacity?: number
  bottomOffsetPx?: number
  onCycleMode: () => void
  onToggleDubbing?: () => void
}

const MODE_LABELS: Record<OverlayMode, string> = {
  bilingual: 'Bilingual',
  translated: 'VI Only',
  hidden: 'Hidden'
}

export function SubtitleOverlay({
  cue,
  mode,
  statusText,
  ducked = false,
  dubbingEnabled = true,
  fontSizePx = 18,
  bgOpacity = 74,
  bottomOffsetPx = 68,
  onCycleMode,
  onToggleDubbing
}: SubtitleOverlayProps) {
  const [ytControls, setYtControls] = useState<HTMLElement | null>(() =>
    document.querySelector<HTMLElement>('.ytp-right-controls')
  )

  useEffect(() => {
    const syncControls = () => {
      const found = document.querySelector<HTMLElement>('.ytp-right-controls')
      setYtControls((prev) => (prev === found ? prev : found))
    }
    syncControls()
    const timer = window.setInterval(syncControls, 500)
    return () => window.clearInterval(timer)
  }, [])

  const playerButton =
    ytControls && onToggleDubbing
      ? createPortal(
          <button
            type="button"
            className="ytp-button vd-ytp-dub-btn"
            onClick={onToggleDubbing}
            aria-pressed={dubbingEnabled}
            title={dubbingEnabled ? 'Video Dubber: On (click to turn off)' : 'Video Dubber: Off (click to dub)'}
            style={{
              display: 'inline-flex',
              alignItems: 'center',
              justifyContent: 'center',
              verticalAlign: 'top',
              padding: 0,
              margin: '0 2px'
            }}
          >
            <svg width="24" height="24" viewBox="0 0 24 24" aria-hidden="true">
              <rect
                x="2"
                y="2"
                width="20"
                height="20"
                rx="6"
                fill={dubbingEnabled ? '#0d9488' : 'rgba(255,255,255,0.22)'}
              />
              <path
                d="M7 10v4M10 7.5v9M13 6v12M16 8.5v7M19 10.5v3"
                stroke="#ffffff"
                strokeWidth="1.9"
                strokeLinecap="round"
              />
            </svg>
          </button>,
          ytControls
        )
      : null

  return (
    <div
      className="vd-overlay-root"
      data-vd-mode={mode}
      data-vd-ducked={ducked ? 'true' : 'false'}
      data-vd-enabled={dubbingEnabled ? 'true' : 'false'}
    >
      {playerButton}
      {!ytControls ? (
        <div className="vd-toolbar">
          {onToggleDubbing ? (
            <button
              type="button"
              className={`vd-dub-pill${dubbingEnabled ? ' is-active' : ''}`}
              onClick={onToggleDubbing}
              aria-pressed={dubbingEnabled}
              title="Toggle Vietnamese dubbing"
            >
              {dubbingEnabled ? 'Dubbing: On' : 'Dubbing: Off'}
            </button>
          ) : null}
          <button
            type="button"
            className="vd-mode-pill"
            onClick={onCycleMode}
            title="Switch subtitle mode (Bilingual / Translated / Hidden)"
          >
            {MODE_LABELS[mode]}
          </button>
          {statusText ? <span className="vd-status-pill">{statusText}</span> : null}
        </div>
      ) : statusText && dubbingEnabled ? (
        <div className="vd-status-toast">{statusText}</div>
      ) : null}

      {dubbingEnabled && mode !== 'hidden' && cue ? (
        <div
          className="vd-subtitle-box"
          role="region"
          aria-label="Dubbed subtitles"
          style={{
            bottom: `${bottomOffsetPx}px`,
            background: `rgba(0, 0, 0, ${bgOpacity / 100})`
          }}
        >
          {cue.translated_text ? (
            <div className="vd-line-translated" style={{fontSize: `${fontSizePx}px`}}>
              {cue.translated_text}
            </div>
          ) : null}
          {mode === 'bilingual' ? (
            <div
              className="vd-line-source"
              style={{fontSize: `${Math.max(11, Math.round(fontSizePx * 0.78))}px`}}
            >
              {cue.source_text}
            </div>
          ) : null}
        </div>
      ) : null}
    </div>
  )
}
