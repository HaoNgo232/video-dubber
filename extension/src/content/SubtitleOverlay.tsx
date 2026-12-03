import {useEffect, useState} from 'react'
import {createPortal} from 'react-dom'
import {formatStyledCue, type SubtitleStyle} from '../lib/subtitleStyle'
import type {DisplayCue, OverlayMode} from '../lib/subtitleSync'

interface SubtitleOverlayProps {
  cue: DisplayCue | null
  mode: OverlayMode
  statusText: string | null
  style: SubtitleStyle
  ducked?: boolean
  dubbingEnabled?: boolean
  onCycleMode: () => void
  onToggleDubbing?: () => void
  onRetry?: () => void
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
  style,
  ducked = false,
  dubbingEnabled = true,
  onCycleMode,
  onToggleDubbing,
  onRetry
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

  const styled =
    dubbingEnabled && mode !== 'hidden' && cue
      ? formatStyledCue({
          translatedText: cue.translated_text,
          sourceText: cue.source_text,
          mode,
          style
        })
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
          {onRetry ? (
            <button type="button" className="vd-mode-pill" onClick={onRetry} title="Retry connection">
              Retry
            </button>
          ) : null}
        </div>
      ) : statusText && dubbingEnabled ? (
        <div className="vd-status-toast">
          {statusText}
          {onRetry ? (
            <button type="button" className="vd-mode-pill" onClick={onRetry} title="Retry connection">
              Retry
            </button>
          ) : null}
        </div>
      ) : null}

      {styled ? (
        <div
          className="vd-subtitle-box"
          role="region"
          aria-label="Dubbed subtitles"
          style={{
            fontSize: style.fontSizePx,
            color: style.textColor,
            backgroundColor: style.backgroundColor,
            top: style.position === 'top' ? 68 : undefined,
            bottom: style.position === 'bottom' ? 68 : undefined
          }}
          data-vd-position={style.position}
        >
          {styled.translatedLines.map((line, i) => (
            <div key={`t-${i}`} className="vd-line-translated">
              {line}
            </div>
          ))}
          {styled.sourceLines.map((line, i) => (
            <div key={`s-${i}`} className="vd-line-source">
              {line}
            </div>
          ))}
        </div>
      ) : null}
    </div>
  )
}
