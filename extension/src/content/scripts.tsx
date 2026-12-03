import ReactDOM from 'react-dom/client'
import ContentApp from './ContentApp'
import {
  createOverlayRoot,
  ensureOverlayAttached,
  findOverlayHost,
  isOverlayAttached
} from './overlayRoot'
import './styles.css'

/**
 * Extension.js content_script entrypoint. The framework calls this on
 * injection and calls the returned function on HMR/teardown to clean up.
 */
export default function initial() {
  const rootDiv = createOverlayRoot()
  findOverlayHost().appendChild(rootDiv)

  const shadowRoot = rootDiv.attachShadow({mode: 'open'})

  const styleElement = document.createElement('style')
  shadowRoot.appendChild(styleElement)

  fetchCSS()
    .then((response) => {
      styleElement.textContent = response
    })
    .catch(() => undefined)

  const mountingPoint = ReactDOM.createRoot(shadowRoot)
  mountingPoint.render(<ContentApp />)

  // YouTube's SPA swaps the player element on navigation without re-running
  // content scripts; re-attach the overlay root when it gets orphaned.
  const reattachTimer = window.setInterval(() => {
    if (!isOverlayAttached(rootDiv)) {
      ensureOverlayAttached(rootDiv)
    }
  }, 1000)

  return () => {
    window.clearInterval(reattachTimer)
    mountingPoint.unmount()
    rootDiv.remove()
  }
}

async function fetchCSS() {
  const cssUrl = new URL('./styles.css', import.meta.url)
  const response = await fetch(cssUrl)
  if (!response.ok) {
    throw new Error(`Could not load ${cssUrl}: ${response.status}`)
  }
  return response.text()
}
