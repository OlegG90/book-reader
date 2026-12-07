// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from 'vitest'
import { closePopup, onLongPress, showMenu } from './book-menu'

describe('showMenu', () => {
  it('checks the chosen one of a set, with a count at the end', () => {
    const chosen = vi.fn()
    showMenu({ x: 0, y: 0 }, [
      { label: 'All books', detail: '51', checked: true, action: vi.fn() },
      { label: 'Reading', detail: '12', checked: false, action: chosen },
    ])
    const items = [...document.querySelectorAll<HTMLButtonElement>('.popup-menu button')]
    expect(items.map(b => [b.getAttribute('role'), b.getAttribute('aria-checked'), b.textContent])).toEqual([
      ['menuitemradio', 'true', 'All books51'],
      ['menuitemradio', 'false', 'Reading12'],
    ])
    items[1].click()
    expect(chosen).toHaveBeenCalled()
    expect(document.querySelector('.popup-menu')).toBeNull()
  })

  it('keeps plain items plain', () => {
    showMenu({ x: 0, y: 0 }, [{ label: 'Open', action: vi.fn() }])
    const item = document.querySelector<HTMLButtonElement>('.popup-menu button')!
    expect(item.getAttribute('role')).toBe('menuitem')
    expect(item.hasAttribute('aria-checked')).toBe(false)
    closePopup()
  })
})

describe('onLongPress', () => {
  const touch = (type: string, x = 10, y = 10) =>
    Object.defineProperties(new Event(type, { bubbles: true, cancelable: true }), {
      pointerType: { value: 'touch' },
      clientX: { value: x },
      clientY: { value: y },
    })

  /** A button with a long press and a click handler, counting both. */
  function pressable() {
    const button = document.createElement('button')
    document.body.append(button)
    const seen = { pressed: 0, clicked: 0 }
    button.addEventListener('click', () => seen.clicked++)
    onLongPress(button, () => seen.pressed++)
    return { button, seen }
  }

  afterEach(() => {
    vi.useRealTimers()
    document.body.innerHTML = ''
  })

  it('acts once on a held finger, even when the WebView cancels the pointer and still clicks', () => {
    vi.useFakeTimers()
    const { button, seen } = pressable()
    button.dispatchEvent(touch('pointerdown'))
    vi.advanceTimersByTime(500)
    button.dispatchEvent(touch('contextmenu'))
    button.dispatchEvent(touch('pointercancel'))
    button.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true, detail: 1 }))
    expect(seen).toEqual({ pressed: 1, clicked: 0 })
  })

  it('acts once when the context menu comes before the timer', () => {
    vi.useFakeTimers()
    const { button, seen } = pressable()
    button.dispatchEvent(touch('pointerdown'))
    vi.advanceTimersByTime(400)
    button.dispatchEvent(touch('contextmenu'))
    button.dispatchEvent(touch('pointercancel'))
    vi.advanceTimersByTime(200)
    button.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true, detail: 1 }))
    expect(seen).toEqual({ pressed: 1, clicked: 0 })
  })

  it('leaves the next tap a plain click', () => {
    vi.useFakeTimers()
    const { button, seen } = pressable()
    button.dispatchEvent(touch('pointerdown'))
    vi.advanceTimersByTime(500)
    button.dispatchEvent(touch('pointercancel'))
    // No click came after that press; the next tap still clicks.
    button.dispatchEvent(touch('pointerdown'))
    vi.advanceTimersByTime(100)
    button.dispatchEvent(touch('pointerup'))
    button.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true, detail: 1 }))
    expect(seen).toEqual({ pressed: 1, clicked: 1 })
  })

  it('lets a key click through after a press that got no click', () => {
    vi.useFakeTimers()
    const { button, seen } = pressable()
    button.dispatchEvent(touch('pointerdown'))
    vi.advanceTimersByTime(500)
    button.dispatchEvent(touch('pointercancel'))
    // Enter on the focused card: a click with no pointer (detail 0).
    button.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true, detail: 0 }))
    expect(seen).toEqual({ pressed: 1, clicked: 1 })
  })

  it('never fires for a finger that moves away or lifts early', () => {
    vi.useFakeTimers()
    const { button, seen } = pressable()
    button.dispatchEvent(touch('pointerdown'))
    button.dispatchEvent(touch('pointermove', 40, 10))
    vi.advanceTimersByTime(600)
    button.dispatchEvent(touch('pointerdown'))
    vi.advanceTimersByTime(200)
    button.dispatchEvent(touch('pointerup'))
    vi.advanceTimersByTime(600)
    button.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true, detail: 1 }))
    expect(seen).toEqual({ pressed: 0, clicked: 1 })
  })
})
