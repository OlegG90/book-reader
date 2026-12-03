import { invoke } from '@tauri-apps/api/core'
import { fetchSources, versionLabel, type FoundCatalog, type OpdsVersion, type Source } from './catalog'
import { el } from 'reader-core'
import { row } from './settings-panel'

/** What saving came to: kept, or the reader is to choose among the versions found (see catalog_cmds.rs). */
type SaveOutcome = { kind: 'saved'; warning: string | null } | { kind: 'choose'; options: FoundCatalog[] }

/**
 * The Catalogs part of the settings: the OPDS servers, with a form to add or
 * change one. Passwords go straight to the backend, which keeps them in the
 * OS credential store; they never come back.
 */
export function createSourcesPanel(host: HTMLElement, deps: { syncOff: () => boolean; cloudReady: () => boolean }) {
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
    // The badge promises syncing; with the module off nothing syncs.
    const syncBadge = (source: Source) =>
      source.sync && !deps.syncOff() ? el('span', { className: 'badge', textContent: 'sync', title: 'Syncs reading progress' }) : ''
    // No cloud needs a per-source badge (a cloud syncs every local book when it can);
    // connected state lives in the System rows. Here only the intent and the fallback speak.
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
            el('span', {}, source.name, syncBadge(source)),
            `${versionLabel(source.version)} · ${source.url}`,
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
    const offerVersions = (options: { value: string; textContent: string }[], value: string) => {
      versions.replaceChildren(...options.map(o => el('option', o)))
      versions.value = value
      versionRow.hidden = false
    }
    if (source) {
      offerVersions((['2.0', '1.x'] as const).map(v => ({ value: v, textContent: versionLabel(v) })), source.version)
    }
    // Another server may have other versions: find out again.
    url.field.addEventListener('input', () => (versionRow.hidden = true))
    const formMessage = el('p', { className: 'muted' })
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
        el('button', { type: 'button', textContent: 'Cancel', onclick: close }),
      ),
    )
    form.onsubmit = async e => {
      e.preventDefault()
      formMessage.textContent = 'Looking for the catalog…'
      try {
        const outcome = await invoke<SaveOutcome>('save_catalog_source', {
          input: {
            id: source?.id ?? null,
            name: name.field.value,
            url: url.field.value,
            user: user.field.value,
            password: password.field.value || null,
            sync: sync.checked,
            versions: versionRow.hidden ? null : (versions.value.split(' ') as OpdsVersion[]),
          },
        })
        if (outcome.kind === 'choose') {
          const { options } = outcome
          offerVersions(
            [
              ...options.map(o => ({ value: o.version, textContent: `${versionLabel(o.version)} (${o.url})` })),
              // A kept catalog stays one; its other version is added as a new one.
              ...(source ? [] : [{ value: options.map(o => o.version).join(' '), textContent: 'Both, as two catalogs' }]),
            ],
            options[0].version,
          )
          formMessage.textContent = `${options[0].title || 'This catalog'} comes in several formats. Choose one and save.`
          versions.focus()
          return
        }
        // The list follows through catalogs-changed.
        close()
        status.textContent = outcome.warning ?? ''
      } catch (err) {
        formMessage.textContent = String(err)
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
