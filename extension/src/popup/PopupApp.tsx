import {useCallback, useEffect, useState} from 'react'
import {DEFAULT_COMPANION_PORT, type HealthResponse} from '../lib/companionClient'
import {
  coerceSubtitleStyle,
  DEFAULT_SUBTITLE_STYLE,
  formatStyledCue,
  previewStageClass,
  type SubtitlePosition,
  type SubtitleStyle
} from '../lib/subtitleStyle'
import type {OverlayMode} from '../lib/subtitleSync'
import type {HealthCheckResult} from '../shared/messages'
import {
  DEFAULT_SETTINGS,
  getSettings,
  saveSettings,
  type ExtensionSettings
} from '../shared/storage'

type ConnectionState =
  | {status: 'checking'}
  | {status: 'connected'; health: HealthResponse}
  | {status: 'offline'; error: string}

const OVERLAY_MODES: Array<{value: OverlayMode; label: string}> = [
  {value: 'bilingual', label: 'Bilingual'},
  {value: 'translated', label: 'VI Only'},
  {value: 'hidden', label: 'Hidden'}
]

const POSITIONS: Array<{value: SubtitlePosition; label: string}> = [
  {value: 'top', label: 'Top'},
  {value: 'bottom', label: 'Bottom'}
]

const PREVIEW_CUE = {
  translated: 'Xin chào các bạn, đây là phụ đề mẫu tiếng Việt.',
  source: 'Hello everyone, this is a sample subtitle cue.'
}

export default function PopupApp() {
  const [settings, setSettings] = useState<ExtensionSettings>(DEFAULT_SETTINGS)
  const [portInput, setPortInput] = useState<string>(String(DEFAULT_COMPANION_PORT))
  const [conn, setConn] = useState<ConnectionState>({status: 'checking'})
  const [styleOpen, setStyleOpen] = useState(false)
  const [draft, setDraft] = useState<SubtitleStyle>(DEFAULT_SUBTITLE_STYLE)
  const [draftMode, setDraftMode] = useState<OverlayMode>('bilingual')

  const checkHealth = useCallback(async (port: number) => {
    setConn({status: 'checking'})
    try {
      const res = (await chrome.runtime.sendMessage({
        type: 'HEALTH_CHECK',
        port
      })) as HealthCheckResult | undefined

      if (res && res.ok) {
        setConn({status: 'connected', health: res.data})
      } else {
        setConn({
          status: 'offline',
          error: res?.error ?? 'No response from Companion Server'
        })
      }
    } catch (err) {
      setConn({
        status: 'offline',
        error: err instanceof Error ? err.message : 'Connection failed'
      })
    }
  }, [])

  useEffect(() => {
    void getSettings().then((loaded) => {
      setSettings(loaded)
      setPortInput(String(loaded.companionPort))
      setDraft(loaded.style)
      void checkHealth(loaded.companionPort)
    })
  }, [checkHealth])

  // Apply can happen while the companion is offline, so push the stored style
  // again on the next successful health check instead of leaving desktop stale.
  useEffect(() => {
    if (conn.status !== 'connected') return
    void chrome.runtime
      .sendMessage({
        type: 'PUSH_STYLE',
        port: settings.companionPort,
        payload: settings.style
      })
      .catch(() => undefined)
  }, [conn.status, settings.companionPort, settings.style])

  const handleToggleDubbing = () => {
    const next = !settings.dubbingEnabled
    setSettings((prev) => ({...prev, dubbingEnabled: next}))
    void saveSettings({dubbingEnabled: next})
  }

  const openStyleEditor = () => {
    setDraft(settings.style)
    setDraftMode(settings.overlayMode)
    setStyleOpen(true)
  }

  const handleStyleApply = () => {
    const style = coerceSubtitleStyle(draft)
    setDraft(style)
    setSettings((prev) => ({...prev, style, overlayMode: draftMode}))
    void saveSettings({style, overlayMode: draftMode})
    setStyleOpen(false)
  }

  const preview = formatStyledCue({
    translatedText: PREVIEW_CUE.translated,
    sourceText: PREVIEW_CUE.source,
    mode: draftMode === 'hidden' ? 'translated' : draftMode,
    style: draft
  })
  const handlePortSave = () => {
    const parsed = Number.parseInt(portInput, 10)
    const validPort =
      Number.isFinite(parsed) && parsed > 0 && parsed <= 65535
        ? parsed
        : DEFAULT_COMPANION_PORT
    setPortInput(String(validPort))
    setSettings((prev) => ({...prev, companionPort: validPort}))
    void saveSettings({companionPort: validPort})
    void checkHealth(validPort)
  }

  return (
    <main className="popup-root">
      <header className="popup-header">
        <div>
          <h1 className="popup-title">Video Dubber</h1>
          <p className="popup-subtitle">YouTube Companion</p>
        </div>
        <span className={`status-badge status-${conn.status}`}>
          {conn.status === 'connected'
            ? 'Connected'
            : conn.status === 'checking'
              ? 'Checking…'
              : 'Offline'}
        </span>
      </header>

      <section className="popup-card">
        <div className="row-between">
          <span className="label">Dubbing &amp; Subtitles</span>
          <button
            type="button"
            role="switch"
            aria-checked={settings.dubbingEnabled}
            className={`toggle-btn ${settings.dubbingEnabled ? 'is-on' : ''}`}
            onClick={handleToggleDubbing}
          >
            {settings.dubbingEnabled ? 'Enabled' : 'Paused'}
          </button>
        </div>

      </section>

      <section className="popup-card">
        <div className="field-group">
          <label htmlFor="companion-port" className="label">
            Companion Port (127.0.0.1)
          </label>
          <div className="port-row">
            <input
              id="companion-port"
              type="number"
              min={1}
              max={65535}
              value={portInput}
              onChange={(e) => setPortInput(e.target.value)}
              className="port-input"
            />
            <button type="button" className="secondary-btn" onClick={handlePortSave}>
              Apply
            </button>
            <button
              type="button"
              className="secondary-btn"
              onClick={() => void checkHealth(settings.companionPort)}
            >
              Retry
            </button>
          </div>
        </div>

        {conn.status === 'connected' ? (
          <dl className="health-meta">
            <div>
              <dt>Version</dt>
              <dd>{conn.health.version}</dd>
            </div>
            <div>
              <dt>Chat</dt>
              <dd>{conn.health.chat_model}</dd>
            </div>
            <div>
              <dt>TTS</dt>
              <dd>{conn.health.tts_model}</dd>
            </div>
          </dl>
        ) : conn.status === 'offline' ? (
          <p className="error-hint">
            Start desktop app with <code>--serve</code> on port {settings.companionPort}.
          </p>
        ) : null}
      </section>

      <section className="popup-card">
        <div className="row-between">
          <span className="label">Subtitle Style</span>
          <button type="button" className="secondary-btn" onClick={openStyleEditor}>
            Customize
          </button>
        </div>
        <p className="style-summary">
          {settings.style.fontSizePx}px · {settings.style.maxCharsPerCue} chars ·{' '}
          {settings.style.maxLines} lines · {settings.style.position === 'top' ? 'Top' : 'Bottom'}
        </p>
      </section>

      {styleOpen ? (
        <div className="modal-backdrop" role="dialog" aria-modal="true" aria-label="Subtitle style">
          <div className="modal">
            <div className={previewStageClass(draft.position)}>
              <div
                className="style-preview"
                style={{
                  fontSize: draft.fontSizePx,
                  color: draft.textColor,
                  backgroundColor: draft.backgroundColor
                }}
              >
                {preview.translatedLines.map((line, i) => (
                  <div key={`t-${i}`}>{line}</div>
                ))}
                {preview.sourceLines.map((line, i) => (
                  <div key={`s-${i}`} className="style-preview-source">
                    {line}
                  </div>
                ))}
              </div>
            </div>

            <div className="field-group">
              <span className="label">Overlay Mode</span>
              <div className="segmented">
                {OVERLAY_MODES.map((m) => (
                  <button
                    key={m.value}
                    type="button"
                    className={`seg-btn ${draftMode === m.value ? 'is-active' : ''}`}
                    onClick={() => setDraftMode(m.value)}
                  >
                    {m.label}
                  </button>
                ))}
              </div>
            </div>

            <div className="field-group">
              <label htmlFor="style-font-size" className="label">
                Font size: {draft.fontSizePx}px
              </label>
              <input
                id="style-font-size"
                type="range"
                min={12}
                max={48}
                value={draft.fontSizePx}
                onChange={(e) => setDraft((d) => ({...d, fontSizePx: Number(e.target.value)}))}
              />
            </div>

            <div className="style-grid">
              <div className="field-group">
                <label htmlFor="style-max-chars" className="label">
                  Max chars/cue
                </label>
                <input
                  id="style-max-chars"
                  type="number"
                  min={20}
                  max={120}
                  value={draft.maxCharsPerCue}
                  onChange={(e) =>
                    setDraft((d) => ({...d, maxCharsPerCue: Number(e.target.value) || 20}))
                  }
                  className="port-input"
                />
              </div>
              <div className="field-group">
                <label htmlFor="style-max-lines" className="label">
                  Max lines
                </label>
                <input
                  id="style-max-lines"
                  type="number"
                  min={1}
                  max={4}
                  value={draft.maxLines}
                  onChange={(e) => setDraft((d) => ({...d, maxLines: Number(e.target.value) || 1}))}
                  className="port-input"
                />
              </div>
              <div className="field-group">
                <label htmlFor="style-text-color" className="label">
                  Text
                </label>
                <input
                  id="style-text-color"
                  type="color"
                  value={draft.textColor}
                  onChange={(e) => setDraft((d) => ({...d, textColor: e.target.value}))}
                  className="color-input"
                />
              </div>
              <div className="field-group">
                <label htmlFor="style-bg-color" className="label">
                  Background
                </label>
                <input
                  id="style-bg-color"
                  type="color"
                  value={draft.backgroundColor}
                  onChange={(e) => setDraft((d) => ({...d, backgroundColor: e.target.value}))}
                  className="color-input"
                />
              </div>
            </div>

            <div className="field-group">
              <span className="label">Position</span>
              <div className="segmented segmented-2">
                {POSITIONS.map((p) => (
                  <button
                    key={p.value}
                    type="button"
                    className={`seg-btn ${draft.position === p.value ? 'is-active' : ''}`}
                    onClick={() => setDraft((d) => ({...d, position: p.value}))}
                  >
                    {p.label}
                  </button>
                ))}
              </div>
            </div>

            <div className="modal-actions">
              <button type="button" className="secondary-btn" onClick={() => setStyleOpen(false)}>
                Cancel
              </button>
              <button type="button" className="primary-btn" onClick={handleStyleApply}>
                Áp dụng
              </button>
            </div>
          </div>
        </div>
      ) : null}
    </main>
  )
}
