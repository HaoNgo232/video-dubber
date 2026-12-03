import type {DisplayCue, OverlayMode} from '../lib/subtitleSync'

interface SubtitleOverlayProps {
  cue: DisplayCue | null
  mode: OverlayMode
  statusText: string | null
  ducked?: boolean
  onCycleMode: () => void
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
  onCycleMode
}: SubtitleOverlayProps) {
  return (
    <div
      className="vd-overlay-root"
      data-vd-mode={mode}
      data-vd-ducked={ducked ? 'true' : 'false'}
    >
      <div className="vd-toolbar">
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

      {mode !== 'hidden' && cue ? (
        <div className="vd-subtitle-box" role="region" aria-label="Dubbed subtitles">
          {cue.translated_text ? (
            <div className="vd-line-translated">{cue.translated_text}</div>
          ) : null}
          {mode === 'bilingual' ? (
            <div className="vd-line-source">{cue.source_text}</div>
          ) : null}
        </div>
      ) : null}
    </div>
  )
}
