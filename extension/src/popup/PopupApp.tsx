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

  const handleToggleDubbing = () => {
    const next = !settings.dubbingEnabled
    setSettings((prev) => ({...prev, dubbingEnabled: next}))
    void saveSettings({dubbingEnabled: next})
  }

  const handleSelectMode = (mode: OverlayMode) => {
    setSettings((prev) => ({...prev, overlayMode: mode}))
    void saveSettings({overlayMode: mode})
  }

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

        <div className="field-group">
          <span className="label">Overlay Mode</span>
          <div className="segmented">
            {OVERLAY_MODES.map((m) => (
              <button
                key={m.value}
                type="button"
                className={`seg-btn ${settings.overlayMode === m.value ? 'is-active' : ''}`}
                onClick={() => handleSelectMode(m.value)}
              >
                {m.label}
              </button>
            ))}
          </div>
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
    </main>
  )
}
