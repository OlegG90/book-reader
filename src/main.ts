import { invoke } from '@tauri-apps/api/core'
import { getCurrentWindow } from '@tauri-apps/api/window'
import {
  bookCss,
  el,
  isAppearanceKey,
  lineWidthPx,
  nextTheme,
  stepFontSize,
  suppressContextMenu,
  type BookStyle,
  type ResolvedTheme,
  type Zoom,
} from 'reader-core'
import 'reader-core/book-view.css'
// The interface fonts, bundled (offline-first): Latin and Cyrillic only.
import '@fontsource/cormorant-garamond/latin-600.css'
import '@fontsource/cormorant-garamond/cyrillic-600.css'
import '@fontsource/lora/latin-400.css'
import '@fontsource/lora/cyrillic-400.css'
import '@fontsource/lora/latin-600.css'
import '@fontsource/lora/cyrillic-600.css'
import { commandFor, type Command } from './keys'
import { createCatalogView } from './catalog-view'
import { setFormats } from './catalog'
import { createSeriesView } from './series-view'
import { shownZoom, stepZoomFactor } from './page-zoom'
import { closePopup, popupOpen, confirmDialog } from './book-menu'
import { icon } from './icons'
import { sidebarResizer } from './sidebar-resize'
import { createSourcesPanel } from './sources-panel'
import { CLOUD_PROVIDERS, cloudModuleId, createAppearancePanel, createSettingsPage, type CloudConnection, type ModuleInfo, type QuietDevice, type SettingsSection } from './settings-panel'
import { createRemovedView, type RemovedBook } from './removed-view'
import { initBackButton, initBrightness, initIncoming, initOauthAnswer, initVolumeKeys, isAndroid, keyHint, pollOauthAnswer, setNavigationBar, setReading } from './platform'
import { createToolsView, type Python } from './tools-view'
import { createReadingView, type AddMode, type Offer } from './reading-view'
import { createLibraryView, type View } from './library-view'
import { SYNC_EVERY_MS, SYNC_ON_CLOSE_MS } from './sync-manager'
import { readSettings, SAVE_DELAY_MS, type Settings } from './settings'
import { $ } from './dom'
import { MODULE } from './modules'
import { onSwipe } from './swipe'

/** The top bar shows when the mouse comes this close to the top edge. */
const TOP_EDGE_PX = 48
/** The bottom bar shows when the mouse comes this close to the bottom edge. */
const BOTTOM_EDGE_PX = 56

const appWindow = getCurrentWindow()
const topbar = $('topbar')

let settings: Settings = readSettings({})
// Loads alongside the first book; the backend already set the saved theme
// before the first paint (see theme_script in windows.rs).
const settingsReady = invoke<Record<string, unknown>>('get_settings')
  .catch(e => {
    console.error(e)
    return {}
  })
  .then(stored => {
    settings = readSettings(stored)
    applyTheme()
    showSettings()
    applyCapabilities()
    library.render()
  })
const library = createLibraryView({
  getSettings: () => settings,
  changeSettings,
  showError,
  showOpenError,
  showView,
  leaveSettings,
  closePanels,
  setTitle: title => void appWindow.setTitle(title).catch(console.error),
  setLibraryFolder: folder => settingsPage.setLibraryFolder(folder),
  hasBook: () => reading.book !== null,
  hasTools,
  getView: () => view,
  backInCatalogs: () => catalogView.back(),
  backInSeries: () => seriesView.back(),
  seriesShown: () => seriesView.show(),
})

const reading = createReadingView({
  getSettings: () => settings,
  settingsReady,
  currentBookStyle,
  showLibraryScreen: () => library.showScreen(true),
  showOpenError,
  showError,
  onKey,
  onPointer,
  toggleTopbar,
  scrimlessOpen: () => scrimlessOpen(),
  updateTopbarButtons,
  showOffer,
  hideOffer,
  clearErrors,
  closePanels,
  setTitle: title => void appWindow.setTitle(title).catch(console.error),
  embedSettings: embed => library.embedSettings(embed),
  endSelection: () => library.endSelection(),
  setChrome: shown => setChrome(shown),
})

void library.loadLibraryInfo()

// ---- Adding a book to the library ------------------------------------------

/**
 * Shows the bar: Move / Copy (the last used first) for a book outside the
 * library, or the way to the first-run folder choice when there is no library yet.
 */
function showOffer(offer: Offer) {
  $('offer-text').textContent =
    offer === 'add' ? 'This book is not in your library.' : 'Book Reader has no library folder yet.'
  $('offer-buttons').hidden = false
  $('offer-setup').hidden = offer !== 'setup'
  $('offer-buttons').querySelectorAll<HTMLElement>('.add').forEach(button => (button.hidden = offer !== 'add'))
  $('offer-never').hidden = true
  $('offer-more').hidden = offer !== 'add'
  $('offer-move').classList.toggle('primary', settings.libraryAddMode === 'move')
  $('offer-copy').classList.toggle('primary', settings.libraryAddMode === 'copy')
  $('offer').hidden = false
}

let offerTimer: number | undefined

function hideOffer() {
  clearTimeout(offerTimer)
  $('offer').hidden = true
}

async function addToLibrary(mode: AddMode) {
  changeSettings({ libraryAddMode: mode })
  $('offer-buttons').hidden = true
  try {
    const { path, existed, originalKept } = await invoke<{ path: string; existed: boolean; originalKept: boolean }>('add_to_library', { mode })
    $('offer-text').textContent = existed
      ? `Already in the library: ${path}`
      : originalKept
        ? `Copied to the library (the original couldn't be removed): ${path}`
        : `${mode === 'move' ? 'Moved' : 'Copied'} to the library: ${path}`
  } catch (e) {
    $('offer-text').textContent = `Couldn't add the book: ${e}`
  }
  offerTimer = window.setTimeout(hideOffer, 4000)
}

/** Contents and the flow need an open book; the rest of the topbar works without one. */
function updateTopbarButtons() {
  const withoutBook = !reading.book
  $('toc-button').toggleAttribute('disabled', withoutBook)
  $('flow-button').toggleAttribute('disabled', withoutBook)
  // --no-save keeps nothing, bookmarks included.
  $('bookmark-button').toggleAttribute('disabled', withoutBook || reading.noSave)
  updateFlowButton()
}


/**
 * Shows an error box: what failed (`title`), then why, or `unexplained` when
 * the error has no text. The bar over the book says the same while a book
 * hides the library's box.
 */
function showError(title: string, error: unknown, unexplained = 'No reason was given.') {
  const box = $('error')
  const heading = document.createElement('p')
  heading.textContent = title
  const detail = document.createElement('p')
  detail.className = 'muted'
  const message = error instanceof Error ? error.message : String(error)
  detail.textContent = message || unexplained
  box.replaceChildren(heading, detail)
  box.hidden = false
  $('notice-text').replaceChildren(heading.cloneNode(true), detail.cloneNode(true))
  $('notice').hidden = false
}

/** Takes the errors shown away as a book opens; a failing save stays said until saving works again. */
function clearErrors() {
  if ($('error').firstElementChild?.textContent !== WRITE_FAILURE) $('error').hidden = $('notice').hidden = true
}

const WRITE_FAILURE = "Can't save reading positions and settings"

/** Shows why the app's state can't be saved; once it can (`null`), takes that away again. */
function showWriteFailure(reason: string | null) {
  const box = $('error')
  if (reason) showError(WRITE_FAILURE, reason)
  else if (box.firstElementChild?.textContent === WRITE_FAILURE) box.hidden = $('notice').hidden = true
}

/** Shows why a book didn't open; without a reason, its file is called damaged or unsupported. */
function showOpenError(fileName: string | undefined, error: unknown) {
  showError(fileName ? `Can't open “${fileName}”` : "Can't open the book", error, 'The file is damaged or in an unsupported format')
}

/** A store's name as Settings › Sync shows it. */
const cloudLabel = (id: string) => CLOUD_PROVIDERS.find(p => p.id === id)?.label ?? id

// ---- Commands ---------------------------------------------------------------

const tocOpen = () => !$('toc').hidden
/** The settings page over the window (a book window, or the phone); the library window on a desktop has them in its content. */
const settingsOpen = () => !$('settings').hidden && !library.isSettingsEmbedded()
const appearanceOpen = () => !$('appearance').hidden
const aboutOpen = () => !$('about').hidden
const shortcutsOpen = () => !$('shortcuts').hidden
/** Panels that open without the scrim (the contents have one, so need no outside check). */
const scrimlessOpen = () => appearanceOpen() || aboutOpen() || shortcutsOpen()

/** Commands that still work while a side panel has the keyboard. */
const PANEL_COMMANDS: Command[] = ['toc', 'settings', 'escape', 'fullscreen', 'cycleTheme', 'fontBigger', 'fontSmaller']

/** Whether a panel should get the key instead of the reader. */
function panelHasKeyboard(e: KeyboardEvent, command: Command) {
  const target = e.target instanceof Element ? e.target : null
  // Letters pick options in a focused list; only Escape leaves it.
  if (target?.closest('select, input')) return command !== 'escape'
  // Keys pressed in the book (its iframes) still turn pages beside the settings.
  return !!target?.closest('#toc, #settings, #appearance, #about, #shortcuts') && !PANEL_COMMANDS.includes(command)
}

function onKey(e: KeyboardEvent) {
  const command = commandFor(e)
  if (!command || panelHasKeyboard(e, command)) return
  // A menu or question has the keyboard: Space presses its button instead of turning the page.
  if (popupOpen() && command !== 'escape') return
  // The organize preview is modal: only Escape gets past it.
  if (library.isOrganizeOpen() && command !== 'escape') return
  e.preventDefault()
  runCommand(command).catch(console.error)
}

async function runCommand(command: Command) {
  switch (command) {
    case 'escape':
      return handleEscape()
    case 'fullscreen':
      return appWindow.setFullscreen(!(await appWindow.isFullscreen()))
    case 'settings':
      // S / Ctrl+, and the Aa button: the appearance while reading, the settings in the library.
      if (reading.book) return appearanceOpen() ? closePanels() : openAppearance()
      // In the library: to the settings, and back to the page that was showing.
      if (library.isSettingsEmbedded()) return view?.startsWith('settings:') ? leaveSettings() : showView('settings:reading')
      return settingsOpen() ? closePanels() : openSettings()
    case 'cycleTheme':
      return changeSettings({ theme: nextTheme(settings.theme) })
    case 'fontBigger':
      return stepSize(1)
    case 'fontSmaller':
      return stepSize(-1)
    case 'open':
      return invoke('pick_book')
    case 'library':
      return invoke('show_library')
    case 'closeWindow':
      return appWindow.close()
  }
  const open = reading.book
  if (!open) return
  switch (command) {
    case 'left':
      return open.view.goLeft()
    case 'right':
      return open.view.goRight()
    case 'next':
      return open.view.next()
    case 'prev':
      return open.view.prev()
    case 'lineDown':
      return open.lineDown()
    case 'lineUp':
      return open.lineUp()
    case 'chapterStart':
      return open.goToChapterEdge('start')
    case 'chapterEnd':
      return open.goToChapterEdge('end')
    case 'toc':
      return tocOpen() ? closePanels() : openToc()
    case 'toggleFlow':
      return toggleFlow()
    case 'bookmark':
      return reading.toggleBookmark()
  }
}

/** The size keys: a bigger (1) or smaller (-1) font, or page in a fixed-layout book. */
function stepSize(direction: 1 | -1) {
  if (reading.book?.fixedLayout) return stepZoom(direction)
  return changeSettings({ fontSize: stepFontSize(settings.fontSize, direction) })
}

/** Makes the fixed-layout page a step bigger or smaller than it is on screen now; past the last step it stays, fitted too. */
function stepZoom(direction: 1 | -1) {
  if (!reading.book) return
  const shown = shownZoom(reading.book)
  const next = stepZoomFactor(shown, direction)
  if (next !== shown) setZoom(next)
}

/** Scales the fixed-layout page and shows the scale in Aa. */
function setZoom(zoom: Zoom) {
  reading.book?.setZoom(zoom)
  appearancePanel.show(settings, reading.book)
}

/** A panel is open over the page. */
const panelOpen = () => navOpen() || tocOpen() || library.isOrganizeOpen() || library.isDetailsOpen() || settingsOpen() || scrimlessOpen()

/** The point is on the book's page, not on the bars or anything else over it, and no menu, note or panel is open. */
function onBookPage(x: number, y: number) {
  const open = reading.book
  if (!open || open.footnoteOpen || panelOpen() || !$('more-menu').hidden) return false
  return $('stage').contains(document.elementFromPoint(x, y))
}

/** Closes the footnote, or else any open panel; false when there was none. */
function closeTopLayer() {
  if (closePopup()) return true
  const open = reading.book
  if (open?.footnoteOpen) open.hideFootnote()
  else if (panelOpen()) closePanels()
  else return false
  return true
}

async function handleEscape() {
  if (closeTopLayer() || library.stepBack()) return
  if (await appWindow.isFullscreen()) await appWindow.setFullscreen(false)
}
/**
 * Android's Back, one step at a time: a note or a panel closes first, then the
 * book returns to the library, and the library sends the app to the background.
 */
function handleBack() {
  if (closeTopLayer() || library.stepBack()) return
  // A book still loading counts as open: Back takes it back to the library, not out of the app.
  void invoke(reading.book || reading.opening ? 'show_library' : 'leave_app').catch(console.error)
}

function toggleFlow() {
  const open = reading.book
  // A fixed-layout book has no other flow to switch to.
  if (!open || open.fixedLayout) return
  const flow = (open.flow = open.flow === 'paginated' ? 'scrolled' : 'paginated')
  updateFlowButton()
  changeSettings({ flow })
}

function updateFlowButton() {
  const scrolled = reading.book?.flow === 'scrolled'
  const modeIcon = () => icon(scrolled ? 'scroll' : 'book-open')
  const mode = scrolled ? 'Scrolled' : 'Paginated'
  $('flow-button').replaceChildren(modeIcon())
  const fixed = reading.book?.fixedLayout ?? false
  $('flow-button').title = fixed ? `${mode} — fixed layout (page scale in Appearance)` : keyHint(`${mode} — switch to ${scrolled ? 'paginated' : 'scrolled'} (M)`)
  $('flow-button').setAttribute('aria-label', mode)
  appearancePanel.show(settings, reading.book)
  $('phone-flow').replaceChildren(modeIcon(), el('span', { textContent: mode }))
}

/** The drawer's tabs; the last one chosen stays for the session. */
type TocTab = 'contents' | 'bookmarks' | 'corrections'
let tocTab: TocTab = 'contents'

/** Shows one of the drawer's tabs. */
function showTocTab(tab: TocTab) {
  tocTab = tab
  $('toc-tree').hidden = tab !== 'contents'
  $('bookmarks').hidden = tab !== 'bookmarks'
  $('corrections').hidden = tab !== 'corrections'
  for (const each of ['contents', 'bookmarks', 'corrections']) $(`toc-tab-${each}`).setAttribute('aria-selected', String(tab === each))
}

function openToc() {
  closePanels()
  $('scrim').hidden = false
  $('toc').hidden = false
  showTocTab(tocTab)
  const current = $('toc-tree').querySelector<HTMLElement>('[aria-current]')
  ;(current ?? $('toc-tree').querySelector<HTMLElement>('[role="treeitem"]'))?.focus()
}

/** Info panels open without the scrim, like the settings. */
function openInfoPanel(id: 'about' | 'shortcuts') {
  closePanels()
  $(id).hidden = false
  $(id).querySelector<HTMLElement>('button')?.focus()
}

/** Settings open without the scrim, so changes show on the book right away. */
function openSettings(section?: SettingsSection) {
  if (library.isSettingsEmbedded()) return showView(`settings:${section ?? 'reading'}`)
  closePanels()
  $('settings').hidden = false
  void refreshFileTypesStatus()
  void refreshCloudStatus()
  refreshModules()
  if (section) settingsPage.showSection(section)
  $('settings').querySelector<HTMLElement>('button')?.focus()
}

/** Aa: opens without the scrim, so changes show on the book right away. */
function openAppearance() {
  closePanels()
  $('appearance').hidden = false
  $('settings-button').setAttribute('aria-expanded', 'true')
  $('appearance').querySelector<HTMLElement>('button[aria-pressed="true"], button')?.focus()
}

/** Closes every panel over the window: menus, drawers, dialogs and the scrim. */
function closePanels() {
  closeMoreMenu()
  $('scrim').hidden = true
  setNavOpen(false)
  $('organize').hidden = true
  $('toc').hidden = true
  $('book-details').hidden = true
  if (!library.isSettingsEmbedded()) $('settings').hidden = true
  $('appearance').hidden = true
  $('settings-button').setAttribute('aria-expanded', 'false')
  $('about').hidden = true
  $('shortcuts').hidden = true
}

// ---- Settings and appearance ------------------------------------------------

const systemDark = matchMedia('(prefers-color-scheme: dark)')
let fileTypesRegistered = false
/** The clouds with a login: every one of them syncs. */
let connectedClouds: string[] = []
/** The pane's items (the settings page reports its tabs to them as it is built). */
const navItems = [...document.querySelectorAll<HTMLElement>('[data-nav]')]
const settingsPage = createSettingsPage($('settings'), settings, changes => void changeSettings(changes), {
  clearHistory: () => {
    void invoke('clear_recent')
      .then(() => {
        if (!reading.book) void library.refreshRecent()
      })
      .catch(console.error)
  },
  toggleFileTypes: () => {
    const command = fileTypesRegistered ? 'unregister_file_types' : 'register_file_types'
    void invoke(command).then(refreshFileTypesStatus, console.error)
  },
  connectCloud: provider => {
    // A phone's answer comes back on the app's scheme: the `oauth`
    // event tells of it, and a Google connect polls the stash as a backup.
    // The desktop waits on a loopback address instead.
    const phoneGoogle = provider === 'google' && isAndroid
    if (phoneGoogle) {
      stopOauthPoll?.()
      stopOauthPoll = pollOauthAnswer(takeOauthAnswer, finishOauthAnswer)
    }
    const command = phoneGoogle ? 'google_connect_android' : provider === 'folder' ? 'folder_connect' : 'cloud_connect'
    void invoke(command, phoneGoogle || provider === 'folder' ? {} : { id: provider }).then(
      () => {
        void refreshCloudStatus()
        void sourcesPanel.refresh()
      },
      e => {
        // Only Google's own failure ends its phone poll.
        if (phoneGoogle) {
          stopOauthPoll?.()
          stopOauthPoll = null
        }
        showError(provider === 'folder' ? "Can't use that sync folder" : `Can't connect ${cloudLabel(provider)}`, e)
        void refreshCloudStatus()
      },
    )
  },
  disconnectCloud: provider => {
    if (provider === 'google') {
      stopOauthPoll?.()
      stopOauthPoll = null
    }
    void invoke('cloud_disconnect', { id: provider }).then(
      () => {
        void refreshCloudStatus()
        void sourcesPanel.refresh()
      },
      e => showError(`Can't disconnect ${cloudLabel(provider)}`, e),
    )
  },
  connectWebdav: setup =>
    invoke('webdav_connect', { ...setup }).then(() => {
      void refreshCloudStatus()
      void sourcesPanel.refresh()
    }),
  changeLibrary: () => void library.chooseLibrary(true),
  toggleModule: (id, off) => void toggleModule(id, off),
  openRepository: () => void invoke('open_repository').catch(console.error),
  checkForUpdate: () => invoke('check_for_update'),
  openLatestRelease: () => void invoke('open_latest_release').catch(console.error),
  organizeLibrary: () => void library.organize(),
  checkDevices: () => void checkDevices(),
  forgetDevices: devices => {
    const n = devices.length
    const named = devices.map(d => `${d.name ?? 'A device without a name'} (last wrote on ${new Date(d.last).toLocaleDateString()})`)
    void confirmDialog({
      title: `Forget ${n === 1 ? 'the device' : `${n} devices`}?`,
      text: `${named.join('; ')}. Their files leave the clouds; positions, corrections, books and catalogs that only they held are kept by this device. A device that comes back later syncs again as before.`,
      confirm: 'Forget',
    }).then(ok => {
      if (ok) void invoke('sync_forget_devices', { ids: devices.map(d => d.id) }).catch(e => showError(n === 1 ? "Can't forget the device" : "Can't forget all the devices", e)).then(checkDevices)
    })
  },
  // The library's settings are pages of its navigation, which follows the move.
  openSection: section => (library.isSettingsEmbedded() ? showView(`settings:${section}`) : settingsPage.showSection(section)),
  sectionShown: (section, visible) => setNavVisible(`settings:${section}`, visible),
  close: closePanels,
})
const removedView = createRemovedView($('removed-view'), {
  removeFromClouds: fingerprints => {
    const n = fingerprints.length
    void confirmDialog({
      title: `Remove ${n === 1 ? 'the book' : `${n} books`} from the clouds?`,
      text: 'They leave every cloud, and every other device moves them out of its library (to the Recycle Bin on Windows). Reading positions and bookmarks are kept.',
      confirm: 'Remove',
    }).then(ok => {
      if (ok) void changeRemoved('sync_remove_from_clouds', fingerprints)
    })
  },
  restore: fingerprints => void changeRemoved('sync_restore_books', fingerprints),
})

const toolsView = createToolsView($('tools-view'), {
  pickPython: () =>
    void invoke<Python | null>('pick_python').then(
      python => python && showPython(python),
      e => showError("Can't use that program", e),
    ),
})

/** Whether the tools for book files are here (the desktop) and turned on. */
function hasTools() {
  return !isAndroid && !settings.disabledModules.includes(MODULE.tools)
}

/** How many times the Tools page was told of a Python: a search that ends after a later answer is out of date. */
let pythonAnswers = 0

/** Shows on the Tools page which Python the tools run with. */
function showPython(python: Python | null) {
  pythonAnswers++
  toolsView.show(python)
}

/** Looks for the Python the tools run with, for the Tools page. */
function refreshTools() {
  const answers = pythonAnswers
  void invoke<Python | null>('tools_python').then(
    python => answers === pythonAnswers && showPython(python),
    e => showError("Can't look for Python", e),
  )
}

/** Runs a Removed command on its books, then shows the list as it now stands. */
function changeRemoved(command: 'sync_remove_from_clouds' | 'sync_restore_books', fingerprints: string[]) {
  const failed = command === 'sync_remove_from_clouds' ? "Can't remove the books from the clouds" : "Can't bring the books back"
  return invoke(command, { fingerprints }).then(refreshCloudStatus, e => showError(failed, e))
}
/** Whether a cloud is connected and its module on: books then sync, and Removed shows. */
const cloudReady = () => connectedClouds.some(id => !settings.disabledModules.includes(cloudModuleId(id)))
const appearancePanel = createAppearancePanel($('appearance'), settings, changes => void changeSettings(changes), {
  flow: flow => changeSettings({ flow }),
  zoom: { fit: setZoom, step: stepZoom },
  allSettings: () => openSettings('reading'),
})
// The catalogs (OPDS servers), the key list and the version have their own sections in the settings.
const sourcesPanel = createSourcesPanel(settingsPage.catalogs, {
  syncOff: () => settings.disabledModules.includes(MODULE.progressSync),
  cloudReady,
  onSources: sources => settingsPage.setSyncSources(sources.filter(s => s.sync).map(s => s.name)),
})
settingsPage.shortcuts.append($('shortcuts').querySelector('dl')!.cloneNode(true))
const settingsVersion = el('span')
settingsPage.about.append(
  el('p', {}, 'Book Reader ', settingsVersion),
  el('p', { className: 'muted', textContent: 'A compact reader for EPUB, FB2 and PDF books.' }),
)

/** Refreshes both: the settings page and Aa (with the open book's mode). */
function showSettings() {
  settingsPage.show(settings)
  appearancePanel.show(settings, reading.book)
}
const seriesView = createSeriesView({
  library: () => library.getBooks(),
  bookCard: book => library.bookCard(book),
  cover: (title, key, fraction) => library.coverWithProgress(title, key, fraction),
  scrollTop: () => (libraryScroller().scrollTop = 0),
})
const catalogView = createCatalogView({ library: () => library.getBooks(), openSettings: () => openSettings('catalogs') })

// ---- The library's navigation (the desktop's pane, the phone's drawer) ----------

/** Unset until the library first shows: then the history if there is one, else the books. */
let view: View | null = null
for (const button of document.querySelectorAll<HTMLElement>('button[title]')) button.title = keyHint(button.title)
/** The pane's group headings (Library, Settings). */
const navHeads = [...document.querySelectorAll<HTMLElement>('#sidebar .section-head')]
/** The last page that isn't a settings section, to go back to from the settings. */
let lastPage: View = 'books'
/** How far down each page was when the reader left it. */
const pagePlaces = new Map<View, number>()
/** The disabled modules the capabilities UI was last drawn for. */
let lastCapabilities = ''

/** What scrolls the library's pages: on the phone the whole screen, under its header. */
const libraryScroller = () => $(isAndroid ? 'start' : 'start-main')

/** Leaves the settings for the page they were opened from; for home, when that page was turned off in them. */
function leaveSettings() {
  const hidden = navItems.find(item => item.dataset.nav === lastPage)?.hidden
  showView(hidden ? library.homeView() : lastPage)
}

/** Shows `to` in the library window's content, where the reader left it, and marks it in the pane. */
function showView(to: View) {
  const was = view
  if (was && to !== was) pagePlaces.set(was, libraryScroller().scrollTop)
  const wasSettings = !!was?.startsWith('settings:')
  view = to
  // Books chosen on one page aren't carried to another.
  if (to !== was) library.endSelection()
  if (!to.startsWith('settings:')) lastPage = to
  const settingsView = to.startsWith('settings:')
  $('setup').hidden = library.isReady() || settingsView
  $('library').hidden = !library.isReady() || settingsView
  if (library.isSettingsEmbedded()) $('settings').hidden = !settingsView
  if (settingsView) {
    if (!wasSettings) {
      refreshModules()
      void refreshFileTypesStatus()
      void refreshCloudStatus()
    }
    settingsPage.showSection(to.slice('settings:'.length) as SettingsSection)
  } else if (library.isReady()) {
    showTab(to === 'catalogs' || to === 'series' || to === 'removed' || to === 'tools' ? to : 'books')
    // The history and the books are separate pages.
    $('books-view').dataset.show = to === 'recent' ? 'recent' : 'all'
    if (to === 'removed' && was !== 'removed') void refreshCloudStatus()
  }
  const current = navItems.find(item => item.dataset.nav === to)
  for (const item of navItems) item.setAttribute('aria-current', String(item === current))
  // The group holding the page opens, so the pane shows where the reader is.
  const group = current?.closest<HTMLElement>('.section')
  const head = navHeads.find(h => h.getAttribute('aria-controls') === group?.id)
  if (head) foldNav(head, false)
  const name = current?.textContent ?? ''
  $('view-title').textContent = settingsView ? `Settings › ${name}` : name
  // The pages share one scroller, so each gets its own place back.
  if (to !== was) libraryScroller().scrollTop = pagePlaces.get(to) ?? 0
}

/** Folds a group in the pane (Library, Settings) away (`true`) or open. */
function foldNav(head: HTMLElement, fold: boolean) {
  $(head.getAttribute('aria-controls')!).hidden = fold
  head.setAttribute('aria-expanded', String(!fold))
}

/** Whether the phone's navigation drawer is open. */
const navOpen = () => $('start').classList.contains('nav-open')

/** Opens the phone's navigation drawer over the library, with the scrim behind it. */
function openNav() {
  closePopup()
  closePanels()
  $('scrim').hidden = false
  setNavOpen(true)
}

/** Slides the phone's drawer in or out, and says so on its button. */
function setNavOpen(open: boolean) {
  $('start').classList.toggle('nav-open', open)
  $('nav-button').setAttribute('aria-expanded', String(open))
}

/** The library's parts: the books on disk, their series, the books removed here, the catalogs to get more from, and the tools. */
function showTab(tab: 'books' | 'series' | 'removed' | 'catalogs' | 'tools') {
  $('books-view').hidden = tab !== 'books'
  $('series-view').hidden = tab !== 'series'
  $('removed-view').hidden = tab !== 'removed'
  $('catalog-view').hidden = tab !== 'catalogs'
  $('tools-view').hidden = tab !== 'tools'
  if (tab === 'catalogs') void catalogView.show()
  if (tab === 'series') seriesView.show()
  if (tab === 'tools') refreshTools()
}

const resolvedTheme = (): ResolvedTheme =>
  settings.theme === 'system' ? (systemDark.matches ? 'dark' : 'light') : settings.theme

/** Sets the app theme (style.css defines the colours per data-theme, and data-pure-black for a black dark page). */
function applyTheme() {
  document.documentElement.dataset.theme = resolvedTheme()
  document.documentElement.toggleAttribute('data-pure-black', settings.pureBlack)
  // The interface font: the bundled pair by default (style.css), or one font everywhere.
  const root = document.documentElement.style
  if (settings.uiFont === 'classic') {
    root.removeProperty('--font-body')
    root.removeProperty('--font-heading')
  } else {
    const stack = settings.uiFont === 'system' ? 'system-ui, sans-serif' : `'${settings.uiFont}', system-ui, sans-serif`
    root.setProperty('--font-body', stack)
    root.setProperty('--font-heading', stack)
  }
}

/** The book is drawn with the app theme's colours, so the two always match. */
function currentBookStyle(): BookStyle {
  const root = getComputedStyle(document.documentElement)
  const colors = {
    theme: resolvedTheme(),
    text: root.getPropertyValue('--fg').trim(),
    link: root.getPropertyValue('--link').trim(),
  }
  return { css: bookCss(settings, colors), lineWidth: lineWidthPx(settings) }
}

function restyle() {
  applyTheme()
  reading.book?.setStyle(currentBookStyle())
}

let pendingSettings: Partial<Settings> = {}
let settingsTimer: number | undefined

/** Applies settings in this window: the book's look and mode, and the panel. */
function applySettings(changes: Partial<Settings>) {
  settings = { ...settings, ...changes }
  if ('pureBlack' in changes || Object.keys(changes).some(isAppearanceKey)) restyle()
  showSettings()
  const open = reading.book
  if (open && open.flow !== settings.flow) {
    open.flow = settings.flow
    updateFlowButton()
  }
  if ('volumeKeys' in changes || 'brightnessSwipe' in changes) setReading(!!open, settings)
  if ('swipePages' in changes) open?.setSwipe(settings.swipePages)
  if (changes.savePositions) reading.rememberPlace()
  if ('historyLength' in changes && !open) void library.refreshRecent()
  if ('uiFont' in changes) applyTheme()
  applyCapabilities()
}

/** Applies changes made in this window, and saves them after a pause. */
function changeSettings(changes: Partial<Settings>) {
  applySettings(changes)
  pendingSettings = { ...pendingSettings, ...changes }
  clearTimeout(settingsTimer)
  settingsTimer = window.setTimeout(flushSettings, SAVE_DELAY_MS)
}

async function flushSettings() {
  clearTimeout(settingsTimer)
  const changes = pendingSettings
  pendingSettings = {}
  if (Object.keys(changes).length) await invoke('update_settings', { changes }).catch(console.error)
}

/** Reloads the Modules section from the backend (switches and their reasons). */
function refreshModules() {
  void invoke<ModuleInfo[]>('list_modules').then(
    modules => {
      settingsPage.setModules(modules)
      setFormats(modules)
      applyCapabilities()
    },
    console.error,
  )
}

/** Hides what disabled capability modules take away (catalogs UI, sync UI). */
function applyCapabilities() {
  const off = new Set(settings.disabledModules)
  const catalogs = !off.has(MODULE.catalogs)
  setNavVisible('catalogs', catalogs)
  settingsPage.setSectionVisible('catalogs', catalogs)
  settingsPage.setOrganizeVisible(!off.has(MODULE.organize))
  settingsPage.setFileTypesVisible(!isAndroid && !off.has(MODULE.fileTypes))
  // The desktop counts every network as unmetered, so the Wi-Fi rule means nothing there.
  settingsPage.setOnPhone(isAndroid)
  settingsPage.setUpdatesVisible(!off.has(MODULE.updateCheck))
  setNavVisible('tools', hasTools())
  showRemovedItem()
  if ((!catalogs && view === 'catalogs') || (!hasTools() && view === 'tools')) showView('books')
  const key = [...off].sort().join(',')
  if (key !== lastCapabilities) {
    lastCapabilities = key
    // The books' menus offer the tools.
    library.render()
    void sourcesPanel.refresh()
  }
}

/** Turns a layer-1 module off or back on, then refreshes its row. */
async function toggleModule(id: string, off: boolean) {
  const disabledModules = off ? [...new Set([...settings.disabledModules, id])] : settings.disabledModules.filter(m => m !== id)
  try {
    await invoke('update_settings', { changes: { disabledModules } })
  } catch (e) {
    showError(`Can't turn ${off ? 'off' : 'on'} the module`, e)
    refreshModules()
    return
  }
  changeSettings({ disabledModules })
  refreshModules()
}

/** Shows whether the app is registered for its book file types. */
async function refreshFileTypesStatus() {
  const registered = await invoke<boolean>('file_types_registered').catch(e => {
    console.error(e)
    return false
  })
  fileTypesRegistered = registered
  settingsPage.setFileTypesRegistered(registered)
}

/** Shows every cloud's connection, and its last sync failure, if any. */
async function refreshCloudStatus() {
  const clouds = await invoke<CloudConnection[]>('cloud_connections').catch((e): CloudConnection[] => {
    console.error(e)
    return []
  })
  connectedClouds = clouds.filter(c => c.connected).map(c => c.id)
  settingsPage.setClouds(clouds)
  showRemovedItem()
  // Asks the clouds, so only with one connected, and only for the page that shows the list.
  if (view !== 'removed') return
  const removed = connectedClouds.length
    ? await invoke<RemovedBook[]>('sync_removed_books').catch((e): RemovedBook[] => {
        console.error(e)
        return []
      })
    : []
  removedView.show(removed)
}

/** Asks the clouds which other devices wrote nothing for 180 days, for Settings › Sync. */
async function checkDevices() {
  if (!cloudReady()) return
  const quiet = await invoke<QuietDevice[]>('sync_quiet_devices').catch(e => {
    console.error(e)
    return null
  })
  settingsPage.setQuietDevices(quiet)
}

/** Removed is in the pane only while a cloud syncs; leaving it shows the books. */
function showRemovedItem() {
  const shown = cloudReady()
  setNavVisible('removed', shown)
  if (!shown && view === 'removed') showView('books')
}

/** Shows or hides a page's item in the pane. */
function setNavVisible(nav: View, visible: boolean) {
  for (const item of navItems) if (item.dataset.nav === nav) item.hidden = !visible
}

// ---- Edge controls ----------------------------------------------------------

let hideChromeTimer: number | undefined
const bottombar = $('bottombar')

/**
 * The reading chrome: the top bar and the bottom bar come and go together,
 * and over a book the phone's navigation bar with them.
 */
function setChrome(shown: boolean) {
  clearTimeout(hideChromeTimer)
  hideChromeTimer = undefined
  if (reading.book && shown !== topbar.classList.contains('shown')) setNavigationBar(shown)
  topbar.classList.toggle('shown', shown)
  bottombar.classList.toggle('shown', shown)
  if (!shown) closeMoreMenu()
}

/** A tap in the middle of the page (touch screens) shows or hides the chrome. */
function toggleTopbar() {
  setChrome(!topbar.classList.contains('shown'))
}

/** The mouse near the top or bottom edge shows the chrome; elsewhere it fades after a moment. */
function onPointer(y: number) {
  // Near the top, or (reading) the bottom: show the bars, unless they already are.
  if (y < TOP_EDGE_PX || (reading.book && y > innerHeight - BOTTOM_EDGE_PX)) {
    if (!topbar.classList.contains('shown') || hideChromeTimer) setChrome(true)
    return
  }
  // Kept while the mouse is on them, a menu or a panel opened from them is open, or the knob is held.
  const inUse =
    topbar.matches(':hover') || bottombar.matches(':hover') || !$('more-menu').hidden || appearanceOpen() || tocOpen() || trackDrag
  if (!topbar.classList.contains('shown') || inUse) return
  clearTimeout(hideChromeTimer)
  hideChromeTimer = window.setTimeout(() => setChrome(false), 600)
}

// ---- The "more" menu ----------------------------------------------------------

function toggleMoreMenu() {
  const open = $('more-menu').hidden
  closePanels()
  $('more-menu').hidden = !open
  $('more-button').setAttribute('aria-expanded', String(open))
  if (open) $('more-menu').querySelector<HTMLElement>('button:not([hidden])')?.focus()
}

function closeMoreMenu() {
  $('more-menu').hidden = true
  $('more-button').setAttribute('aria-expanded', 'false')
}

// ---- The progress track ---------------------------------------------------------

/** Dragging the knob: the book goes there when the finger or mouse lets go. */
let trackDrag = false

function trackFraction(e: PointerEvent) {
  const rect = $('progress-track').getBoundingClientRect()
  if (!rect.width) return 0
  return Math.min(1, Math.max(0, (e.clientX - rect.left) / rect.width))
}

// ---- Wiring -----------------------------------------------------------------

document.addEventListener('keydown', onKey)
// Mouse only: on a touch screen the menu comes and goes with a tap in the page's middle.
document.addEventListener('pointermove', e => e.pointerType === 'mouse' && onPointer(e.clientY))
$('scrim').addEventListener('click', closePanels)

// The book shows through, so the panels open without the scrim;
// a press anywhere outside still closes them.
// Bubble phase, so the book sees the press first and can swallow its click.
document.addEventListener('pointerdown', e => {
  if (!scrimlessOpen()) return
  const target = e.target instanceof Element ? e.target : null
  if (target?.closest('#settings, #appearance, #settings-button, #about, #about-button, #shortcuts, #shortcuts-button, #more-menu, #phone-actions')) return
  closePanels()
})
// The "more" menu closes on any press outside it (and its buttons).
document.addEventListener('pointerdown', e => {
  const target = e.target instanceof Element ? e.target : null
  if ($('more-menu').hidden || target?.closest('#more-menu, #more-button, [data-command="more"]')) return
  closeMoreMenu()
})
suppressContextMenu()
$('toc-button').addEventListener('click', () => runCommand('toc'))
$('library-button').addEventListener('click', () => runCommand('library'))
$('setup-default').addEventListener('click', () => void library.chooseLibrary(false))
$('setup-pick').addEventListener('click', () => void library.chooseLibrary(true))
$('library-search').addEventListener('input', () => library.render())
const libraryVisible = () => !reading.book && !$('library').hidden
/** Alt-tabbing back rescans at most this often. */
const FOCUS_RESCAN_MS = 15_000
/** How often the phone looks for new books while the library shows. */
const PHONE_RESCAN_MS = 30_000
let lastFocusRescan = 0
/** The app came back: what another device read or changed meanwhile shows too (the clouds are read at most once a minute). */
const wakeSync = () => void invoke('sync_wake').catch(console.error)
// Books may have been added, or read in another window, meanwhile.
appWindow.onFocusChanged(({ payload: focused }) => {
  if (focused) wakeSync()
  if (!focused || !libraryVisible() || Date.now() - lastFocusRescan < FOCUS_RESCAN_MS) return
  lastFocusRescan = Date.now()
  void library.refreshScreen(true)
})
// Books were added or renamed (by this or another window).
appWindow.listen('library-updated', () => {
  if (libraryVisible()) void library.refreshScreen(true)
})
$('offer-move').addEventListener('click', () => void addToLibrary('move'))
$('offer-copy').addEventListener('click', () => void addToLibrary('copy'))
$('offer-later').addEventListener('click', hideOffer)
$('notice-close').addEventListener('click', () => ($('notice').hidden = true))
$('offer-more').addEventListener('click', () => {
  $('offer-more').hidden = true
  $('offer-never').hidden = false
  $('offer-never').focus()
})
$('toc-tab-contents').addEventListener('click', () => showTocTab('contents'))
$('toc-tab-bookmarks').addEventListener('click', () => showTocTab('bookmarks'))
$('toc-tab-corrections').addEventListener('click', () => showTocTab('corrections'))
$('offer-setup').addEventListener('click', () => {
  hideOffer()
  void runCommand('library')
})
$('offer-never').addEventListener('click', () => {
  hideOffer()
  void invoke('decline_library', { fingerprint: reading.fingerprint }).catch(console.error)
})
$('organize-apply').addEventListener('click', () => void library.applyOrganize())
$('sync-jump').addEventListener('click', () => void reading.sync.jump())
$('sync-stay').addEventListener('click', () => reading.sync.hide())
setInterval(() => void reading.sync.push(), SYNC_EVERY_MS)
// Going to the background (minimising, switching apps on the phone) hands the
// position to the sync engine; coming back has the engine look at what it owes.
document.addEventListener('visibilitychange', () => {
  if (document.hidden) return void reading.sync.push()
  wakeSync()
  // The phone can't watch its library folder: books copied in meanwhile show up now.
  if (isAndroid && libraryVisible()) void library.refreshScreen(true)
})
// ...and every so often while the library shows (Windows watches the folder instead).
if (isAndroid) setInterval(() => !document.hidden && libraryVisible() && void library.refreshScreen(true), PHONE_RESCAN_MS)
$('organize-cancel').addEventListener('click', closePanels)
// The library window's pane: its items, its groups folding out, its width (desktop).
for (const item of navItems) {
  item.addEventListener('click', () => {
    showView(item.dataset.nav as View)
    if (navOpen()) closePanels()
  })
}
for (const head of navHeads) head.addEventListener('click', () => foldNav(head, head.getAttribute('aria-expanded') === 'true'))
// The phone: the pane is a drawer, opened by its button or a swipe to the right.
$('nav-button').addEventListener('click', openNav)
// An open drawer always closes with a swipe; it opens with one when the setting says so (and there is a library).
const swipeOn = () =>
  isAndroid && !reading.book && !library.isOrganizeOpen() && !library.isDetailsOpen() && (navOpen() || (settings.swipePanels && library.isReady()))
// The drawer and the scrim lie outside the library's content, so the listener is the page's.
onSwipe(document.body, swipeOn, direction => {
  if (direction === 'prev') openNav()
  else if (navOpen()) closePanels()
})
sidebarResizer($('start'), $('sidebar-resizer'))
appWindow.listen('catalogs-changed', () => {
  void sourcesPanel.refresh()
  if (!$('catalog-view').hidden) void catalogView.show()
})
appWindow.listen('library-changed', () => {
  library.clearBooks()
  if (!reading.book) void library.showScreen()
  else void library.loadLibraryInfo()
})
$('settings-button').addEventListener('click', () => runCommand('settings'))
$('shortcuts-button').addEventListener('click', () => (shortcutsOpen() ? closePanels() : openInfoPanel('shortcuts')))
$('about-button').addEventListener('click', () => (aboutOpen() ? closePanels() : openInfoPanel('about')))
$('open-button').addEventListener('click', () => runCommand('open'))
$('flow-button').addEventListener('click', () => runCommand('toggleFlow'))
$('bookmark-button').addEventListener('click', () => runCommand('bookmark'))
$('fullscreen-button').addEventListener('click', () => runCommand('fullscreen'))
$('more-button').addEventListener('click', toggleMoreMenu)
$('book-details-button').addEventListener('click', () => {
  if (reading.book) library.showBookDetails(reading.fingerprint, $('topbar-book').textContent || 'Book')
})
// A chosen item closes the menu (its own handler above does the work).
$('more-menu').addEventListener('click', e => {
  if ((e.target as Element).closest('button')) closeMoreMenu()
})
// The phone's bottom bar: the same commands as the top bar's buttons.
for (const button of document.querySelectorAll<HTMLButtonElement>('#phone-actions [data-command]')) {
  const command = button.dataset.command
  button.addEventListener('click', () => (command === 'more' ? toggleMoreMenu() : void runCommand(command as Command)))
}
$('progress-track').addEventListener('pointerdown', e => {
  if (!reading.book || e.button !== 0) return
  trackDrag = true
  $('progress-track').setPointerCapture(e.pointerId)
  reading.showTrackAt(trackFraction(e))
})
$('progress-track').addEventListener('pointermove', e => trackDrag && reading.showTrackAt(trackFraction(e)))
$('progress-track').addEventListener('pointerup', e => {
  if (!trackDrag) return
  trackDrag = false
  reading.book?.view.goToFraction(trackFraction(e)).catch(console.error)
})
// Cancelled (the system took the touch): the knob goes back to where the book is.
$('progress-track').addEventListener('pointercancel', () => {
  trackDrag = false
  reading.showTrackAt(reading.book?.view.lastLocation?.fraction ?? 0)
})

appWindow.listen('book-changed', () => reading.open())
initBackButton(handleBack)
// A book handed over by "Open with" or "Share", at startup or later.
initIncoming(() => void invoke('open_incoming').catch(e => showOpenError(undefined, e)))
initVolumeKeys(direction => {
  if (reading.book) void runCommand(direction)
})
initBrightness($('brightness-level'), onBookPage)
// A Google sign-in answer back from the phone's browser, or one stashed
// while the app started: finish the login (draining takes it exactly once).
async function takeOauthAnswer(): Promise<string | null> {
  const answer = await invoke<string | null>('google_take_answer').catch(e => {
    console.error(e)
    return null
  })
  return answer
}

async function finishOauthAnswer(answer: string): Promise<void> {
  try {
    await invoke('google_finish', { answer })
    void refreshCloudStatus()
    void sourcesPanel.refresh()
  } catch (e) {
    showError(`Can't connect ${cloudLabel('google')}`, e)
    void refreshCloudStatus()
  }
}

async function drainOauthAnswer(): Promise<void> {
  const answer = await takeOauthAnswer()
  if (!answer) return
  await finishOauthAnswer(answer)
}

/** Stops the poll started by the last phone Google connect, if any. */
let stopOauthPoll: (() => void) | null = null
initOauthAnswer(() => void drainOauthAnswer())
void drainOauthAnswer()
// The sync engine's startup pull brought newer positions: Continue reading
// shows the fresh percent, and opening such a book goes straight to it. The
// pull may have finished before this window listened, so it asks too.
void appWindow.listen('sync-positions-updated', () => void library.refreshScreen(true)).then(() =>
  invoke<boolean>('sync_pulled').then(pulled => {
    if (pulled) void library.refreshScreen(true)
  }),
)
// Another window or device changed corrections: the open book and the library show them.
appWindow.listen('corrections-changed', () => {
  void reading.refreshCorrections()
  // The books' menus offer to write them in.
  if (libraryVisible()) void library.refreshScreen(true)
})
// Books downloaded from a cloud have landed in the library.
appWindow.listen('sync-books-arrived', () => void library.refreshScreen(true))
// The app's state file can't be written (a full disk, a read-only folder), or
// can again: said when it turns. It may have failed before this window
// listened, so it asks too.
void appWindow.listen<string | null>('state-write-changed', ({ payload }) => showWriteFailure(payload)).then(() =>
  invoke<string | null>('state_write_failure').then(reason => {
    if (reason) showWriteFailure(reason)
  }),
)
// The engine learned where books are (an upload, a reconcile): the cards' cloud marks follow.
appWindow.listen('sync-states-changed', () => {
  library.refreshCloudMarks()
  // The clouds' books as the engine last learned them.
  if (view === 'removed') void refreshCloudStatus()
})
// Another window changed a setting: apply it here too (it is already saved).
appWindow.listen<Record<string, unknown>>('settings-changed', ({ payload }) => {
  const valid = readSettings({ ...settings, ...payload })
  applySettings(Object.fromEntries(Object.keys(payload).map(k => [k, valid[k as keyof Settings]])))
  // How the library shows: this window's own choices redraw it as they are made.
  if (['libraryStatus', 'librarySort', 'libraryLayout', 'recentLayout', 'seriesLayout'].some(k => k in payload) && !reading.book) library.render()
})
// reading.flush never throws, so a failed save cannot keep the window open.
appWindow.onCloseRequested(async e => {
  // The library went to the tray instead (Settings › System): it stays as it is.
  if (await invoke<boolean>('window_stays').catch(() => false)) return e.preventDefault()
  // The backend has already hidden the window. The engine's worker ends with the
  // app, so closing the last window sends the last position now. All of it gets
  // 3 s at most: a hidden window that hangs would keep the app running unseen.
  const sendLast = reading.sync.push().then(() => invoke('sync_flush'))
  const saved = Promise.all([reading.flush(), flushSettings(), sendLast.catch(console.warn)])
  await Promise.race([saved, new Promise(done => setTimeout(done, SYNC_ON_CLOSE_MS))])
})
systemDark.addEventListener('change', () => settings.theme === 'system' && restyle())

void refreshFileTypesStatus()
void refreshCloudStatus()
void invoke<string>('app_version')
  .then(version => {
    $('about-version').textContent = `v${version}`
    settingsVersion.textContent = `v${version}`
  })
  .catch(console.error)
void reading.open()
