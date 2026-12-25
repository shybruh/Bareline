import { StrictMode } from "react"
import { createRoot } from "react-dom/client"

import "./index.css"
import { isTauri } from "@tauri-apps/api/core"
import App from "./App"
import { loadAudio } from "@/lib/audio"
import { loadPrefs } from "@/lib/prefs"

// Hide the webview's own right-click menu (Reload, Save as...) in the app.
if (isTauri()) {
  window.addEventListener("contextmenu", (e) => {
    if (!(e.target as HTMLElement).closest("input")) e.preventDefault()
  })
}

Promise.all([
  loadAudio().catch((e) => console.error("Audio backend did not start", e)),
  loadPrefs().catch((e) => console.error("Could not load settings", e)),
]).finally(() => {
  createRoot(document.getElementById("root")!).render(
    <StrictMode>
      <App />
    </StrictMode>
  )
})
