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

const OVERLAY_MODES: Array<{value: OverlayMode; label: string}> = [
  {value: 'bilingual', label: 'Bilingual'},
  {value: 'translated', label: 'VI Only'},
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
  const previewEnSize = Math.max(10, Math.round(settings.subtitleFontSizePx * 0.56))

  return (
    <main className="popup-root">
      <header className="popup-header">
        <div className="header-left">
          <h1 className="popup-title">Video Dubber</h1>
          <span className={`status-badge status-${conn.status}`}>
            {conn.status === 'connected'
              ? 'Connected'
              : conn.status === 'checking'
                ? 'Checking…'
                : 'Offline'}
          </span>
        </div>
        <button
          type="button"
          role="switch"
          aria-checked={settings.dubbingEnabled}
          className={`toggle-btn ${settings.dubbingEnabled ? 'is-on' : ''}`}
          onClick={() => updatePartial({dubbingEnabled: !settings.dubbingEnabled})}
        >
          {settings.dubbingEnabled ? 'On' : 'Paused'}
        </button>
      </header>

      {/* Live Subtitle Preview */}
      <section className="preview-stage" aria-label="Subtitle preview">
        <span className="preview-tag">
          Preview • {settings.subtitleFontSizePx}px • Bottom {settings.subtitleBottomOffsetPx}px
        </span>
        {settings.overlayMode !== 'hidden' ? (
          <div
            className="preview-box"
            style={{
              background: `rgba(0, 0, 0, ${settings.subtitleBgOpacity / 100})`
            }}
          >
            <div className="preview-vi" style={{fontSize: `${previewViSize}px`}}>
              Tôi đã dành hơn 1.000 giờ dùng Claude
            </div>
            {settings.overlayMode === 'bilingual' ? (
              <div className="preview-en" style={{fontSize: `${previewEnSize}px`}}>
                I&apos;ve spent over 1,000 hours inside Claude
              </div>
            ) : null}
          </div>
        ) : (
          <span className="preview-hidden">Subtitles hidden</span>
        )}
      </section>

      {/* Subtitle Mode & Sliders */}
      <section className="popup-card">
        <div className="slider-row">
          <span className="slider-label">Voice</span>
          <button
            type="button"
            role="switch"
            aria-checked={settings.voiceEnabled}
            className={`toggle-btn ${settings.voiceEnabled ? 'is-on' : ''}`}
            onClick={() => updatePartial({voiceEnabled: !settings.voiceEnabled})}
          >
            {settings.voiceEnabled ? 'On' : 'Muted'}
          </button>
        </div>
        <div className="segmented">
          {OVERLAY_MODES.map((m) => (
            <button
              key={m.value}
              type="button"
              className={`seg-btn ${settings.overlayMode === m.value ? 'is-active' : ''}`}
              onClick={() => updatePartial({overlayMode: m.value})}
            >
              {m.label}
            </button>
          ))}
        </div>

        <div className="slider-list">
          <label className="slider-row">
            <span className="slider-label">Font Size</span>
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
            <span className="slider-label">Bottom</span>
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
            onClick={() => setShowConnection((v) => !v)}
          >
            {showConnection ? 'Hide Companion ▴' : `Companion :${settings.companionPort} ▾`}
          </button>
          <button type="button" className="link-btn" onClick={handleResetSubtitleStyle}>
            Reset style
          </button>
        </div>
      </section>

      {showConnection || conn.status === 'offline' ? (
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
      ) : null}
    </main>
  )
}
