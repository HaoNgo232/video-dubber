import {useCallback, useEffect, useState} from 'react'
import {DEFAULT_COMPANION_PORT, type HealthResponse} from '../lib/companionClient'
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

const CONNECTION_LABELS: Record<ConnectionState['status'], string> = {
  checking: 'Checking',
  connected: 'Connected',
  offline: 'Offline'
}

const OVERLAY_MODES: Array<{value: OverlayMode; label: string}> = [
  {value: 'bilingual', label: 'Bilingual'},
  {value: 'translated', label: 'Vietnamese'},
  {value: 'hidden', label: 'Hidden'}
]

export default function PopupApp() {
  const [settings, setSettings] = useState<ExtensionSettings>(DEFAULT_SETTINGS)
  const [portInput, setPortInput] = useState<string>(String(DEFAULT_COMPANION_PORT))
  const [conn, setConn] = useState<ConnectionState>({status: 'checking'})
  const [showConnection, setShowConnection] = useState(false)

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
      void checkHealth(loaded.companionPort)
    })
  }, [checkHealth])

  useEffect(() => {
    if (conn.status === 'offline') setShowConnection(true)
  }, [conn.status])

  const updatePartial = (partial: Partial<ExtensionSettings>) => {
    setSettings((prev) => ({...prev, ...partial}))
    void saveSettings(partial)
  }

  const handlePortSave = () => {
    const parsed = Number.parseInt(portInput, 10)
    const validPort =
      Number.isFinite(parsed) && parsed > 0 && parsed <= 65535
        ? parsed
        : DEFAULT_COMPANION_PORT
    setPortInput(String(validPort))
    updatePartial({companionPort: validPort})
    void checkHealth(validPort)
  }

  const handleResetSubtitleStyle = () => {
    updatePartial({
      overlayMode: DEFAULT_SETTINGS.overlayMode,
      subtitleFontSizePx: DEFAULT_SETTINGS.subtitleFontSizePx,
      subtitleBgOpacity: DEFAULT_SETTINGS.subtitleBgOpacity,
      subtitleBottomOffsetPx: DEFAULT_SETTINGS.subtitleBottomOffsetPx
    })
  }

  const previewViSize = Math.max(11, Math.round(settings.subtitleFontSizePx * 0.72))
  const previewEnSize = Math.max(11, Math.round(settings.subtitleFontSizePx * 0.56))
  const previewHidden = settings.overlayMode === 'hidden'
  const previewTag = previewHidden
    ? 'Preview · hidden'
    : `Preview · ${settings.subtitleFontSizePx}px · scaled`

  return (
    <main className="popup-root">
      <header className="popup-header">
        <div className="brand">
          <svg
            className="brand-mark"
            width="16"
            height="16"
            viewBox="0 0 16 16"
            aria-hidden="true"
          >
            <path
              d="M2 6.5v3M5 4.5v7M8 3v10M11 4.5v7M14 6.5v3"
              fill="none"
              stroke="currentColor"
              strokeWidth="1.5"
              strokeLinecap="round"
            />
          </svg>
          <h1 className="popup-title">Video Dubber</h1>
        </div>
        <div className="header-actions">
          <span
            className={`status-badge status-${conn.status}`}
            role="status"
            aria-live="polite"
          >
            <span className="status-dot" aria-hidden="true" />
            {CONNECTION_LABELS[conn.status]}
          </span>
          <button
            type="button"
            role="switch"
            aria-checked={settings.dubbingEnabled}
            aria-label="Dubbing"
            className={`toggle-btn ${settings.dubbingEnabled ? 'is-on' : ''}`}
            onClick={() => updatePartial({dubbingEnabled: !settings.dubbingEnabled})}
          >
            {settings.dubbingEnabled ? 'On' : 'Paused'}
          </button>
        </div>
      </header>

      <section className="preview-stage" aria-label="Subtitle preview">
        <span className="preview-tag">{previewTag}</span>
        {previewHidden ? (
          <span className="preview-hidden">Subtitles hidden</span>
        ) : (
          <div
            className="preview-box"
            style={{
              background: `rgba(0, 0, 0, ${settings.subtitleBgOpacity / 100})`
            }}
          >
            <div className="preview-vi" style={{fontSize: `${previewViSize}px`}}>
              Hôm nay mình sẽ học cách thiết lập.
            </div>
            {settings.overlayMode === 'bilingual' ? (
              <div className="preview-en" style={{fontSize: `${previewEnSize}px`}}>
                Today we&apos;ll learn how to set it up.
              </div>
            ) : null}
          </div>
        )}
      </section>

      <section className="popup-card">
        <div className="toggle-row">
          <span className="slider-label">Voice</span>
          <button
            type="button"
            role="switch"
            aria-checked={settings.voiceEnabled}
            aria-label="Voice"
            className={`toggle-btn is-secondary ${settings.voiceEnabled ? 'is-on' : ''}`}
            onClick={() => updatePartial({voiceEnabled: !settings.voiceEnabled})}
          >
            {settings.voiceEnabled ? 'On' : 'Muted'}
          </button>
        </div>

        <div className="field-group">
          <span className="field-label" id="subtitle-mode-label">
            Subtitle mode
          </span>
          <div className="segmented" role="group" aria-labelledby="subtitle-mode-label">
            {OVERLAY_MODES.map((m) => (
              <button
                key={m.value}
                type="button"
                aria-pressed={settings.overlayMode === m.value}
                className={`seg-btn ${settings.overlayMode === m.value ? 'is-active' : ''}`}
                onClick={() => updatePartial({overlayMode: m.value})}
              >
                {m.label}
              </button>
            ))}
          </div>
        </div>

        <div className="slider-list">
          <label className="slider-row">
            <span className="slider-label">Font size</span>
            <input
              type="range"
              min={14}
              max={32}
              value={settings.subtitleFontSizePx}
              onChange={(e) =>
                updatePartial({subtitleFontSizePx: Number(e.target.value)})
              }
            />
            <span className="slider-val">{settings.subtitleFontSizePx}px</span>
          </label>

          <label className="slider-row">
            <span className="slider-label">Background</span>
            <input
              type="range"
              min={0}
              max={100}
              value={settings.subtitleBgOpacity}
              onChange={(e) =>
                updatePartial({subtitleBgOpacity: Number(e.target.value)})
              }
            />
            <span className="slider-val">{settings.subtitleBgOpacity}%</span>
          </label>

          <label className="slider-row">
            <span className="slider-label">Bottom offset</span>
            <input
              type="range"
              min={16}
              max={160}
              value={settings.subtitleBottomOffsetPx}
              onChange={(e) =>
                updatePartial({subtitleBottomOffsetPx: Number(e.target.value)})
              }
            />
            <span className="slider-val">{settings.subtitleBottomOffsetPx}px</span>
          </label>
        </div>

        <div className="card-actions">
          <button
            type="button"
            className="link-btn"
            aria-expanded={showConnection}
            aria-controls="companion-settings"
            onClick={() => setShowConnection((v) => !v)}
          >
            {showConnection
              ? 'Hide companion'
              : `Companion · ${settings.companionPort}`}
            <svg
              className={`chevron ${showConnection ? 'is-open' : ''}`}
              width="12"
              height="12"
              viewBox="0 0 12 12"
              aria-hidden="true"
            >
              <path
                d="M3 4.5 6 7.5 9 4.5"
                fill="none"
                stroke="currentColor"
                strokeWidth="1.5"
                strokeLinecap="round"
                strokeLinejoin="round"
              />
            </svg>
          </button>
          <button type="button" className="link-btn" onClick={handleResetSubtitleStyle}>
            Reset style
          </button>
        </div>
      </section>

      {showConnection ? (
        <section className="popup-card" id="companion-settings">
          <div className="field-group">
            <label htmlFor="companion-port" className="field-label">
              Companion port (127.0.0.1)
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
              Start desktop app with <code>--serve</code> on port{' '}
              {settings.companionPort}
            </p>
          ) : null}
        </section>
      ) : null}
    </main>
  )
}
