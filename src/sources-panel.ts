import { invoke } from '@tauri-apps/api/core'
import { fetchSources, needsPassword, saveSource, sourceFormat, versionLabel, type OpdsVersion, type Source } from './catalog'
import { el } from 'reader-core'
import { row } from './settings-panel'

/**
 * The Catalog servers part of the settings: the OPDS servers, with a form to add or
 * change one. Passwords go straight to the backend, which keeps them in the
 * OS credential store; they never come back.
 */
export function createSourcesPanel(
  host: HTMLElement,
  deps: { syncOff: () => boolean; cloudReady: () => boolean; /** Hears the catalogs each time the list is shown. */ onSources: (sources: Source[]) => void },
) {
  const list = el('ul', { className: 'sources' })
  const status = el('p', { className: 'muted source-status' })
  const add = el('button', { type: 'button', textContent: 'Add catalog…', onclick: () => edit(undefined) })
  const addRow = el('p', { className: 'add-source' }, add)
  const form = el('form', { className: 'source-form', hidden: true })
  host.append(list, addRow, form, status)

  function input(label: string, props: object) {
    const field = el('input', props)
    return { field, row: el('label', { className: 'stacked' }, label, field) }
  }

  /** The sync-state line currently shown, if the panel put it there. */
  let shownNote = ''

  /** Shows the sync-state line (empty clears ours); save and remove messages stay. */
  function showSyncNote(note: string) {
    if (note) status.textContent = note
    else if (shownNote) status.textContent = ''
    shownNote = note
  }

  async function refresh() {
    const sources = await fetchSources()
    deps.onSources(sources)
    // The badge promises syncing; with the module off nothing syncs.
    const syncBadge = (source: Source) =>
      source.sync && !deps.syncOff() ? el('span', { className: 'badge', textContent: 'sync', title: 'Syncs reading progress' }) : ''
    // A catalog that came from another device: its password stays on that one.
    const passwordBadge = (source: Source) =>
      needsPassword(source)
        ? el('span', { className: 'badge', textContent: 'Password needed', title: 'Passwords stay on each device: type it once with Edit' })
        : ''
    // No cloud needs a per-source badge (a cloud syncs every local book when it can);
    // connected state lives in the Sync rows. Here only the intent and the fallback speak.
    const note = deps.syncOff()
      ? 'Progress sync is turned off.'
      : !sources.some(s => s.sync) && !deps.cloudReady()
        ? 'Nothing to sync through: mark a catalog source for sync, or connect a cloud.'
        : ''
    showSyncNote(note)
    list.replaceChildren(
      ...sources.map(source =>
        el(
          'li',
          {},
          row(
            el('span', {}, source.name, syncBadge(source), passwordBadge(source)),
            `${sourceFormat(source)} · ${source.url}`,
            el('button', { type: 'button', textContent: 'Edit', onclick: () => edit(source) }),
            el('button', { type: 'button', textContent: 'Remove', onclick: () => void remove(source) }),
          ),
        ),
      ),
    )
  }

  function edit(source: Source | undefined) {
    const name = input('Name', { value: source?.name ?? '', placeholder: 'Calibre-Web' })
    const url = input('Server address (its OPDS catalog is found by itself)', {
      value: source?.url ?? '',
      placeholder: 'http://192.168.1.10:8083',
      required: true,
      type: 'url',
    })
    const user = input('User name', { value: source?.user ?? '', autocomplete: 'username' })
    const password = input('Password', {
      type: 'password',
      autocomplete: 'current-password',
      placeholder: source?.hasPassword ? 'Unchanged' : '',
    })
    const sync = el('input', { type: 'checkbox', checked: source?.sync ?? false })
    // Which version of OPDS to keep. A new catalog has the question only when
    // its server turns out to have both; a kept one can be switched here.
    const versions = el('select', {})
    const versionRow = el('label', { className: 'stacked', hidden: true }, 'Catalog format', versions)
    /** What each option of `versions` keeps. */
    let choices: OpdsVersion[][] = []
    const offerVersions = (options: { label: string; keeps: OpdsVersion[] }[], selected: number) => {
      choices = options.map(o => o.keeps)
      versions.replaceChildren(...options.map(o => el('option', { textContent: o.label })))
      versions.selectedIndex = selected
      versionRow.hidden = false
    }
    if (source && !source.unchecked) {
      const known: OpdsVersion[] = ['2.0', '1.x']
      offerVersions(known.map(v => ({ label: versionLabel(v), keeps: [v] })), known.indexOf(source.version))
    }
    // Another server may have other versions: find out again.
    url.field.addEventListener('input', () => (versionRow.hidden = true))
    const formMessage = el('p', { className: 'muted' })
    formMessage.setAttribute('role', 'status')
    /** Says how the save goes; what went wrong stands out, and is in sight. */
    const say = (text: string, wrong = false) => {
      formMessage.textContent = text
      formMessage.className = wrong ? 'error' : 'muted'
      if (wrong) formMessage.scrollIntoView?.({ block: 'nearest' })
    }
    // Offered once the server turned out to be out of reach, for what was typed then.
    const anyway = el('button', { type: 'button', textContent: 'Save anyway', hidden: true, onclick: () => void save(true) })
    form.oninput = () => (anyway.hidden = true)
    form.replaceChildren(
      name.row,
      url.row,
      user.row,
      password.row,
      versionRow,
      el('label', { className: 'check' }, sync, 'Sync reading progress (KOSync, Calibre-Web-Automated)'),
      formMessage,
      el(
        'p',
        { className: 'buttons' },
        el('button', { type: 'submit', textContent: 'Save' }),
        anyway,
        el('button', { type: 'button', textContent: 'Cancel', onclick: close }),
      ),
    )
    form.onsubmit = e => {
      e.preventDefault()
      void save(false)
    }
    /** Saves what is typed; `unchecked` without asking the server. */
    async function save(unchecked: boolean) {
      if (host.inert) return
      say('Looking for the catalog…')
      anyway.hidden = true
      // Nothing here changes under a save on its way: not the form, nor the list beside it.
      const focused = document.activeElement as HTMLElement | null
      host.inert = true
      try {
        const outcome = await saveSource({
          id: source?.id ?? null,
          name: name.field.value,
          url: url.field.value,
          user: user.field.value,
          password: password.field.value || null,
          sync: sync.checked,
          versions: versionRow.hidden ? null : (choices[versions.selectedIndex]),
          unchecked,
        })
        if (outcome.kind === 'offline') {
          say(`${outcome.message}. You can save the catalog anyway: it is checked when you open it.`, true)
          anyway.hidden = false
          return
        }
        if (outcome.kind === 'choose') {
          const { options } = outcome
          offerVersions(
            [
              ...options.map(o => ({ label: `${versionLabel(o.version)} (${o.url})`, keeps: [o.version] })),
              // A kept catalog stays one; its other version is added as a new one.
              ...(source ? [] : [{ label: 'Both, as two catalogs', keeps: options.map(o => o.version) }]),
            ],
            0,
          )
          say(`${options[0].title || 'This catalog'} comes in several formats. Choose and save.`)
          return
        }
        // The list follows through catalogs-changed.
        close()
        status.textContent = outcome.warning ?? ''
      } catch (err) {
        say(String(err), true)
      } finally {
        host.inert = false
        if (!form.hidden) (!anyway.hidden ? anyway : versionRow.hidden ? focused : versions)?.focus()
      }
    }
    form.hidden = false
    addRow.hidden = true
    status.textContent = ''
    name.field.focus()
  }

  function close() {
    form.hidden = true
    form.replaceChildren()
    addRow.hidden = false
  }

  async function remove(source: Source) {
    await invoke('delete_catalog_source', { id: source.id }).catch(e => (status.textContent = String(e)))
  }

  void refresh()
  return { refresh }
}
