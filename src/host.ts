/**
 * The library inside another app's window: that app shows this page in a frame
 * and has the navigation; books still open in windows of their own. The app
 * sets `host` on the frame before loading the page.
 */

import type { Window } from '@tauri-apps/api/window'

/** What the page needs of the window it is in. */
export type AppWindow = Pick<
  Window,
  'close' | 'isFullscreen' | 'listen' | 'onCloseRequested' | 'onFocusChanged' | 'setFullscreen' | 'setTitle'
>

/** A page the app's navigation offers. */
export interface LibraryPage {
  id: string
  label: string
}

/** The app around the library. */
export interface LibraryHost {
  /** The app's window. Its events reach only the window's top page, not a frame. */
  window: AppWindow
  /** The pages to offer, and the one that shows (`null` before the first). */
  pagesChanged(pages: LibraryPage[], shown: string | null): void
  /** The library shows its first page; from now on the app may choose another. */
  ready(library: HostedLibrary): void
}

/** The library, as the app around it drives it. */
export interface HostedLibrary {
  /** Shows a page, by its id from `pagesChanged`. */
  show(page: string): void
}

/** The frame the library is in. */
export interface LibraryFrame extends HTMLIFrameElement {
  host?: LibraryHost
}

/** The app around the library; `null` in Book Reader itself. */
export const host: LibraryHost | null = (window.frameElement as LibraryFrame | null)?.host ?? null

// Hides what belongs to the app around it (style.css): in the library, and
// partly in the books' windows, which the backend marks (windows.rs).
if (host) document.documentElement.classList.add('hosted')
if (host || 'inOtherApp' in window) document.documentElement.classList.add('in-other-app')
