import { el } from 'reader-core'

/** One choice in a pop-up menu. */
export interface MenuItem {
  label: string
  action(): void
  /** Destroys something (Delete…): drawn in the danger colour. */
  danger?: boolean
  /** One of a set of choices: whether it is the chosen one (a check mark shows). */
  checked?: boolean
  /** A short note at the end of the line, such as a count. */
  detail?: string
}

/** Closes the open menu, if any. */
let closeOpen: (() => void) | null = null

/**
 * A small menu at `at` (window coordinates, kept on screen): a press outside
 * it or Esc closes it, a choice closes it and acts. `heading` says what it is about.
 */
export function showMenu(at: { x: number; y: number }, items: MenuItem[], heading?: string) {
  closeOpen?.()
  const menu = el(
    'div',
    { className: 'popup-menu', role: 'menu', ariaLabel: heading ?? null },
    heading ? el('p', { className: 'heading', textContent: heading }) : '',
    ...items.map(item =>
      el(
        'button',
        {
          type: 'button',
          role: item.checked == null ? 'menuitem' : 'menuitemradio',
          ariaChecked: item.checked == null ? null : String(item.checked),
          className: item.danger ? 'danger' : '',
          onclick: () => {
            close()
            item.action()
          },
        },
        item.label,
        ...(item.detail ? [el('span', { className: 'detail', textContent: item.detail })] : []),
      ),
    ),
  )
  document.body.append(menu)
  const { width, height } = menu.getBoundingClientRect()
  menu.style.left = `${Math.max(8, Math.min(at.x, innerWidth - width - 8))}px`
  menu.style.top = `${Math.max(8, Math.min(at.y, innerHeight - height - 8))}px`

  const outside = (e: PointerEvent) => {
    if (!menu.contains(e.target as Node)) close()
  }
  const keys = (e: KeyboardEvent) => {
    if (e.key !== 'Escape') return
    e.stopPropagation()
    close()
  }
  const close = () => {
    menu.remove()
    document.removeEventListener('pointerdown', outside, true)
    document.removeEventListener('keydown', keys, true)
    closeOpen = null
  }
  document.addEventListener('pointerdown', outside, true)
  document.addEventListener('keydown', keys, true)
  closeOpen = close
  menu.querySelector('button')?.focus()
}

/** Whether a menu or question is open, and has the keyboard. */
export const popupOpen = () => !!(closeOpen || asking)

/** Closes the open menu or question (Back on the phone; Esc they handle themselves); false when there was none. */
export function closePopup() {
  if (closeOpen) closeOpen()
  else if (asking) asking.dispatchEvent(new Event('cancel'))
  else return false
  return true
}

/** The open dialog, if any. */
let asking: HTMLDialogElement | null = null

/** Opens a dialog over the window with `children` in it. */
function openDialog(...children: (Node | string)[]) {
  const dialog = el('dialog', { className: 'confirm' }, ...children)
  document.body.append(dialog)
  dialog.showModal()
  asking = dialog
  return dialog
}

/** Takes a dialog away. */
function dropDialog(dialog: HTMLDialogElement) {
  asking = null
  dialog.close()
  dialog.remove()
}

/** A question's words: its title, what will happen, the button that does it, and a choice to tick (off at first). */
interface Question {
  title: string
  text: string
  confirm: string
  option?: string
  /** Nothing is lost by it: the button isn't in the danger colour. */
  harmless?: boolean
  /** What it is about, one by one. */
  list?: ListLine[]
}

/** A line of a question's list; one that is `off` stays out of what will happen. */
export interface ListLine {
  text: string
  note?: string
  off?: boolean
}

/** A question's list, which scrolls when it is long. */
const listOf = (lines?: ListLine[]) =>
  lines?.length
    ? el('ul', { className: 'about', tabIndex: 0 }, ...lines.map(({ text, note, off }) => el('li', { className: off ? 'off' : '' }, text, note ? el('span', { className: 'muted', textContent: note }) : '')))
    : ''

/**
 * Asks before something that can't be taken back from inside the app:
 * resolves true for `confirm`, false for Cancel or Esc.
 */
export async function confirmDialog(question: Question): Promise<boolean> {
  return (await confirmWithOption(question)) !== null
}

/** Asks like `confirmDialog`: resolves whether the option was ticked, or null for Cancel or Esc. */
export function confirmWithOption({ title, text, confirm, option, harmless, list }: Question): Promise<boolean | null> {
  return new Promise(resolve => {
    const tick = el('input', { type: 'checkbox' })
    const done = (yes: boolean) => {
      dropDialog(dialog)
      resolve(yes ? tick.checked : null)
    }
    const dialog = openDialog(
      el('h2', { textContent: title }),
      el('p', { className: 'muted', textContent: text }),
      listOf(list),
      option ? el('label', {}, tick, option) : '',
      el(
        'p',
        { className: 'buttons' },
        el('button', { type: 'button', className: harmless ? 'primary' : 'danger', textContent: confirm, onclick: () => done(true) }),
        el('button', { type: 'button', textContent: 'Cancel', onclick: () => done(false) }),
      ),
    )
    dialog.addEventListener('cancel', e => {
      e.preventDefault()
      done(false)
    })
    // Cancel first: the safe choice under the keyboard.
    dialog.querySelectorAll('button')[1]?.focus()
  })
}

/** What `askText` asks: `text` says what about, `label` names the field, which starts with `value`. */
interface TextQuestion {
  title: string
  text: string
  label: string
  value: string
  confirm: string
}

/** Asks for a line of text: resolves what was written, or null for Cancel or Esc. */
export function askText({ title, text, label, value, confirm }: TextQuestion): Promise<string | null> {
  return new Promise(resolve => {
    const input = el('input', { type: 'text', value, spellcheck: false })
    const done = (answer: string | null) => {
      dropDialog(dialog)
      resolve(answer)
    }
    const form = el(
      'form',
      {
        onsubmit: (e: Event) => {
          e.preventDefault()
          done(input.value)
        },
      },
      el('label', {}, label, input),
      el(
        'p',
        { className: 'buttons' },
        el('button', { type: 'submit', className: 'primary', textContent: confirm }),
        el('button', { type: 'button', textContent: 'Cancel', onclick: () => done(null) }),
      ),
    )
    const dialog = openDialog(el('h2', { textContent: title }), el('p', { className: 'muted', textContent: text }), form)
    dialog.addEventListener('cancel', e => {
      e.preventDefault()
      done(null)
    })
    input.select()
  })
}

/** Says something the reader asked to know; resolves when they close it. */
export function tellDialog({ title, text, list }: Pick<Question, 'title' | 'text' | 'list'>): Promise<void> {
  return new Promise(resolve => {
    const dialog = openDialog(
      el('h2', { textContent: title }),
      el('p', { className: 'muted', textContent: text }),
      listOf(list),
      el('p', { className: 'buttons' }, el('button', { type: 'button', textContent: 'OK', onclick: () => dialog.dispatchEvent(new Event('cancel')) })),
    )
    dialog.addEventListener('cancel', () => {
      dropDialog(dialog)
      resolve()
    })
  })
}

/** Shows `text` over the window until `work` ends, so nothing else is started meanwhile; settles as `work` does. */
export async function busyDialog<T>(text: string, work: Promise<T>): Promise<T> {
  const dialog = openDialog(el('p', { textContent: text }))
  dialog.setAttribute('aria-label', text)
  // Esc doesn't stop the work, so it doesn't hide it either.
  dialog.addEventListener('cancel', e => e.preventDefault())
  try {
    return await work
  } finally {
    dropDialog(dialog)
  }
}

/** Long press (a finger held still) on `target`: `action` at the finger; the click that follows is swallowed. */
export function onLongPress(target: HTMLElement, action: (at: { x: number; y: number }) => void) {
  const HOLD_MS = 500
  const SLACK_PX = 10
  let timer: number | undefined
  let start = { x: 0, y: 0 }
  let fired = false
  let touching = false
  const cancel = () => clearTimeout(timer)
  const fire = () => {
    cancel()
    if (fired) return
    fired = true
    action(start)
  }
  target.addEventListener('pointerdown', e => {
    fired = false
    touching = e.pointerType === 'touch'
    if (!touching) return
    start = { x: e.clientX, y: e.clientY }
    timer = window.setTimeout(fire, HOLD_MS)
  })
  target.addEventListener('pointermove', e => {
    if (Math.hypot(e.clientX - start.x, e.clientY - start.y) > SLACK_PX) cancel()
  })
  target.addEventListener('pointerup', cancel)
  // Android's WebView cancels the pointer during a long press and may still
  // send the click when the finger lifts, so a press that fired stays fired
  // until the next one starts: that click must not act a second time.
  target.addEventListener('pointercancel', cancel)
  // The WebView's own long-press "context menu" (before or after the timer):
  // the same one press, so the menu shows once, and the target's own handler doesn't run.
  target.addEventListener(
    'contextmenu',
    e => {
      if (!touching) return
      e.preventDefault()
      e.stopImmediatePropagation()
      fire()
    },
    true,
  )
  target.addEventListener(
    'click',
    e => {
      if (!fired) return
      fired = false
      // A key's click (Enter, Space) is never the one a finger lifted.
      if (e.detail === 0) return
      e.preventDefault()
      e.stopImmediatePropagation()
    },
    true,
  )
}
