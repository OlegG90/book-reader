import { addPluginListener, invoke } from '@tauri-apps/api/core'
import { onBackButtonPress } from '@tauri-apps/api/app'
import type { PanelValues } from './settings-panel'

/** True in the phone app (an Android WebView); false on the desktop. */
export const isAndroid = /Android/.test(navigator.userAgent)

// Hides what only the other platform does (`.desktop-only`, `.android-only` in style.css).
document.documentElement.classList.toggle('android', isAndroid)

/** A button's tooltip without the key at its end, such as "(B)", on the phone, which has no keyboard. */
export function keyHint(title: string): string {
  return isAndroid ? title.replace(/ \((Ctrl\+)?.\)$/, '') : title
}

/** What the delete-book confirmation says about the file. */
export function deleteFileNote(count = 1): string {
  if (count === 1) return isAndroid ? 'The file is deleted from the phone.' : 'The file goes to the Recycle Bin.'
  return isAndroid ? 'The files are deleted from the phone.' : 'The files go to the Recycle Bin.'
}

/** While a book is open: on a phone the screen stays on, the system bars hide, and the volume keys turn pages and a finger on the left side sets the brightness if those settings are on. Nothing to do on the desktop. */
export function setReading(on: boolean, { volumeKeys, brightnessSwipe }: Pick<PanelValues, 'volumeKeys' | 'brightnessSwipe'>): void {
  if (isAndroid) void invoke('set_reading', { on, volumeKeys, brightnessSwipe }).catch(console.error)
}

/** While a book is open on a phone: the navigation bar shows with the reading menu, and hides with it. Nothing to do on the desktop. */
export function setNavigationBar(shown: boolean): void {
  if (isAndroid) void invoke('set_navigation_bar', { shown }).catch(console.error)
}

/** Registers Android's Back button. Listening takes Back over from Android, which would otherwise leave the app on every press. Nothing to do on the desktop, which has no Back button. */
export function initBackButton(onBack: () => void): void {
  if (isAndroid) void onBackButtonPress(onBack).catch(console.error)
}

/** A book handed to the app from outside ("Open with", "Share" on a phone): opens it at startup and whenever another one arrives. On the desktop books arrive on the command line instead. */
export function initIncoming(open: () => void): void {
  if (!isAndroid) return
  open()
  void addPluginListener('system', 'incoming', open).catch(console.error)
}

/** Volume keys turn pages while a book is open (a phone setting). */
export function initVolumeKeys(onKey: (direction: 'next' | 'prev') => void): void {
  if (!isAndroid) return
  void addPluginListener<{ direction: 'next' | 'prev' }>('system', 'volumeKey', ({ direction }) => onKey(direction)).catch(console.error)
}

/** How long (ms) the brightness stays on the page after its last change. */
const BRIGHTNESS_SHOWN_MS = 800

/**
 * The page's side of the phone's brightness gesture, which Brightness.kt runs
 * and calls through `window.brightness`: `free` says whether a finger at
 * that point is on the book's page, and `label` shows the level for a moment
 * as it changes. (Not a plugin event: the phone needs an answer.)
 */
export function initBrightness(label: HTMLElement, free: (x: number, y: number) => boolean): void {
  if (!isAndroid) return
  let timer: number | undefined
  /** Shows the level in percent; null is the phone's own brightness. */
  const show = (percent: number | null) => {
    label.textContent = percent == null ? 'Brightness: as the phone' : `Brightness: ${percent}%`
    label.hidden = false
    clearTimeout(timer)
    timer = window.setTimeout(() => (label.hidden = true), BRIGHTNESS_SHOWN_MS)
  }
  Object.assign(window, { brightness: { free, show } })
}

/** Calls `arrived` when the phone says a Google sign-in answer came back on
the app's scheme; the answer itself waits in a stash (`google_take_answer`).
Nothing arrives on the desktop, where the login waits on a loopback address. */
export function initOauthAnswer(arrived: () => void): void {
  if (!isAndroid) return
  void addPluginListener('system', 'oauth', () => arrived()).catch(console.error)
}

/** Polls the phone's stashed OAuth answer until the browser comes back with it.
`take` reads the stash exactly once, `finish` completes the login. Stops after
the answer or after `misses` empty rounds; returns a function that stops it
sooner. The poll is the backup for an `oauth` event that never arrives; when
the event takes the answer first, the remaining rounds find nothing. */
export function pollOauthAnswer(
  take: () => Promise<string | null>,
  finish: (url: string) => Promise<void>,
  misses = 160,
  everyMs = 1500,
): () => void {
  let left = misses
  const timer = setInterval(() => {
    void take()
      .then(answer => {
        if (answer == null) {
          if (--left <= 0) clearInterval(timer)
          return
        }
        clearInterval(timer)
        void finish(answer)
      })
      .catch(() => {
        if (--left <= 0) clearInterval(timer)
      })
  }, everyMs)
  return () => clearInterval(timer)
}
