import ReactDOM from 'react-dom/client'
import ContentApp from './ContentApp'
import './styles.css'

/**
 * Extension.js content_script entrypoint. The framework calls this on
 * injection and calls the returned function on HMR/teardown to clean up.
 */
export default function initial() {
  const rootDiv = document.createElement('div')
  rootDiv.setAttribute('data-video-dubber-root', 'true')
  rootDiv.style.cssText = 'all: initial !important'
  document.body.appendChild(rootDiv)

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

  return () => {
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
