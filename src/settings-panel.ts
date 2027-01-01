import { FONTS, LINE_HEIGHT, LINE_LENGTH, THEMES, el, stepFontSize, type Appearance, type BookView, type Flow, type Font, type Range, type Theme, type Zoom } from 'reader-core'
import { icon } from './icons'
import { MODULE } from './modules'

/** Everything the settings edit. */
export interface PanelValues extends Appearance {
  /** Layer-1 module ids turned off in Settings › System › Modules (backend-owned). */
  disabledModules: string[]
  savePositions: boolean
  /** Offer to copy or move books opened from outside the library into it. */
  offerLibrary: boolean
  /** Desktop: closing the library window hides it in the tray (read by the backend, tray.rs). */
  libraryToTray: boolean
  /** Android: the dark theme's page is black, which an OLED screen shows with its pixels off (also read by the backend, windows.rs). */
  pureBlack: boolean
  /** Android: the volume keys turn pages. */
  volumeKeys: boolean
  /** Android: a finger moved up or down the page's left side sets the brightness. */
  brightnessSwipe: boolean
  /**
   * Android: a swipe to the right opens the navigation drawer. The key is
   * older than the drawer (it once moved between panels), and is kept so
   * stored settings carry over.
   */
  swipePanels: boolean
  /** A sideways swipe turns pages (taps turn them either way). */
  swipePages: boolean
  /** Book files travel only on unmetered networks; positions always sync. */
  booksWifiOnly: boolean
  /** How many books "Continue reading" shows (1–5). */
  historyLength: number
  /** The interface's font: "classic" (Lora, Cormorant Garamond for headings) or one of the system fonts. */
  uiFont: UiFont
}

/** The interface fonts: the bundled pair, or one font everywhere. */
export const UI_FONTS = ['classic', 'system', 'Georgia', 'Cambria', 'Segoe UI', 'Calibri'] as const
/** Windows' fonts: a phone doesn't have them, so it isn't offered them. */
const WINDOWS_FONTS: readonly UiFont[] = ['Georgia', 'Cambria', 'Segoe UI', 'Calibri']
export type UiFont = (typeof UI_FONTS)[number]

/** The choices for `historyLength`. */
export const HISTORY_LENGTHS = [1, 2, 3, 4, 5] as const

/** One layer-1 module as `list_modules` reports it; the label and hint come from the backend. */
export interface ModuleInfo {
  id: string
  kind: 'format' | 'capability'
  label: string
  hint: string
  extensions: string[]
  needsNetwork: boolean
  optional: boolean
  enabled: boolean
}

/** The clouds sync can run through; every connected one is used at once.
The last two are SyncKit's stores, shown only when the backend reports them. */
export const CLOUD_PROVIDERS = [
  { id: 'dropbox', label: 'Dropbox', setup: 'login' },
  { id: 'onedrive', label: 'OneDrive', setup: 'login' },
  { id: 'google', label: 'Google Drive', setup: 'login' },
  { id: 'webdav', label: 'WebDAV', setup: 'form' },
  { id: 'folder', label: 'Sync folder', setup: 'folder' },
] as const

/** What a store's row says while it is not connected, by how it is set up:
a login in the browser, an address in a form, or a folder picked. */
const SETUP_TEXT = {
  login: { idle: 'Not connected', connect: 'Connect', waiting: 'Waiting for the browser…' },
  form: { idle: 'Not set up: a server such as a NAS at home.', connect: 'Set up…', waiting: '' },
  folder: { idle: 'Not set up: a folder, such as a share on a NAS.', connect: 'Choose…', waiting: 'Choosing a folder…' },
}

/** A WebDAV server's setup, as the form collects it. */
export interface WebDavSetup {
  address: string
  user: string
  password: string
}
/** A cloud by its id. */
export type CloudProviderId = (typeof CLOUD_PROVIDERS)[number]['id']

/** One cloud's connection as the backend reports it. */
export interface CloudConnection {
  id: string
  connected: boolean
  /** The last sync failure, until a sync succeeds. */
  lastError: string | null
  /** Used and total space in bytes, when the cloud says. */
  space?: [number, number] | null
  /** Where a WebDAV server or a folder is (its address, its path). */
  detail?: string | null
}

/** "3.1 GB of 15 GB used", for a cloud's row. */
export function spaceText([used, total]: [number, number]): string {
  const size = (bytes: number) => {
    const [value, unit] = bytes >= 1024 ** 4 ? [bytes / 1024 ** 4, 'TB'] : [bytes / 1024 ** 3, 'GB']
    return `${Number(value.toFixed(value < 10 ? 1 : 0))} ${unit}`
  }
  return `${size(used)} of ${size(total)} used`
}

/** The Modules switch behind a cloud. */
export const cloudModuleId = (id: string) => (id === 'google' ? MODULE.googleDrive : `capability:${id}`)

/** Another device that wrote nothing to the clouds for 180 days, as `sync_quiet_devices` reports it. */
export interface QuietDevice {
  id: string
  /** How it names itself, when its positions say. */
  name: string | null
  /** When it last wrote (ms). */
  last: number
}

/** Buttons in the settings page that act instead of changing a value. */
export interface PanelActions {
  /** Turns a layer-1 module off (or back on) in Settings › System › Modules. */
  toggleModule(id: string, off: boolean): void
  /** Connects a cloud (positions, corrections and books sync through it, beside the others). */
  connectCloud(provider: CloudProviderId): void
  /** Forgets a cloud's login; connecting again starts over. */
  disconnectCloud(provider: CloudProviderId): void
  /** Sets up a WebDAV server to sync through; fails with a sentence. */
  connectWebdav(setup: WebDavSetup): Promise<void>
  /** Forgets the recent books list (reading positions are kept). */
  clearHistory(): void
  /** Registers or unregisters the app for its book file types. */
  toggleFileTypes(): void
  /** Picks another library folder. */
  changeLibrary(): void
  /** Renames the library's books to follow the naming pattern (after a preview). */
  organizeLibrary(): void
  /** Asks the clouds which other devices have been quiet for long; the answer comes through `setQuietDevices`. */
  checkDevices(): void
  /** Forgets these devices in the clouds (after asking). */
  forgetDevices(devices: QuietDevice[]): void
  /** Moves to another section of the settings, as the navigation does. */
  openSection(section: SettingsSection): void
  /** A section's tab was hidden or shown again; the navigation follows. */
  sectionShown(section: SettingsSection, visible: boolean): void
  /** Closes the settings page. */
  close(): void
  /** Opens the app's source on GitHub in the browser. */
  openRepository(): void
  /** Asks GitHub for the latest release: its version, and whether it is newer than this copy. */
  checkForUpdate(): Promise<{ latest: string; newer: boolean }>
  /** Opens the latest release's page, with its files, in the browser. */
  openLatestRelease(): void
}

const THEME_LABELS: Record<Theme, string> = { system: 'System', light: 'Light', dark: 'Dark', sepia: 'Sepia' }
const fontLabel = (font: Font) => (font === 'publisher' ? 'Publisher default' : font)

function field(label: string, ...controls: HTMLElement[]) {
  return el('div', { className: 'field' }, el('span', { className: 'label' }, label), ...controls)
}

function range({ min, max, step }: Range) {
  return el('input', { type: 'range', min: String(min), max: String(max), step: String(step) })
}

/** A way to fit a fixed-layout page into the window. */
type ZoomFit = Exclude<Zoom, number>
const ZOOM_FITS: readonly ZoomFit[] = ['fit-page', 'fit-width']
const ZOOM_FIT_LABELS: Record<ZoomFit, string> = { 'fit-page': 'Fit page', 'fit-width': 'Fit width' }

/** What the appearance controls edit: the book's look, and the app's own black page. */
type AppearanceValues = Appearance & Pick<PanelValues, 'pureBlack'>

/** What the appearance controls offer besides the appearance itself. */
interface AppearanceExtras {
  /** Paginated / scrolled, for the open book. */
  flow?(flow: Flow): void
  /** Opens the settings page ("All settings…"). */
  allSettings?(): void
  /** Scales the open fixed-layout book; the Zoom row shows only with it. */
  zoom?: {
    /** Fits the page into the window. */
    fit(fit: ZoomFit): void
    /** Makes the page a step bigger (1) or smaller (-1). */
    step(direction: 1 | -1): void
  }
}

/**
 * The appearance controls: theme swatches (on a phone also "Pure black"),
 * font and size, line spacing and length, and (with `extras`) the book's flow
 * and a way to all settings. Used in the Aa pop-up while reading and on the
 * settings page. Every change goes to `onChange` with just the changed values;
 * `show` refreshes the controls.
 */
export function createAppearancePanel(
  host: HTMLElement,
  initial: AppearanceValues,
  onChange: (changes: Partial<AppearanceValues>) => void,
  extras: AppearanceExtras = {},
) {
  let current = initial

  // Swatches: style.css draws each theme's page with "Aa" above the name.
  const themeButtons = THEMES.map(theme => {
    const button = el('button', { type: 'button', className: 'swatch', textContent: THEME_LABELS[theme], onclick: () => onChange({ theme }) })
    button.dataset.theme = theme
    return button
  })
  const pureBlack = el('input', { type: 'checkbox' })
  pureBlack.onchange = () => onChange({ pureBlack: pureBlack.checked })
  // Saves power and light only on an OLED screen: the phone.
  const pureBlackRow = el('label', { className: 'check android-only' }, pureBlack, 'Pure black')
  const font = el('select', { ariaLabel: 'Font' }, ...FONTS.map(f => el('option', { value: f, textContent: fontLabel(f) })))
  font.onchange = () => onChange({ font: font.value as Font })

  const size = el('output')
  const sizeButton = (text: string, direction: 1 | -1, label: string) =>
    el('button', { type: 'button', textContent: text, ariaLabel: label, onclick: () => onChange({ fontSize: stepFontSize(current.fontSize, direction) }) })

  const lineHeight = range(LINE_HEIGHT)
  const lineHeightValue = el('output')
  lineHeight.oninput = () => onChange({ lineHeight: Number(lineHeight.value) })

  const lineLength = range(LINE_LENGTH)
  const lineLengthValue = el('output')
  lineLength.oninput = () => onChange({ lineLength: Number(lineLength.value) })

  // A fixed-layout book's pages are whole: font, spacing and flow do not apply
  // to it, so `show` hides them and offers the page scale instead.
  const fontRow = el(
    'div',
    { className: 'font-row' },
    font,
    el('div', { className: 'stepper' }, sizeButton('A−', -1, 'Smaller'), size, sizeButton('A+', 1, 'Bigger')),
  )
  const lineSpacingField = field('Line spacing', lineHeight, lineHeightValue)
  const lineLengthField = field('Line length', lineLength, lineLengthValue)
  host.append(field('Theme', el('div', { className: 'swatches' }, ...themeButtons)), pureBlackRow, fontRow, lineSpacingField, lineLengthField)

  const zoomOutput = el('output')
  const zoomStep = (text: string, direction: 1 | -1, label: string) =>
    el('button', { type: 'button', textContent: text, ariaLabel: label, onclick: () => extras.zoom?.step(direction) })
  const fitButtons = ZOOM_FITS.map(fit => el('button', { type: 'button', textContent: ZOOM_FIT_LABELS[fit], onclick: () => extras.zoom?.fit(fit) }))
  const zoomRow = extras.zoom
    ? field('Zoom', el('div', { className: 'segmented' }, ...fitButtons), el('div', { className: 'stepper' }, zoomStep('−', -1, 'Zoom out'), zoomOutput, zoomStep('+', 1, 'Zoom in')))
    : null
  if (zoomRow) host.append(zoomRow)

  const flows = ['paginated', 'scrolled'] as const
  const flowButtons = flows.map(flow =>
    el('button', { type: 'button', textContent: flow === 'paginated' ? 'Paginated' : 'Scrolled', onclick: () => extras.flow?.(flow) }),
  )
  const flowsRow = extras.flow ? el('div', { className: 'segmented' }, ...flowButtons) : null
  if (flowsRow) host.append(flowsRow)
  if (extras.allSettings) {
    host.append(
      el(
        'p',
        { className: 'all-settings' },
        el('button', { type: 'button', className: 'link', textContent: 'All settings…', onclick: extras.allSettings }),
        el('span', { className: 'muted desktop-only', textContent: 'S · Ctrl+,' }),
      ),
    )
  }

  /**
   * Refreshes the controls for the open book (none in the library): a
   * fixed-layout one has the scale of its pages instead of a font and a flow.
   */
  function show(values: AppearanceValues, book?: Pick<BookView, 'flow' | 'fixedLayout' | 'zoom'> | null) {
    current = values
    const fixedLayout = book?.fixedLayout ?? false
    fontRow.hidden = fixedLayout
    lineSpacingField.hidden = fixedLayout
    lineLengthField.hidden = fixedLayout
    if (flowsRow) flowsRow.hidden = fixedLayout
    if (zoomRow) zoomRow.hidden = !fixedLayout
    if (book) {
      const { zoom } = book
      fitButtons.forEach((b, i) => b.setAttribute('aria-pressed', String(ZOOM_FITS[i] === zoom)))
      zoomOutput.textContent = typeof zoom === 'number' ? `${Math.round(zoom * 100)}%` : ZOOM_FIT_LABELS[zoom]
    }
    themeButtons.forEach((button, i) => button.setAttribute('aria-pressed', String(THEMES[i] === values.theme)))
    // System can turn dark at any time, so it offers the choice too.
    pureBlackRow.hidden = values.theme !== 'dark' && values.theme !== 'system'
    pureBlack.checked = values.pureBlack
    font.value = values.font
    size.textContent = String(values.fontSize)
    lineHeight.value = String(values.lineHeight)
    lineHeightValue.textContent = values.lineHeight.toFixed(1)
    lineLength.value = String(values.lineLength)
    lineLengthValue.textContent = `≈${values.lineLength} chars`
    flowButtons.forEach((b, i) => b.setAttribute('aria-pressed', String(flows[i] === book?.flow)))
    flowButtons.forEach(b => (b.disabled = !book))
  }

  show(initial)
  return { show }
}

/** A settings row's parts: what it is (and a hint: text, or an element the page updates) on the left, its controls on the right. */
function rowParts(label: string | Node, hint: string | HTMLElement, controls: HTMLElement[]) {
  const hintEl = typeof hint === 'string' ? el('span', { className: 'hint', textContent: hint }) : hint
  return [el('div', { className: 'row-text' }, el('span', { className: 'row-label' }, label), hintEl), el('div', { className: 'row-controls' }, ...controls)]
}

/**
 * The form that sets up a WebDAV server, under its row: the address, the user
 * name and the password, which goes straight to the backend and never comes
 * back. `connect` fails with the sentence the form shows; `changed` redraws the
 * rows when the form opens or closes.
 */
function createWebdavForm(connect: (setup: WebDavSetup) => Promise<void>, changed: () => void) {
  const field = (label: string, props: object) => {
    const input = el('input', props) as HTMLInputElement
    return { input, label: el('label', { className: 'stacked' }, label, input) }
  }
  const address = field('Address', { type: 'url', placeholder: 'http://nas:5000/Sync/Books', required: true, spellcheck: false })
  const user = field('User name', { type: 'text', autocomplete: 'username', spellcheck: false })
  const password = field('Password', { type: 'password', autocomplete: 'current-password' })
  const error = el('p', { className: 'error', hidden: true })
  const submit = el('button', { type: 'submit', textContent: 'Connect' }) as HTMLButtonElement
  const cancel = el('button', { type: 'button', textContent: 'Cancel', onclick: () => close() })
  const form = el('form', { className: 'source-form webdav-form', hidden: true }, address.label, user.label, password.label, error, el('p', { className: 'buttons' }, submit, cancel)) as HTMLFormElement
  const state = {
    form,
    open: false,
    /** Opens the form: the panel shows it first, so the address can take the focus. */
    show() {
      state.open = true
      error.hidden = true
      changed()
      address.input.focus()
    },
  }
  const close = () => {
    state.open = false
    password.input.value = ''
    changed()
  }
  form.onsubmit = event => {
    event.preventDefault()
    submit.disabled = true
    error.hidden = true
    void connect({ address: address.input.value.trim(), user: user.input.value.trim(), password: password.input.value })
      .then(close, (e: unknown) => {
        error.textContent = String(e)
        error.hidden = false
      })
      .finally(() => (submit.disabled = false))
  }
  return state
}

/** A settings row: what it is and a hint on the left, its controls on the right. */
export function row(label: string | Node, hint: string | HTMLElement, ...controls: HTMLElement[]) {
  return el('div', { className: 'row' }, ...rowParts(label, hint, controls))
}

/** A checkbox row: the whole row toggles it. */
function checkRow(label: string, hint: string, box: HTMLInputElement) {
  return el('label', { className: 'row' }, ...rowParts(label, hint, [box]))
}

/** A titled group of settings rows, as in Sync (Clouds) and System (Library, History, Modules). */
function group(title: string, ...rows: HTMLElement[]) {
  return el('div', { className: 'group' }, el('h3', { textContent: title }), ...rows)
}

const SECTIONS = [
  { id: 'reading', title: 'Reading' },
  { id: 'catalogs', title: 'Catalog servers' },
  { id: 'sync', title: 'Sync' },
  { id: 'system', title: 'System' },
  { id: 'shortcuts', title: 'Shortcuts', desktopOnly: true },
  { id: 'about', title: 'About' },
] as const

export type SettingsSection = (typeof SECTIONS)[number]['id']

/** Where a section's tab stands in the strip. */
const tabIndex = (id: SettingsSection) => SECTIONS.findIndex(section => section.id === id)

/** Joins names into an English list: "A", "A and B", "A, B and C". */
function listText(items: string[]) {
  return items.length < 2 ? items.join('') : `${items.slice(0, -1).join(', ')} and ${items[items.length - 1]}`
}

/** The Sync tab's status line: what syncs through what, or what keeps sync from happening. */
function syncStatusLine(progressOn: boolean, catalogsOn: boolean, cloudsOn: boolean, through: string[]) {
  if (!progressOn) {
    return catalogsOn
      ? 'Progress sync is turned off: reading positions, corrections and books stay on this device; the list of catalogs still syncs.'
      : 'Nothing syncs: progress sync and catalogs are turned off.'
  }
  if (through.length) return `Syncs through ${listText(through)}.`
  if (!cloudsOn) return catalogsOn ? 'Nothing syncs yet: mark a catalog "sync", or turn a cloud on.' : 'Nothing syncs: the clouds and catalogs are turned off.'
  return catalogsOn ? 'Nothing syncs yet: connect a cloud, or mark a catalog "sync".' : 'Nothing syncs yet: connect a cloud.'
}

/**
 * The settings page: a back button, the sections' names on the left as tabs,
 * and one section at a time (Reading with the appearance, Catalog servers, Sync
 * with the clouds and KOSync, System with the library folder and the modules,
 * Shortcuts, About). Every change goes to `onChange` with just the changed values;
 * button presses go to `actions`. `catalogs`, `shortcuts` and `about` are
 * the hosts the app fills in (the sources panel, the key list, the version).
 */
export function createSettingsPage(host: HTMLElement, initial: PanelValues, onChange: (changes: Partial<PanelValues>) => void, actions: PanelActions) {
  const appearance = el('div', { className: 'appearance' })
  const appearancePanel = createAppearancePanel(appearance, initial, onChange)

  const checkbox = (key: 'savePositions' | 'offerLibrary' | 'libraryToTray' | 'volumeKeys' | 'brightnessSwipe' | 'booksWifiOnly' | 'swipePanels' | 'swipePages') => {
    const box = el('input', { type: 'checkbox' })
    box.onchange = () => onChange({ [key]: box.checked })
    return box
  }
  const savePositions = checkbox('savePositions')
  const offerLibrary = checkbox('offerLibrary')
  const libraryToTray = checkbox('libraryToTray')
  const volumeKeys = checkbox('volumeKeys')
  const brightnessSwipe = checkbox('brightnessSwipe')
  const swipePanels = checkbox('swipePanels')
  const swipePages = checkbox('swipePages')
  const booksWifiOnly = checkbox('booksWifiOnly')

  const libraryFolder = el('span', { className: 'hint path' })
  const fileTypesStatus = el('span', { className: 'hint' })
  const fileTypesButton = el('button', { type: 'button', onclick: actions.toggleFileTypes })
  // One row per cloud, each with its own state and one button.
  const cloudRows = CLOUD_PROVIDERS.map(provider => {
    const hint = el('span', { className: 'hint' })
    const button = el('button', { type: 'button' }) as HTMLButtonElement
    return { provider, hint, button, row: row(provider.label, hint, button) }
  })
  const webdavForm = createWebdavForm(setup => actions.connectWebdav(setup), () => refreshSync())
  let cloudStates: CloudConnection[] = []
  // Clouds whose login is open in the browser, until their state comes back.
  const waiting = new Set<string>()
  // The modules switched off; a cloud whose module is off cannot connect.
  let modulesOff = [...initial.disabledModules]
  // The catalogs marked "sync": KOSync carries positions through them.
  let syncSources: string[] = []
  // A phone, where networks can be metered: the only place the Wi-Fi rule means something.
  let onPhone = false
  const syncStatusText = el('span')
  const syncModulesButton = el('button', { type: 'button', className: 'link', textContent: 'Modules…', onclick: openModules })
  const syncStatus = el('p', { className: 'muted sync-status' }, syncStatusText, ' ', syncModulesButton)
  const kosyncHint = el('span', { className: 'hint' })
  const kosyncRow = row('KOSync', kosyncHint, el('button', { type: 'button', textContent: 'Catalog servers…', onclick: () => actions.openSection('catalogs') }))
  /** Shows what syncs and through what. Each cloud's row shows its state:
  connected (with its last failure, or what it carries), waiting for the
  browser, off, or ready to connect. A cloud whose module is off, or that has
  nothing to carry, shows only while it still has a login to forget. The
  status line names what is turned off; the tab hides when it has no row. */
  const refreshSync = () => {
    const progressOn = !modulesOff.includes(MODULE.progressSync)
    const catalogsOn = !modulesOff.includes(MODULE.catalogs)
    // What a cloud carries: positions, corrections and books with progress sync, the list of catalogs with catalogs.
    const carries = progressOn || catalogsOn
    const carried = progressOn ? (catalogsOn ? 'Reading positions, corrections, books and the list of catalogs sync' : 'Reading positions, corrections and books sync') : 'The list of catalogs syncs'
    const through: string[] = []
    let cloudsOn = false
    let cloudShown = false
    for (const { provider, hint, button, row } of cloudRows) {
      const state = cloudStates.find(c => c.id === provider.id)
      const off = modulesOff.includes(cloudModuleId(provider.id))
      const text = SETUP_TEXT[provider.setup]
      // The stores set up without a login come from SyncKit, and exist only
      // in builds that report them.
      const built = provider.setup === 'login' || !!state
      cloudsOn ||= built && !off
      row.hidden = ((off || !carries) && !state?.connected) || !built
      cloudShown ||= !row.hidden
      hint.title = state?.lastError ?? ''
      if (provider.setup === 'form') webdavForm.form.hidden = row.hidden || !!state?.connected || !webdavForm.open
      if (state?.connected && !off && carries) through.push(provider.label)
      if (state?.connected) {
        const space = state.space ? ` ${spaceText(state.space)}.` : ''
        const where = state.detail ? `${state.detail}. ` : ''
        if (off) hint.textContent = 'Turned off in Modules; disconnect to forget the login.'
        else if (!carries) hint.textContent = 'Nothing syncs through it while progress sync and catalogs are turned off.'
        else hint.textContent = state.lastError ?? `${where}${carried} through it.${space}`
        button.textContent = 'Disconnect'
        button.disabled = false
        button.onclick = () => actions.disconnectCloud(provider.id)
      } else if (waiting.has(provider.id)) {
        hint.textContent = text.waiting
        button.textContent = 'Connect'
        button.disabled = true
      } else if (provider.setup === 'form') {
        hint.textContent = off ? `Turn on ${provider.label} in Modules to set it up.` : text.idle
        button.textContent = text.connect
        button.disabled = off || webdavForm.open
        button.onclick = () => {
          webdavForm.show()
        }
      } else {
        hint.textContent = off ? `Turn on ${provider.label} in Modules to connect.` : text.idle
        button.textContent = text.connect
        button.disabled = off
        button.onclick = () => {
          waiting.add(provider.id)
          refreshSync()
          actions.connectCloud(provider.id)
        }
      }
    }
    // The clouds that carry something now; KOSync joins the list below.
    const cloudsCarrying = through.length
    // KOSync carries positions only, through the catalogs marked "sync".
    const kosync = progressOn && catalogsOn
    kosyncRow.hidden = !kosync
    kosyncHint.textContent = syncSources.length
      ? `Reading positions sync through ${listText(syncSources)}, marked "sync" in Catalog servers.`
      : 'No catalog is marked "sync" in Catalog servers.'
    if (kosync) through.push(...syncSources)
    // Book files travel through the clouds, and only with progress sync.
    booksWifiRow.hidden = !(onPhone && cloudsOn && progressOn)
    // Other devices' positions and books are in the clouds this one syncs them through.
    devicesRow.hidden = !(cloudsCarrying && progressOn)
    // With every cloud's module off, only Modules can give sync a way through.
    syncModulesButton.hidden = progressOn && (through.length > 0 || cloudsOn)
    syncStatusText.textContent = syncStatusLine(progressOn, catalogsOn, cloudsOn, through)
    setSectionVisible('sync', kosync || cloudShown)
  }
  const catalogs = el('div', { className: 'catalogs' })
  const moduleGroups = el('div')
  // A long list, seldom needed: folded until its heading is pressed.
  const modules = el(
    'details',
    { className: 'group modules' },
    el('summary', {}, el('h3', { textContent: 'Modules' }), icon('chevron')),
    el('p', { className: 'muted', textContent: "Turn off what this install doesn't need. A disabled module hides from the interface." }),
    moduleGroups,
  )
  const moduleBoxes = new Map<string, HTMLInputElement>()
  const shortcuts = el('div', { className: 'shortcuts' })
  const about = el('div', { className: 'about' })
  const updateStatus = el('span', { className: 'hint', textContent: 'Asks GitHub for the latest release.' })
  const openRelease = el('button', { type: 'button', textContent: 'Open the release', hidden: true, onclick: actions.openLatestRelease })
  const checkUpdate = el('button', { type: 'button', textContent: 'Check for updates', onclick: () => void checkForUpdate() })

  const organizeButton = el('button', { type: 'button', textContent: 'Organize…', onclick: actions.organizeLibrary })
  const libraryRow = row(
    'Library folder',
    libraryFolder,
    el('button', { type: 'button', textContent: 'Change…', onclick: actions.changeLibrary }),
    organizeButton,
  )
  const fileTypesRow = row('File types', fileTypesStatus, fileTypesButton)
  const devicesHint = el('span', { className: 'hint', textContent: 'Asking the clouds about the other devices…' })
  const forgetDevicesButton = el('button', { type: 'button', textContent: 'Forget…', disabled: true }) as HTMLButtonElement
  let quietDevices: QuietDevice[] = []
  forgetDevicesButton.onclick = () => actions.forgetDevices(quietDevices)
  const devicesRow = row('Old devices', devicesHint, forgetDevicesButton)
  const booksWifiRow = checkRow('Sync books only on Wi-Fi', 'Book files wait for an unmetered network; positions always sync.', booksWifiOnly)
  const updatesRow = row('Updates', updateStatus, openRelease, checkUpdate)
  const historyLength = el(
    'select',
    { ariaLabel: 'Books in Continue reading' },
    ...HISTORY_LENGTHS.map(n => el('option', { value: String(n), textContent: n === 1 ? '1 book' : `${n} books` })),
  )
  historyLength.onchange = () => onChange({ historyLength: Number(historyLength.value) })
  const uiFont = el(
    'select',
    { ariaLabel: 'Interface font' },
    ...UI_FONTS.map(f =>
      el('option', {
        value: f,
        textContent: f === 'classic' ? 'Classical (Lora)' : f === 'system' ? 'System' : f,
        className: WINDOWS_FONTS.includes(f) ? 'desktop-only' : '',
      }),
    ),
  )
  uiFont.onchange = () => onChange({ uiFont: uiFont.value as UiFont })
  const offerRow = checkRow('Offer to add books opened from elsewhere', 'Shows Move / Copy to library when a file is outside the library folder.', offerLibrary)
  // The tray is the desktop's.
  const trayRow = checkRow('Close the library to the tray', 'The app keeps running and syncing; the tray icon brings the library back or quits.', libraryToTray)
  trayRow.classList.add('desktop-only')
  const interfaceRow = row('Interface font', 'The library and the panels; the book has its own (Reading).', uiFont)
  const continueRow = row('Continue reading', 'How many of the last books read it shows.', historyLength)
  const clearRow = row('History', 'Forgets the recent books list; reading positions are kept.', el('button', { type: 'button', textContent: 'Clear history', onclick: actions.clearHistory }))
  // The volume keys are a phone's.
  const volumeKeysRow = checkRow('Volume keys turn pages', 'While a book is open.', volumeKeys)
  volumeKeysRow.classList.add('android-only')
  // Swipes are a touch screen's: the phone.
  const brightnessSwipeRow = checkRow('Swipe sets the brightness', "Up or down the page's left side; all the way down follows the phone's brightness.", brightnessSwipe)
  brightnessSwipeRow.classList.add('android-only')
  const swipePagesRow = checkRow('Swipe turns pages', 'Taps on the sides turn them either way.', swipePages)
  const swipePanelsRow = checkRow('Swipe opens the navigation', 'A swipe to the right opens the list of pages; to the left closes it.', swipePanels)
  swipePagesRow.classList.add('android-only')
  swipePanelsRow.classList.add('android-only')

  /** Shows the backend's modules, grouped by kind, with toggle switches. */
  function setModules(list: ModuleInfo[]) {
    moduleGroups.replaceChildren()
    moduleBoxes.clear()
    const groups = [
      ['format', 'Formats'],
      ['capability', 'Capabilities'],
    ] as const
    for (const [kind, title] of groups) {
      const items = list.filter(m => m.kind === kind)
      if (!items.length) continue
      const group = el('div', { className: 'group' }, el('h4', { textContent: title }))
      for (const item of items) {
        const box = el('input', { type: 'checkbox' })
        box.checked = item.enabled
        box.disabled = !item.optional
        box.onchange = () => actions.toggleModule(item.id, !box.checked)
        group.append(checkRow(item.label, item.optional ? item.hint : `${item.hint} Built in: cannot be turned off.`, box))
        moduleBoxes.set(item.id, box)
      }
      moduleGroups.append(group)
    }
  }

  const content: Record<SettingsSection, HTMLElement[]> = {
    reading: [
      appearance,
      checkRow('Remember reading position', 'Positions sync between devices as set in Sync.', savePositions),
      volumeKeysRow,
      swipePagesRow,
      brightnessSwipeRow,
      swipePanelsRow,
    ],
    catalogs: [catalogs],
    sync: [syncStatus, group('Clouds', ...cloudRows.flatMap(c => (c.provider.setup === 'form' ? [c.row, webdavForm.form] : [c.row]))), kosyncRow, booksWifiRow, devicesRow],
    system: [
      group('Library', libraryRow, offerRow, trayRow),
      group('History', continueRow, clearRow),
      fileTypesRow,
      interfaceRow,
      modules,
    ],
    shortcuts: [shortcuts],
    about: [
      about,
      row('Source code', 'Book Reader on GitHub.', el('button', { type: 'button', textContent: 'Open on GitHub', onclick: actions.openRepository })),
      updatesRow,
    ],
  }

  const sections = SECTIONS.map(({ id, title }) =>
    el('section', { id: `settings-${id}`, className: 'section', ariaLabel: title }, el('h2', { textContent: title }), ...content[id]),
  )
  const nav = SECTIONS.map(({ id, title, ...rest }) =>
    el('button', {
      type: 'button',
      role: 'tab',
      textContent: title,
      className: 'desktopOnly' in rest ? 'desktop-only' : '',
      onclick: () => showSection(id),
    }),
  )
  const navEl = el('nav', { className: 'sections', ariaLabel: 'Sections', role: 'tablist' }, ...nav)
  const prevArrow = el('button', { type: 'button', className: 'sections-arrow prev', ariaLabel: 'Earlier sections', hidden: true, onclick: () => scrollSections(-1) }, icon('chevron-left'))
  const nextArrow = el('button', { type: 'button', className: 'sections-arrow next', ariaLabel: 'More sections', hidden: true, onclick: () => scrollSections(1) }, icon('chevron-right'))
  sections.forEach(section => section.setAttribute('role', 'tabpanel'))

  /** Scrolls the section strip by most of its width. */
  function scrollSections(direction: -1 | 1) {
    navEl.scrollBy({ left: (direction * navEl.clientWidth * 4) / 5, behavior: 'smooth' })
  }

  /** Shows an arrow on each edge that hides more sections. */
  function updateArrows() {
    const overflowing = navEl.scrollWidth > navEl.clientWidth + 1
    prevArrow.hidden = !(overflowing && navEl.scrollLeft > 1)
    nextArrow.hidden = !(overflowing && navEl.scrollLeft + navEl.clientWidth < navEl.scrollWidth - 1)
  }

  /** Keeps the current tab visible in the strip. */
  function revealTab(i: number) {
    const tab = nav[i]
    if (tab.offsetLeft < navEl.scrollLeft) navEl.scrollLeft = tab.offsetLeft
    else if (tab.offsetLeft + tab.offsetWidth > navEl.scrollLeft + navEl.clientWidth) {
      navEl.scrollLeft = tab.offsetLeft + tab.offsetWidth - navEl.clientWidth
    }
  }

  host.append(
    el(
      'header',
      { className: 'page-header' },
      el('button', { type: 'button', className: 'back', textContent: '← Back', onclick: actions.close }),
      el('h1', { textContent: 'Settings' }),
    ),
    el('div', { className: 'page-body' }, el('div', { className: 'sections-wrap' }, prevArrow, navEl, nextArrow), el('div', { className: 'page-content' }, ...sections)),
  )

  navEl.addEventListener('scroll', updateArrows)
  // Fonts, rotation and hidden tabs change what fits; jsdom has no ResizeObserver.
  if (typeof ResizeObserver !== 'undefined') new ResizeObserver(updateArrows).observe(navEl)

  /** Hides the Organize button (the organize module is off). */
  function setOrganizeVisible(visible: boolean) {
    organizeButton.hidden = !visible
  }

  /** Hides the File types row (the module is off, or a phone: never offered there). */
  function setFileTypesVisible(visible: boolean) {
    fileTypesRow.hidden = !visible
  }

  /** Hides the Updates row (the update-check module is off). */
  function setUpdatesVisible(visible: boolean) {
    updatesRow.hidden = !visible
  }

  /** Hides a section's tab (a disabled module takes its interface away), or
  shows it again, and tells the app. Hiding the section on screen moves to System, which has the modules. */
  function setSectionVisible(id: SettingsSection, visible: boolean) {
    const tab = nav[tabIndex(id)]
    if (tab.hidden === !visible) return
    tab.hidden = !visible
    actions.sectionShown(id, visible)
    if (!visible && tab.getAttribute('aria-selected') === 'true') actions.openSection('system')
    updateArrows()
  }

  /** Opens System at its modules, which stand last there, and unfolds them. */
  function openModules() {
    actions.openSection('system')
    modules.open = true
    modules.scrollIntoView?.()
  }

  /** Shows one section (a tab) and marks it in the list. */
  function showSection(id: SettingsSection) {
    const shown = tabIndex(id)
    if (shown >= 0) revealTab(shown)
    if (id === 'sync') actions.checkDevices()
    updateArrows()
    SECTIONS.forEach((section, i) => {
      const current = section.id === id
      nav[i].setAttribute('aria-selected', String(current))
      sections[i].hidden = !current
    })
  }

  function show(values: PanelValues) {
    appearancePanel.show(values)
    savePositions.checked = values.savePositions
    offerLibrary.checked = values.offerLibrary
    libraryToTray.checked = values.libraryToTray
    volumeKeys.checked = values.volumeKeys
    brightnessSwipe.checked = values.brightnessSwipe
    swipePanels.checked = values.swipePanels
    swipePages.checked = values.swipePages
    booksWifiOnly.checked = values.booksWifiOnly
    historyLength.value = String(values.historyLength)
    uiFont.value = values.uiFont
    for (const [id, box] of moduleBoxes) box.checked = !values.disabledModules.includes(id)
    modulesOff = [...values.disabledModules]
    refreshSync()
  }

  /** Asks for the latest release and says what it found; a newer one gets a button to its page. */
  async function checkForUpdate() {
    checkUpdate.disabled = true
    updateStatus.textContent = 'Asking GitHub…'
    try {
      const found = await actions.checkForUpdate()
      updateStatus.textContent = found.newer ? `Version ${found.latest} is out.` : 'This is the latest version.'
      openRelease.hidden = !found.newer
    } catch (e) {
      updateStatus.textContent = String(e)
    } finally {
      checkUpdate.disabled = false
      // Disabling the button dropped the keyboard focus: put it on what comes next.
      ;(openRelease.hidden ? checkUpdate : openRelease).focus()
    }
  }

  function setFileTypesRegistered(registered: boolean) {
    fileTypesStatus.textContent = registered ? 'Registered for .epub, .fb2, .fbz and .pdf' : 'Not registered'
    fileTypesButton.textContent = registered ? 'Unregister' : 'Register'
  }

  /** Offers the Wi-Fi rule for book files on a phone, where networks can be
  metered; it shows while a cloud's module and progress sync are on. */
  function setOnPhone(phone: boolean) {
    onPhone = phone
    refreshSync()
  }

  /** Shows every cloud's connection (a login that was waiting has come back
  either way). Sync stays quiet; only the settings say what went wrong. */
  function setClouds(states: CloudConnection[]) {
    cloudStates = states
    waiting.clear()
    refreshSync()
  }

  /** Names the catalogs marked "sync", which KOSync carries positions through. */
  function setSyncSources(names: string[]) {
    syncSources = names
    refreshSync()
  }

  /** Says which other devices wrote nothing to the clouds for 180 days, and
  offers to forget them; `null` when the clouds couldn't be asked. */
  function setQuietDevices(devices: QuietDevice[] | null) {
    quietDevices = devices ?? []
    const n = quietDevices.length
    forgetDevicesButton.disabled = !n
    if (devices === null) devicesHint.textContent = "Couldn't ask the clouds about the other devices."
    else if (!n) devicesHint.textContent = 'Every other device has written to the clouds within 180 days.'
    else devicesHint.textContent = `${n === 1 ? 'One device has' : `${n} devices have`} written nothing to the clouds for 180 days or more. Forgetting removes their files and keeps what only they held.`
  }

  function setLibraryFolder(folder: string | null) {
    libraryFolder.textContent = folder ?? 'Not chosen yet'
    libraryFolder.title = folder ?? ''
  }

  show(initial)
  setFileTypesRegistered(false)
  setClouds([])
  setLibraryFolder(null)
  showSection('reading')
  return {
    show,
    setFileTypesRegistered,
    setFileTypesVisible,
    setLibraryFolder,
    setClouds,
    setOnPhone,
    setSyncSources,
    setQuietDevices,
    setOrganizeVisible,
    setSectionVisible,
    showSection,
    setUpdatesVisible,
    setModules,
    catalogs,
    shortcuts,
    about,
  }
}
