/**
 * The app-owned settings and their defaults: this module is the only place
 * that assigns them, and settings.test.ts locks the key set.
 *
 * Appearance keys (theme, font, ...) default in reader-core's readAppearance
 * (spread in first); the backend stores settings opaquely (see store.rs),
 * so a new key here needs no Rust change — old installs read it fresh,
 * new code tolerates its absence.
 */
import { oneOf, readAppearance, type Flow } from 'reader-core'
import { HISTORY_LENGTHS, UI_FONTS, type PanelValues } from './settings-panel'
import { LAYOUTS, SORTS, STATUSES, type Layout, type Sort, type Status } from './library'

export interface Settings extends PanelValues {
  flow: Flow
  librarySort: Sort
  libraryStatus: Status
  /** Each page's covers / list choice: Books, Continue reading, and Series (both levels). */
  libraryLayout: Layout
  recentLayout: Layout
  seriesLayout: Layout
  /** The last choice in the "add to library" bar, offered first next time. */
  libraryAddMode: 'move' | 'copy'
}

export const FLOWS: readonly Flow[] = ['paginated', 'scrolled']

/** Debounce before state (positions, settings) is written. */
export const SAVE_DELAY_MS = 500

export function readSettings(stored: Record<string, unknown>): Settings {
  return {
    ...readAppearance(stored),
    flow: oneOf(stored.flow, FLOWS, 'paginated'),
    librarySort: oneOf(stored.librarySort, SORTS, 'author'),
    libraryStatus: oneOf(stored.libraryStatus, STATUSES, 'all'),
    libraryLayout: oneOf(stored.libraryLayout, LAYOUTS, 'covers'),
    recentLayout: oneOf(stored.recentLayout, LAYOUTS, 'covers'),
    seriesLayout: oneOf(stored.seriesLayout, LAYOUTS, 'covers'),
    libraryAddMode: oneOf(stored.libraryAddMode, ['move', 'copy'] as const, 'move'),
    savePositions: stored.savePositions !== false,
    offerLibrary: stored.offerLibrary !== false,
    libraryToTray: stored.libraryToTray === true,
    pureBlack: stored.pureBlack === true,
    volumeKeys: stored.volumeKeys === true,
    brightnessSwipe: stored.brightnessSwipe !== false,
    swipePanels: stored.swipePanels !== false,
    swipePages: stored.swipePages !== false,
  booksWifiOnly: stored.booksWifiOnly !== false,
    historyLength: HISTORY_LENGTHS.find(n => n === stored.historyLength) ?? 3,
    uiFont: oneOf(stored.uiFont, UI_FONTS, 'classic'),
    disabledModules: Array.isArray(stored.disabledModules)
      ? (stored.disabledModules as unknown[]).filter((m): m is string => typeof m === 'string')
      : [],
  }
}
