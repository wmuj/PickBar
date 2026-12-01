import React from 'react'
import ReactDOM from 'react-dom/client'
import './styles/global.css'
import { ToolbarView } from './views/ToolbarView'
import { ResultView } from './views/ResultView'
import { SettingsView } from './views/SettingsView'
import { CaptureView } from './views/CaptureView'

const params = new URLSearchParams(window.location.search)
const view = params.get('view') || 'settings'

function RootApp() {
  if (view === 'toolbar') return <ToolbarView />
  if (view === 'result') return <ResultView />
  if (view === 'capture') return <CaptureView />
  return <SettingsView />
}

ReactDOM.createRoot(document.getElementById('root')!).render(
  <React.StrictMode>
    <RootApp />
  </React.StrictMode>
)
